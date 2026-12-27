//! # wicketgate-core — a small, portable Wicketgate gate
//!
//! A **pure, deterministic** version of Wicketgate's cost-aware admission. The proxy
//! has a fuller engine of its own, which budgets seconds of server time; this one
//! counts requests in flight, and can run anywhere Rust compiles —
//! including **`wasm32-unknown-unknown`**, which is what makes an edge adapter (a
//! Cloudflare Worker, a Durable Object) or any JS runtime (Node/Deno/Bun/browser
//! via WebAssembly) possible.
//!
//! "Pure" is load-bearing. This crate does **no** I/O of any kind:
//!
//! * no network, no filesystem, no environment;
//! * no clock — the caller passes the current time in as `now_ms: u64`;
//! * no randomness — the caller passes any nonce in as `rand_nonce: u64`;
//! * no threads, no `tokio`, no async.
//!
//! The only dependencies are [`hmac`] and [`sha2`], both of which compile to
//! `wasm32-unknown-unknown` without `getrandom` or any OS shim.
//!
//! ## Not thread-safe, by design
//!
//! [`Gate`] holds plain mutable state (`&mut self`) and takes no locks. Its
//! target hosts — a Worker isolate, a Durable Object, a single JS event loop —
//! are single-threaded, so a mutex would be pure overhead. Wrap it yourself if
//! you ever share one across threads.
//!
//! ## The logic, in one paragraph
//!
//! Each request is admitted or gated. It is **allowed** immediately if its path
//! is *open* (never gated), or if the server is *under budget* (fewer than
//! `capacity` requests in flight). Once *over budget*, cheap routes keep flowing
//! and returning visitors (holding a valid signed cookie) are favored, while a
//! brand-new stranger on an expensive route is **gated**: HTTP 503, a
//! `Retry-After`, a `Set-Cookie`, and a tiny no-JavaScript self-refreshing
//! waiting page. Per-route cost is learned as an EWMA of measured latency, keyed
//! by a folded [`route_shape`]. In `observe` mode nothing is ever blocked — the
//! gate only counts what it *would* have done.
//!
//! This mirrors the proven TypeScript (`@wicketgate/node`) and Python
//! (`wicketgate`) cores exactly. The Rust proxy does not use it.
//!
//! ## Example
//!
//! ```
//! use wicketgate_core::{Config, Decision, Gate, Mode};
//!
//! let mut gate = Gate::new(Config { capacity: 1, mode: Mode::Protect, ..Config::default() });
//! let secret = b"stable-production-secret";
//!
//! // First request goes through (under budget) — and we never finish it, so a
//! // second request finds the gate over budget.
//! let (d, adm) = gate.on_request("GET", "/report/7", None, 1_000, secret, 1);
//! assert_eq!(d, Decision::Allow);
//! assert!(adm.is_some());
//!
//! // A new stranger on an unmeasured (assumed expensive) route is gated.
//! let (d, adm) = gate.on_request("GET", "/report/8", None, 1_000, secret, 2);
//! assert!(matches!(d, Decision::Gate { status: 503, .. }));
//! assert!(adm.is_none());
//! ```

mod cookie;
mod page;
mod route;

use std::collections::HashMap;

pub use cookie::{issue_cookie, verify_cookie};
pub use page::waiting_page;
pub use route::route_shape;

// ---------------------------------------------------------------------------
// Configuration
// ---------------------------------------------------------------------------

/// Operating mode. [`Mode::Observe`] never blocks; [`Mode::Protect`] enforces
/// the gate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Record what *would* have been gated, but let every request through.
    Observe,
    /// Send over-budget strangers the 503 waiting page.
    Protect,
}

/// How a route is classified when the server is short of capacity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cost {
    /// Measured below `expensive_ms`; keeps flowing even over budget.
    Cheap,
    /// Measured at/above `expensive_ms`, or never measured (the safe default).
    Expensive,
}

