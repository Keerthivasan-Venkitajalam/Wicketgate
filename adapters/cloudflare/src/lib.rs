//! # wicketgate-cloudflare — a gate at the edge
//!
//! A Cloudflare Worker, written in Rust and compiled to WebAssembly, that fronts
//! an origin and applies Wicketgate's **cost-aware admission** using
//! [`wicketgate_core`]. That is a smaller gate than the one in the native Rust
//! proxy: it counts requests in flight, where the proxy budgets seconds of server
//! time, and the published benchmarks were not measured on it.
//!
//! ## How the shared budget is made real
//!
//! Wicketgate rations by a *shared* budget: the number of requests in flight and
//! the learned per-route cost must be counted in **one** place, or the gate is
//! blind. A Worker, though, runs as many short-lived isolates spread across the
//! globe; nothing is shared between them. So the budget lives in a single
//! **Durable Object** ([`GateObject`]) that owns one [`Gate`]. Every edge request
//! asks that one object for a decision, which is what makes the rationing *real*
//! rather than per-isolate guesswork.
//!
//! The honest tradeoff: each request now takes a hop to the Durable Object. See
//! `README.md` for the full discussion.
//!
//! ## Request flow
//!
//! 1. The `fetch` handler receives the client request.
//! 2. It asks the Durable Object (via a tiny internal request carrying the
//!    method, path and `Cookie`) for a [`Decision`].
//! 3. **Gated** → the Durable Object has already built the 503 waiting-page
//!    response (status, `Retry-After`, `Set-Cookie`, no-JS body); the Worker
//!    relays it straight to the client.
//! 4. **Allowed** → the Worker fetches the configured `ORIGIN`, measures how long
//!    it took, returns the origin response to the client, and — without blocking
//!    that response (`ctx.wait_until`) — reports the elapsed time back to the
//!    Durable Object so the route's EWMA cost and the in-flight count are updated.
//!
//! Open paths, returning visitors (valid signed cookie) and cheap routes all pass
//! per the core's decision, exactly as in every other Wicketgate adapter.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use wicketgate_core::{Admission, Config, Cost, Decision, Gate, Mode};
use worker::*;

/// Durable Object binding name (see `wrangler.toml`).
const GATE_BINDING: &str = "GATE";
/// Scheme + host for the internal Worker→Durable-Object requests. The host is
/// arbitrary and never leaves the edge; only the path and a few `x-wg-*` headers
/// carry meaning.
const INTERNAL_ORIGIN: &str = "https://wicketgate.internal";

/// Last-resort cookie-signing key, used only when `WICKET_SECRET` is unset. It is
/// public and therefore **insecure** — a loud `console_error` is logged. Always
/// set a real secret in production (`wrangler secret put WICKET_SECRET`).
const DEV_SECRET: &[u8] = b"wicketgate-INSECURE-dev-secret-set-WICKET_SECRET";

// ===========================================================================
// The Durable Object: the single shared gate.
// ===========================================================================

/// Owns one [`Gate`] — the shared in-flight budget and the learned per-route cost
/// table — for every request routed through one shard (by default, all of them).
///
/// The core is `&mut self` and single-threaded; a Durable Object is likewise
/// single-threaded, so the [`Gate`] sits behind a [`RefCell`] and no locks are
/// needed. Admissions handed out on `/decide` are parked in `inflight` until the
/// matching `/finish` arrives, so `on_finish` runs against the same gate instance
/// that admitted the request.
#[durable_object]
pub struct GateObject {
    /// Durable Object runtime state (used for its id in the stats endpoint).
    state: State,
    /// The one shared gate. `RefCell` because the core takes `&mut self` while the
    /// trait's `fetch` takes `&self`.
    gate: RefCell<Gate>,
    /// Cookie-signing secret, read once at construction.
    secret: Vec<u8>,
    /// Admissions awaiting their `on_finish`, keyed by a per-DO sequence number.
    inflight: RefCell<HashMap<u64, Admission>>,
    /// Monotonic sequence used both for admission ids and for cookie nonces.
    seq: Cell<u64>,
    /// Random base mixed into each cookie nonce. Unpredictability here is not a
    /// security property — the cookie's unforgeability comes entirely from the
    /// HMAC over `v1.<issued>.<nonce>` keyed by `secret` — the nonce only has to
    /// vary so two cookies minted in the same millisecond differ.
    nonce_seed: u64,
}