/// Everything that tunes a [`Gate`]. [`Config::default`] matches the defaults of
/// the TS/Python cores.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Max requests allowed in flight before the gate starts favoring. A good
    /// first guess is the number of CPU cores. Clamped to a minimum of 1.
    pub capacity: u32,
    /// [`Mode::Observe`] (default) or [`Mode::Protect`].
    pub mode: Mode,
    /// How long, in milliseconds, a waiting stranger is asked to wait. Drives
    /// the `Retry-After` header and the page's `<meta refresh>` (rounded up to
    /// whole seconds, minimum 1).
    pub patience_ms: u64,
    /// A measured route whose EWMA latency is at or above this many milliseconds
    /// is treated as [`Cost::Expensive`]. Clamped to `>= 0`.
    pub expensive_ms: f64,
    /// EWMA smoothing factor for per-route latency. Clamped to `(0, 1]`;
    /// non-finite or non-positive values fall back to `0.3`.
    pub ewma_alpha: f64,
    /// How long a returning-visitor cookie stays valid, in milliseconds.
    /// Clamped to a minimum of 1.
    pub cookie_ttl_ms: u64,
    /// Name of the returning-visitor cookie.
    pub cookie_name: String,
    /// Paths that are never gated. An entry ending in `/` matches by prefix; any
    /// other entry matches exactly.
    pub open_paths: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            capacity: 8,
            mode: Mode::Observe,
            patience_ms: 4_000,
            expensive_ms: 150.0,
            ewma_alpha: 0.3,
            cookie_ttl_ms: 60 * 60 * 1_000,
            cookie_name: "wicket".to_string(),
            open_paths: vec!["/robots.txt".to_string(), "/.well-known/".to_string()],
        }
    }
}

// ---------------------------------------------------------------------------
// Decision / Admission / Stats
// ---------------------------------------------------------------------------

/// What the gate decided for a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// Let the request proceed. Paired with `Some(Admission)` from
    /// [`Gate::on_request`]; call [`Gate::on_finish`] when the response is done.
    Allow,
    /// Block the request and serve this response (protect mode only).
    Gate {
        /// HTTP status to send (always `503`).
        status: u16,
        /// Seconds for the `Retry-After` header and the page refresh.
        retry_after_secs: u64,
        /// A `Set-Cookie` header value to favor this visitor next time.
        set_cookie: Option<String>,
        /// The response body (the no-JS waiting page).
        body: String,
        /// The body's content type.
        content_type: &'static str,
    },
}

/// An opaque token returned when a request is allowed. Hand it back to
/// [`Gate::on_finish`] exactly once when the response completes, so the in-flight
/// count is released and the route's measured cost is updated.
#[derive(Debug, Clone)]
pub struct Admission {
    shape: String,
}

/// Admitted requests broken down by why they were let in. (In observe mode, a
/// request that *would* have been gated is counted under `under_budget`, matching
/// the other cores.)
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ByReason {
    /// Path was open (never gated).
    pub open: u64,
    /// Server was under budget.
    pub under_budget: u64,
    /// Over budget, but the route is cheap.
    pub cheap: u64,
    /// Over budget, but the visitor presented a valid cookie.
    pub returning: u64,
}

/// A learned per-route cost entry.
#[derive(Debug, Clone, PartialEq)]
pub struct RouteStat {
    /// The folded `"METHOD /shape"` key.
    pub shape: String,
    /// Exponentially-weighted moving average of measured latency, ms.
    pub ewma_ms: f64,
    /// Number of completed requests measured for this shape.
    pub samples: u64,
    /// How this route is currently classified.
    pub cost: Cost,
}

/// A snapshot of what the gate has seen so far.
#[derive(Debug, Clone)]
pub struct Stats {
    /// The configured mode.
    pub mode: Mode,
    /// The (clamped) configured capacity.
    pub capacity: u32,
    /// Requests currently in flight (admitted and not yet finished).
    pub inflight: u32,
    /// Requests admitted through the gate.
    pub admitted: u64,
    /// Requests actually sent the waiting page (protect mode only).
    pub gated: u64,
    /// Requests that *would* have been gated (counted in both modes).
    pub would_gate: u64,
    /// Admitted requests broken down by reason.
    pub by_reason: ByReason,
    /// Per-route-shape cost table.
    pub routes: Vec<RouteStat>,
}

// ---------------------------------------------------------------------------
// Internal state
// ---------------------------------------------------------------------------

struct RouteState {
    ewma_ms: f64,
    samples: u64,
}

/// Why a request was admitted (or gated). Internal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reason {
    Open,
    UnderBudget,
    Cheap,
    Returning,
    Gate,
}

// ---------------------------------------------------------------------------
// The gate
// ---------------------------------------------------------------------------

/// The cost-aware admission engine. See the crate docs for the full picture.
///
/// Not thread-safe by design — callers (a Worker isolate, a Durable Object, a JS
/// event loop) are single-threaded.
pub struct Gate {
    config: Config,
    retry_after_secs: u64,
    routes: HashMap<String, RouteState>,
    inflight: u32,
    admitted: u64,
    gated: u64,
    would_gate: u64,
    by_reason: ByReason,
}

impl Gate {
    /// Build a gate from a [`Config`], applying the same clamps as the TS/Python
    /// cores (capacity `>= 1`, `ewma_alpha` into `(0, 1]`, `expensive_ms >= 0`,
    /// `cookie_ttl_ms >= 1`).
    pub fn new(config: Config) -> Self {
        let config = Config {
            capacity: config.capacity.max(1),
            ewma_alpha: clamp01(config.ewma_alpha),
            expensive_ms: config.expensive_ms.max(0.0),
            cookie_ttl_ms: config.cookie_ttl_ms.max(1),
            ..config
        };
        let retry_after_secs = retry_after_from(config.patience_ms);
        Self { config, retry_after_secs, routes: HashMap::new(), inflight: 0, admitted: 0, gated: 0, would_gate: 0, by_reason: ByReason::default() }
    }

    /// The core decision for one request.
    ///
    /// `now_ms` is the current time and `secret` the cookie-signing key, both
    /// supplied by the caller (the core holds no clock and no key). `rand_nonce`
    /// is caller-supplied randomness used only when a cookie is minted, keeping
    /// the engine deterministic.
    ///
    /// On [`Decision::Allow`] the in-flight count is incremented and an
    /// [`Admission`] is returned; pass it to [`Gate::on_finish`] when done. On
    /// [`Decision::Gate`] no admission is returned and nothing is in flight.
    pub fn on_request(
        &mut self,
        method: &str,
        path: &str,
        cookie_header: Option<&str>,
        now_ms: u64,
        secret: &[u8],
        rand_nonce: u64,
    ) -> (Decision, Option<Admission>) {
        let clean_path = route::path_of(path);
        let shape = route_shape(method, clean_path);
        let reason = self.decide(clean_path, &shape, cookie_header, now_ms, secret);

        if reason == Reason::Gate {
            self.would_gate += 1;
            if self.config.mode == Mode::Protect {
                self.gated += 1;
                return (self.build_gate(now_ms, secret, rand_nonce), None);
            }
            // observe: record what would have happened, but let it through.
            return self.admit(Reason::UnderBudget, shape);
        }
        self.admit(reason, shape)
    }

    /// Release an admitted request: decrement the in-flight count and fold its
    /// measured latency into the route's EWMA cost. Negative `elapsed_ms` is
    /// treated as `0`.
    pub fn on_finish(&mut self, admission: Admission, elapsed_ms: f64) {
        if self.inflight > 0 {
            self.inflight -= 1;
        }
        self.record_cost(&admission.shape, elapsed_ms.max(0.0));
    }

    /// A snapshot of counters and learned route costs.
    pub fn stats(&self) -> Stats {
        let mut routes: Vec<RouteStat> = self
            .routes
            .iter()
            .map(|(shape, r)| RouteStat { shape: shape.clone(), ewma_ms: round2(r.ewma_ms), samples: r.samples, cost: self.cost_of_state(r) })
            .collect();
        routes.sort_by(|a, b| a.shape.cmp(&b.shape));
        Stats {
            mode: self.config.mode,
            capacity: self.config.capacity,
            inflight: self.inflight,
            admitted: self.admitted,
            gated: self.gated,
            would_gate: self.would_gate,
            by_reason: self.by_reason,
            routes,
        }
    }

    /// Reset all counters and learned route costs (mainly for tests).
    pub fn reset(&mut self) {
        self.routes.clear();
        self.inflight = 0;
        self.admitted = 0;
        self.gated = 0;
        self.would_gate = 0;
        self.by_reason = ByReason::default();
    }

    // -- internals ----------------------------------------------------------