impl DurableObject for GateObject {
    fn new(state: State, env: Env) -> Self {
        let config = config_from_env(&env);
        let secret = secret_from_env(&env);
        Self {
            state,
            gate: RefCell::new(Gate::new(config)),
            secret,
            inflight: RefCell::new(HashMap::new()),
            seq: Cell::new(0),
            nonce_seed: random_seed(),
        }
    }

    async fn fetch(&self, req: Request) -> Result<Response> {
        match req.path().as_str() {
            "/decide" => self.decide(&req),
            "/finish" => self.finish(&req),
            "/stats" => self.stats_response(),
            other => Response::error(format!("wicketgate DO: unknown path {other}"), 404),
        }
    }
}

impl GateObject {
    /// Next sequence number (admission id + nonce source).
    fn next_seq(&self) -> u64 {
        let n = self.seq.get();
        self.seq.set(n.wrapping_add(1));
        n
    }

    /// Run one gate decision. Reads method/path/cookie from `x-wg-*` headers and
    /// the forwarded `Cookie`. On `Allow`, parks the admission and returns an
    /// empty 200 carrying `x-wg-id`. On `Gate`, returns the fully-formed 503
    /// waiting-page response for the Worker to relay verbatim.
    fn decide(&self, req: &Request) -> Result<Response> {
        let headers = req.headers();
        let method = headers.get("x-wg-method")?.unwrap_or_else(|| "GET".to_string());
        let path = headers.get("x-wg-path")?.unwrap_or_else(|| "/".to_string());
        let cookie = headers.get("cookie")?;

        let now_ms = Date::now().as_millis();
        let seq = self.next_seq();
        let nonce = self.nonce_seed ^ seq;

        let (decision, admission) = self.gate.borrow_mut().on_request(
            &method,
            &path,
            cookie.as_deref(),
            now_ms,
            &self.secret,
            nonce,
        );

        match decision {
            Decision::Allow => {
                let admission = admission.expect("Allow always carries an Admission");
                self.inflight.borrow_mut().insert(seq, admission);
                let mut resp = Response::empty()?.with_status(200);
                resp.headers_mut().set("x-wg-id", &seq.to_string())?;
                Ok(resp)
            }
            Decision::Gate { status, retry_after_secs, set_cookie, body, content_type } => {
                let mut resp = Response::from_html(body)?.with_status(status);
                let h = resp.headers_mut();
                h.set("content-type", content_type)?;
                h.set("retry-after", &retry_after_secs.to_string())?;
                if let Some(cookie) = set_cookie {
                    h.set("set-cookie", &cookie)?;
                }
                Ok(resp)
            }
        }
    }

    /// Release an admitted request: look it up by `x-wg-id`, fold its measured
    /// `x-wg-elapsed` latency into the route's EWMA, and drop the in-flight count.
    fn finish(&self, req: &Request) -> Result<Response> {
        let headers = req.headers();
        if let Some(id) = headers.get("x-wg-id")?.and_then(|s| s.parse::<u64>().ok()) {
            let elapsed_ms = headers
                .get("x-wg-elapsed")?
                .and_then(|s| s.parse::<f64>().ok())
                .unwrap_or(0.0);
            if let Some(admission) = self.inflight.borrow_mut().remove(&id) {
                self.gate.borrow_mut().on_finish(admission, elapsed_ms);
            }
        }
        Ok(Response::empty()?.with_status(200))
    }

    /// A JSON snapshot of the gate's counters and learned route costs. Exposed
    /// only when `STATS_PATH` is configured on the Worker.
    fn stats_response(&self) -> Result<Response> {
        let gate = self.gate.borrow();
        let s = gate.stats();
        let mode = match s.mode {
            Mode::Observe => "observe",
            Mode::Protect => "protect",
        };
        let mut routes = String::from("[");
        for (i, r) in s.routes.iter().enumerate() {
            if i > 0 {
                routes.push(',');
            }
            let cost = match r.cost {
                Cost::Cheap => "cheap",
                Cost::Expensive => "expensive",
            };
            routes.push_str(&format!(
                "{{\"shape\":{},\"ewma_ms\":{},\"samples\":{},\"cost\":\"{cost}\"}}",
                json_string(&r.shape),
                r.ewma_ms,
                r.samples,
            ));
        }
        routes.push(']');

        let body = format!(
            concat!(
                "{{\"durable_object\":{},\"mode\":\"{}\",\"capacity\":{},\"inflight\":{},",
                "\"admitted\":{},\"gated\":{},\"would_gate\":{},",
                "\"by_reason\":{{\"open\":{},\"under_budget\":{},\"cheap\":{},\"returning\":{}}},",
                "\"routes\":{}}}"
            ),
            json_string(&self.state.id().to_string()),
            mode,
            s.capacity,
            s.inflight,
            s.admitted,
            s.gated,
            s.would_gate,
            s.by_reason.open,
            s.by_reason.under_budget,
            s.by_reason.cheap,
            s.by_reason.returning,
            routes,
        );

        let mut resp = Response::ok(body)?;
        resp.headers_mut().set("content-type", "application/json")?;
        Ok(resp)
    }
}