    fn decide(&self, path: &str, shape: &str, cookie_header: Option<&str>, now_ms: u64, secret: &[u8]) -> Reason {
        if self.is_open(path) {
            return Reason::Open;
        }
        if self.inflight < self.config.capacity {
            return Reason::UnderBudget;
        }
        // Over budget: cheap pages keep flowing, returning visitors are favored,
        // brand-new strangers wait.
        if self.cost_of_shape(shape) == Cost::Cheap {
            return Reason::Cheap;
        }
        if let Some(header) = cookie_header
            && let Some(value) = cookie::read_cookie(header, &self.config.cookie_name)
            && verify_cookie(secret, &value, now_ms, self.config.cookie_ttl_ms)
        {
            return Reason::Returning;
        }
        Reason::Gate
    }

    fn admit(&mut self, reason: Reason, shape: String) -> (Decision, Option<Admission>) {
        self.admitted += 1;
        match reason {
            Reason::Open => self.by_reason.open += 1,
            Reason::UnderBudget => self.by_reason.under_budget += 1,
            Reason::Cheap => self.by_reason.cheap += 1,
            Reason::Returning => self.by_reason.returning += 1,
            Reason::Gate => unreachable!("gate is handled before admit"),
        }
        self.inflight += 1;
        (Decision::Allow, Some(Admission { shape }))
    }

    fn build_gate(&self, now_ms: u64, secret: &[u8], rand_nonce: u64) -> Decision {
        let value = issue_cookie(secret, now_ms, rand_nonce);
        let set_cookie = cookie::serialize_cookie(&self.config.cookie_name, &value, self.config.cookie_ttl_ms);
        Decision::Gate {
            status: 503,
            retry_after_secs: self.retry_after_secs,
            set_cookie: Some(set_cookie),
            body: waiting_page(self.retry_after_secs),
            content_type: "text/html; charset=utf-8",
        }
    }

    fn is_open(&self, path: &str) -> bool {
        self.config.open_paths.iter().any(
            |entry| {
                if entry.ends_with('/') { path == entry || path.starts_with(entry.as_str()) } else { path == entry }
            },
        )
    }

    fn cost_of_shape(&self, shape: &str) -> Cost {
        match self.routes.get(shape) {
            Some(r) => self.cost_of_state(r),
            None => Cost::Expensive, // unmeasured => expensive (protect the server)
        }
    }

    fn cost_of_state(&self, r: &RouteState) -> Cost {
        if r.samples == 0 || r.ewma_ms >= self.config.expensive_ms { Cost::Expensive } else { Cost::Cheap }
    }