// ===========================================================================
// The Worker fetch handler.
// ===========================================================================

#[event(fetch)]
async fn fetch(req: Request, env: Env, ctx: Context) -> Result<Response> {
    let Some(origin) = var_string(&env, "ORIGIN") else {
        return Response::error("wicketgate: ORIGIN is not configured (set it in wrangler.toml [vars])", 500);
    };

    let url = req.url()?;
    let path = url.path().to_string();
    let query = url.query().map(str::to_string);

    // Optional, opt-in JSON stats endpoint.
    if let Some(stats_path) = var_string(&env, "STATS_PATH") {
        if path == stats_path {
            let stub = gate_stub(&env)?;
            return stub.fetch_with_request(internal_request("/stats")?).await;
        }
    }

    // --- Ask the single shared gate (Durable Object) for a decision. ---------
    let stub = gate_stub(&env)?;
    let mut decide_req = internal_request("/decide")?;
    {
        let h = decide_req.headers_mut()?;
        h.set("x-wg-method", req.method().as_ref())?;
        h.set("x-wg-path", &path)?;
        if let Some(cookie) = req.headers().get("cookie")? {
            h.set("cookie", &cookie)?;
        }
    }
    let decide_resp = stub.fetch_with_request(decide_req).await?;

    // Gated → the DO already built the 503 waiting page; relay it verbatim.
    if decide_resp.status_code() != 200 {
        return Ok(decide_resp);
    }
    let admission_id = decide_resp.headers().get("x-wg-id")?;

    // --- Allowed → forward to the origin, timing the round trip. --------------
    let mut origin_url = origin.trim_end_matches('/').to_string();
    origin_url.push_str(&path);
    if let Some(q) = &query {
        origin_url.push('?');
        origin_url.push_str(q);
    }

    let mut init = RequestInit::new();
    init.with_method(req.method());
    init.with_headers(forwarded_headers(&req));
    if let Some(body) = req.inner().body() {
        init.with_body(Some(body.into()));
    }
    let origin_req = Request::new_with_init(&origin_url, &init)?;

    let start = Date::now().as_millis();
    let result = Fetch::Request(origin_req).send().await;
    let elapsed_ms = (Date::now().as_millis().saturating_sub(start)) as f64;

    // Report completion to the gate AFTER the response, so the DO round trip for
    // on_finish never adds to the client's latency.
    if let Some(id) = admission_id {
        let env = env.clone();
        ctx.wait_until(async move {
            if let Err(e) = report_finish(&env, &id, elapsed_ms).await {
                console_error!("wicketgate: on_finish report failed: {e}");
            }
        });
    }

    match result {
        Ok(resp) => Ok(resp),
        Err(e) => {
            console_error!("wicketgate: origin fetch failed: {e}");
            Response::error("wicketgate: upstream origin fetch failed", 502)
        }
    }
}

// ===========================================================================
// Helpers: Durable Object plumbing.
// ===========================================================================

/// A stub for the single shared gate instance. All requests land on one Durable
/// Object (named by `GATE_SHARD`, default `"global"`) so the budget is shared.
fn gate_stub(env: &Env) -> Result<Stub> {
    let namespace = env.durable_object(GATE_BINDING)?;
    let shard = var_string(env, "GATE_SHARD").unwrap_or_else(|| "global".to_string());
    namespace.id_from_name(&shard)?.get_stub()
}

/// A fresh internal Worker→DO request at the given path.
fn internal_request(path: &str) -> Result<Request> {
    Request::new(&format!("{INTERNAL_ORIGIN}{path}"), Method::Get)
}

/// Report an allowed request's completion to the gate.
async fn report_finish(env: &Env, id: &str, elapsed_ms: f64) -> Result<Response> {
    let stub = gate_stub(env)?;
    let mut req = internal_request("/finish")?;
    {
        let h = req.headers_mut()?;
        h.set("x-wg-id", id)?;
        h.set("x-wg-elapsed", &elapsed_ms.to_string())?;
    }
    stub.fetch_with_request(req).await
}

/// Build the header set forwarded to the origin: a mutable copy of the incoming
/// headers with `Host` dropped so the runtime sets it from the origin URL.
fn forwarded_headers(req: &Request) -> Headers {
    let headers = Headers::new();
    for (name, value) in req.headers().entries() {
        if name.eq_ignore_ascii_case("host") {
            continue;
        }
        // Appending a valid, already-seen header pair cannot fail in practice;
        // ignore the Result rather than abort forwarding over one odd header.
        let _ = headers.append(&name, &value);
    }
    headers
}

// ===========================================================================
// Helpers: configuration & small utilities.
// ===========================================================================

/// Read a `[vars]` string, treating missing/empty as absent.
fn var_string(env: &Env, name: &str) -> Option<String> {
    env.var(name).ok().map(|v| v.to_string()).filter(|s| !s.is_empty())
}

/// Build a [`Config`] from environment variables, falling back to the core's
/// defaults for anything unset. (The core clamps nonsensical values itself.)
fn config_from_env(env: &Env) -> Config {
    let mut config = Config::default();

    if let Some(n) = var_string(env, "CAPACITY").and_then(|v| v.parse().ok()) {
        config.capacity = n;
    }
    if let Some(v) = var_string(env, "MODE") {
        config.mode = parse_mode(&v);
    }
    if let Some(n) = var_string(env, "PATIENCE_MS").and_then(|v| v.parse().ok()) {
        config.patience_ms = n;
    }
    if let Some(n) = var_string(env, "EXPENSIVE_MS").and_then(|v| v.parse().ok()) {
        config.expensive_ms = n;
    }
    if let Some(n) = var_string(env, "COOKIE_TTL_MS").and_then(|v| v.parse().ok()) {
        config.cookie_ttl_ms = n;
    }
    if let Some(name) = var_string(env, "COOKIE_NAME") {
        config.cookie_name = name;
    }
    if let Some(raw) = var_string(env, "OPEN_PATHS") {
        let paths: Vec<String> = raw
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if !paths.is_empty() {
            config.open_paths = paths;
        }
    }

    config
}

/// Parse the `MODE` var. Anything that is not clearly "protect" falls back to the
/// safe default, `observe` (which never blocks) — a first deploy cannot surprise
/// real users with a 503 unless protection is asked for explicitly.
fn parse_mode(raw: &str) -> Mode {
    match raw.trim().to_ascii_lowercase().as_str() {
        "protect" | "enforce" | "block" => Mode::Protect,
        _ => Mode::Observe,
    }
}

/// The cookie-signing secret, from the `WICKET_SECRET` secret binding (preferred)
/// or a plaintext var, else a loud insecure fallback.
fn secret_from_env(env: &Env) -> Vec<u8> {
    if let Ok(secret) = env.secret("WICKET_SECRET") {
        let s = secret.to_string();
        if !s.is_empty() {
            return s.into_bytes();
        }
    }
    if let Some(s) = var_string(env, "WICKET_SECRET") {
        return s.into_bytes();
    }
    console_error!(
        "wicketgate: WICKET_SECRET is not set — using an INSECURE built-in development secret. \
         Set a real one with `wrangler secret put WICKET_SECRET` before production."
    );
    DEV_SECRET.to_vec()
}

/// A 64-bit seed from the runtime's PRNG. Two 32-bit draws of `Math.random`,
/// which is always available in a Worker and needs no `getrandom` OS shim. (See
/// [`GateObject::nonce_seed`] for why cryptographic strength is not required.)
fn random_seed() -> u64 {
    let hi = (js_sys::Math::random() * (u32::MAX as f64)) as u64;
    let lo = (js_sys::Math::random() * (u32::MAX as f64)) as u64;
    (hi << 32) ^ lo
}

/// Minimal JSON string encoder (escapes `"` and `\`). Route shapes and DO ids
/// contain no control characters, so this is sufficient for the stats endpoint.
fn json_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}