    fn record_cost(&mut self, shape: &str, ms: f64) {
        let alpha = self.config.ewma_alpha;
        match self.routes.get_mut(shape) {
            Some(r) => {
                r.ewma_ms = alpha * ms + (1.0 - alpha) * r.ewma_ms;
                r.samples += 1;
            }
            None => {
                self.routes.insert(shape.to_string(), RouteState { ewma_ms: ms, samples: 1 });
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Small numeric helpers
// ---------------------------------------------------------------------------

/// Clamp an EWMA alpha into `(0, 1]`; fall back to `0.3` for junk input.
fn clamp01(n: f64) -> f64 {
    if !n.is_finite() || n <= 0.0 {
        0.3
    } else if n > 1.0 {
        1.0
    } else {
        n
    }
}

/// `Retry-After` seconds from a patience in ms: ceil to whole seconds, min 1.
fn retry_after_from(patience_ms: u64) -> u64 {
    let secs = patience_ms / 1_000 + u64::from(!patience_ms.is_multiple_of(1_000));
    secs.max(1)
}

/// Round to two decimals for stats display.
fn round2(n: f64) -> f64 {
    (n * 100.0).round() / 100.0
}

// ===========================================================================
// Tests
// ===========================================================================

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &[u8] = b"test-secret-value";

    /// Extract a cookie value (`name=value`) from a `Set-Cookie` header string.
    fn cookie_value_from_set_cookie(set_cookie: &str) -> String {
        let first = set_cookie.split(';').next().unwrap();
        let eq = first.find('=').unwrap();
        first[eq + 1..].to_string()
    }

    /// Pull the `Set-Cookie` value out of a gate decision.
    fn set_cookie_of(d: &Decision) -> String {
        match d {
            Decision::Gate { set_cookie, .. } => set_cookie.clone().unwrap(),
            _ => panic!("expected a Gate decision, got {d:?}"),
        }
    }

    // -- route shaping ------------------------------------------------------

    #[test]
    fn route_shape_folds_numeric_hex_and_uuid() {
        assert_eq!(route_shape("get", "/user/42/commit/9f3c8a2b1d"), "GET /user/#/commit/#");
        // UUID folds; a short hex-ish token does not.
        assert_eq!(route_shape("GET", "/items/550e8400-e29b-41d4-a716-446655440000/edit"), "GET /items/#/edit");
        assert_eq!(route_shape("post", "/user/abc123/x"), "POST /user/abc123/x");
        // Root and method defaulting.
        assert_eq!(route_shape("", "/"), "GET /");
        // Query strings are stripped by the gate (path_of), not route_shape,
        // but route_shape leaves non-id words alone.
        assert_eq!(route_shape("GET", "/search/term"), "GET /search/term");
    }

    #[test]
    fn gate_strips_query_and_fragment_for_shape() {
        // Observe mode so nothing blocks; two targets that differ only by query
        // must land on one shape.
        let mut gate = Gate::new(Config::default());
        let (_, a) = gate.on_request("GET", "/p?x=1", None, 0, SECRET, 0);
        gate.on_finish(a.unwrap(), 5.0);
        let (_, b) = gate.on_request("GET", "/p#frag", None, 0, SECRET, 0);
        gate.on_finish(b.unwrap(), 5.0);
        let stats = gate.stats();
        assert_eq!(stats.routes.len(), 1);
        assert_eq!(stats.routes[0].shape, "GET /p");
        assert_eq!(stats.routes[0].samples, 2);
    }

    // -- observe mode -------------------------------------------------------

    #[test]
    fn observe_never_gates_even_flooded_past_capacity() {
        let mut gate = Gate::new(Config { capacity: 1, mode: Mode::Observe, ..Config::default() });
        // Fire 20 expensive, never-finished requests with no cookie. All allowed.
        for i in 0..20 {
            let (d, adm) = gate.on_request("GET", "/expensive", None, 1_000, SECRET, i);
            assert_eq!(d, Decision::Allow, "observe must never gate");
            assert!(adm.is_some());
        }
        let stats = gate.stats();
        assert_eq!(stats.gated, 0, "observe never actually gates");
        assert!(stats.would_gate > 0, "but it counts what it would gate");
        assert_eq!(stats.inflight, 20);
        assert_eq!(stats.admitted, 20);
    }

    // -- protect mode: the gate --------------------------------------------

    /// Fill a capacity-1 protect gate so the next request is over budget.
    fn over_budget_protect() -> Gate {
        let mut gate = Gate::new(Config { capacity: 1, mode: Mode::Protect, ..Config::default() });
        // One admitted, never finished → inflight == capacity.
        let (d, adm) = gate.on_request("GET", "/seed", None, 1_000, SECRET, 0);
        assert_eq!(d, Decision::Allow);
        assert!(adm.is_some());
        gate
    }

    #[test]
    fn protect_gates_new_stranger_with_503_page_and_cookie() {
        let mut gate = over_budget_protect();
        let (d, adm) = gate.on_request("GET", "/dashboard", None, 1_000, SECRET, 7);
        assert!(adm.is_none(), "a gated request is not in flight");
        match &d {
            Decision::Gate { status, retry_after_secs, set_cookie, body, content_type } => {
                assert_eq!(*status, 503);
                assert_eq!(*retry_after_secs, 4); // 4000ms patience → 4s
                assert!(set_cookie.is_some());
                assert!(set_cookie.as_ref().unwrap().starts_with("wicket="));
                assert!(body.contains("<meta http-equiv=\"refresh\" content=\"4\">"));
                assert!(!body.contains("<script"), "waiting page must be JS-free");
                assert_eq!(*content_type, "text/html; charset=utf-8");
            }
            other => panic!("expected Gate, got {other:?}"),
        }
        let stats = gate.stats();
        assert_eq!(stats.gated, 1);
        assert_eq!(stats.would_gate, 1);
    }

    #[test]
    fn protect_allows_open_path_over_budget() {
        let mut gate = over_budget_protect();
        let (d, adm) = gate.on_request("GET", "/robots.txt", None, 1_000, SECRET, 1);
        assert_eq!(d, Decision::Allow, "open paths are never gated");
        assert!(adm.is_some());
        // Prefix open path, too.
        let (d, adm) = gate.on_request("GET", "/.well-known/acme", None, 1_000, SECRET, 2);
        assert_eq!(d, Decision::Allow);
        assert!(adm.is_some());
        assert_eq!(gate.stats().by_reason.open, 2);
    }

    #[test]
    fn protect_allows_returning_visitor_with_replayed_cookie() {
        // First, provoke a gate to obtain a genuine Set-Cookie.
        let mut gate = over_budget_protect();
        let (gated, _) = gate.on_request("GET", "/dashboard", None, 1_000, SECRET, 99);
        let cookie_val = cookie_value_from_set_cookie(&set_cookie_of(&gated));
        let header = format!("wicket={cookie_val}");

        // Replaying that cookie, still over budget, is admitted as returning.
        let (d, adm) = gate.on_request("GET", "/dashboard", Some(&header), 1_500, SECRET, 100);
        assert_eq!(d, Decision::Allow, "a valid cookie favors the visitor");
        assert!(adm.is_some());
        assert_eq!(gate.stats().by_reason.returning, 1);
    }

    #[test]
    fn protect_rejects_forged_tampered_and_expired_cookies() {
        let mut gate = over_budget_protect();

        // Forged: right shape, wrong signature.
        let forged = "wicket=v1.1000.123.deadbeef";
        let (d, _) = gate.on_request("GET", "/dashboard", Some(forged), 1_000, SECRET, 1);
        assert!(matches!(d, Decision::Gate { .. }), "forged cookie is rejected");

        // Tampered: take a real cookie and flip a character of the MAC.
        let real = issue_cookie(SECRET, 1_000, 5);
        let mut tampered = real.clone();
        let last = tampered.pop().unwrap();
        tampered.push(if last == 'a' { 'b' } else { 'a' });
        let header = format!("wicket={tampered}");
        let (d, _) = gate.on_request("GET", "/dashboard", Some(&header), 1_000, SECRET, 2);
        assert!(matches!(d, Decision::Gate { .. }), "tampered cookie is rejected");

        // Expired: valid signature but issued long before `now - ttl`.
        let old = issue_cookie(SECRET, 1_000, 6);
        let header = format!("wicket={old}");
        let way_later = 1_000 + Config::default().cookie_ttl_ms + 1;
        let (d, _) = gate.on_request("GET", "/dashboard", Some(&header), way_later, SECRET, 3);
        assert!(matches!(d, Decision::Gate { .. }), "expired cookie is rejected");

        // Wrong secret: a cookie minted under another key does not verify.
        let other = issue_cookie(b"a-different-secret", 1_000, 7);
        let header = format!("wicket={other}");
        let (d, _) = gate.on_request("GET", "/dashboard", Some(&header), 1_000, SECRET, 4);
        assert!(matches!(d, Decision::Gate { .. }), "cookie under a different secret is rejected");
    }

    // -- EWMA cost ----------------------------------------------------------

    #[test]
    fn ewma_makes_a_fast_route_cheap_and_unmeasured_expensive() {
        let mut gate = Gate::new(Config { capacity: 1, mode: Mode::Protect, ..Config::default() });

        // Measure /fast as genuinely fast, then release it (inflight back to 0).
        let (_, adm) = gate.on_request("GET", "/fast", None, 1_000, SECRET, 0);
        gate.on_finish(adm.unwrap(), 5.0);
        // A few more fast samples to be sure the EWMA stays well under 150ms.
        for _ in 0..3 {
            let (_, adm) = gate.on_request("GET", "/fast", None, 1_000, SECRET, 0);
            gate.on_finish(adm.unwrap(), 5.0);
        }

        // Now go over budget with an unmeasured /slow request left in flight.
        let (d, _slow) = gate.on_request("GET", "/slow", None, 1_000, SECRET, 0);
        assert_eq!(d, Decision::Allow, "first /slow is under budget");

        // Over budget: the cheap /fast route is still allowed...
        let (d, adm) = gate.on_request("GET", "/fast", None, 1_000, SECRET, 0);
        assert_eq!(d, Decision::Allow, "a cheap route keeps flowing");
        assert!(adm.is_some());
        gate.on_finish(adm.unwrap(), 5.0);

        // ...while an unmeasured (assumed expensive) stranger is gated.
        let (d, _) = gate.on_request("GET", "/brand-new", None, 1_000, SECRET, 0);
        assert!(matches!(d, Decision::Gate { .. }), "an unmeasured route is treated as expensive");

        // Confirm the learned classification via stats.
        let stats = gate.stats();
        let fast = stats.routes.iter().find(|r| r.shape == "GET /fast").unwrap();
        assert_eq!(fast.cost, Cost::Cheap);
        assert!(fast.ewma_ms < 150.0);
    }

    #[test]
    fn a_route_measured_slow_becomes_expensive() {
        let mut gate = Gate::new(Config::default());
        let (_, adm) = gate.on_request("GET", "/heavy", None, 0, SECRET, 0);
        gate.on_finish(adm.unwrap(), 500.0); // well above expensive_ms=150
        let stats = gate.stats();
        let heavy = stats.routes.iter().find(|r| r.shape == "GET /heavy").unwrap();
        assert_eq!(heavy.cost, Cost::Expensive);
        assert!(heavy.ewma_ms >= 150.0);
    }

    // -- cookie helpers (unit) ----------------------------------------------

    #[test]
    fn cookie_roundtrip_and_ttl_with_injected_time() {
        let ttl = 10_000;
        let c = issue_cookie(SECRET, 1_000, 42);
        // Valid immediately and within TTL.
        assert!(verify_cookie(SECRET, &c, 1_000, ttl));
        assert!(verify_cookie(SECRET, &c, 1_000 + ttl, ttl)); // boundary: now - issued == ttl
        // Just past TTL → invalid (no sleeps, pure injected time).
        assert!(!verify_cookie(SECRET, &c, 1_000 + ttl + 1, ttl));
        // Issued implausibly in the future → invalid.
        let future = issue_cookie(SECRET, 1_000_000, 42);
        assert!(!verify_cookie(SECRET, &future, 1_000, ttl));
        // Malformed shapes → invalid.
        assert!(!verify_cookie(SECRET, "not-a-cookie", 1_000, ttl));
        assert!(!verify_cookie(SECRET, "v1.1000.42", 1_000, ttl));
        assert!(!verify_cookie(SECRET, "v2.1000.42.abcd", 1_000, ttl));
    }

    // -- waiting page -------------------------------------------------------

    #[test]
    fn waiting_page_is_self_refreshing_and_js_free() {
        let page = waiting_page(3);
        assert!(page.contains("<meta http-equiv=\"refresh\" content=\"3\">"));
        assert!(page.contains("3 seconds"));
        assert!(!page.contains("<script"));
        // Singular wording when retry is 1.
        assert!(waiting_page(1).contains("1 second \u{2014}"));
    }

    // -- stats / reset ------------------------------------------------------

    #[test]
    fn reset_clears_counters_and_routes() {
        let mut gate = Gate::new(Config::default());
        let (_, adm) = gate.on_request("GET", "/x/1", None, 0, SECRET, 0);
        gate.on_finish(adm.unwrap(), 10.0);
        assert!(!gate.stats().routes.is_empty());
        gate.reset();
        let s = gate.stats();
        assert_eq!(s.admitted, 0);
        assert_eq!(s.inflight, 0);
        assert!(s.routes.is_empty());
        assert_eq!(s.by_reason, ByReason::default());
    }

    #[test]
    fn on_finish_decrements_inflight() {
        let mut gate = Gate::new(Config::default());
        let (_, a) = gate.on_request("GET", "/a", None, 0, SECRET, 0);
        let (_, b) = gate.on_request("GET", "/b", None, 0, SECRET, 0);
        assert_eq!(gate.stats().inflight, 2);
        gate.on_finish(a.unwrap(), 1.0);
        assert_eq!(gate.stats().inflight, 1);
        gate.on_finish(b.unwrap(), 1.0);
        assert_eq!(gate.stats().inflight, 0);
    }

    #[test]
    fn config_clamps_are_applied() {
        let gate = Gate::new(Config {
            capacity: 0,        // -> 1
            ewma_alpha: 5.0,    // -> 1.0
            cookie_ttl_ms: 0,   // -> 1
            patience_ms: 2_500, // -> ceil = 3s
            ..Config::default()
        });
        assert_eq!(gate.config.capacity, 1);
        assert_eq!(gate.config.ewma_alpha, 1.0);
        assert_eq!(gate.config.cookie_ttl_ms, 1);
        assert_eq!(gate.retry_after_secs, 3);
    }
}
