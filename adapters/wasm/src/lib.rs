//! # wicketgate-wasm — the real Wicketgate engine, in WebAssembly
//!
//! A thin [`wasm_bindgen`] wrapper around [`wicketgate_core`], the pure,
//! deterministic Rust crate that makes Wicketgate's admission decision. Compiled
//! to `wasm32-unknown-unknown`, it lets **any** JavaScript runtime — Node, Deno,
//! Bun, or a browser — run the *exact same measured logic* the Rust reverse proxy
//! and the edge (Cloudflare Worker) adapter run. It is not a reimplementation of
//! the gate in JS; it *is* the gate, compiled.
//!
//! The core is impure-input-driven on purpose: it holds no clock, no RNG and no
//! secret, so this wrapper simply passes the host's `nowMs`, `randNonce` and
//! `secret` straight through. See the crate README for the JS API shape.
//!
//! ## Why tokens instead of handing back the `Admission`
//!
//! `wasm_bindgen` can't cleanly hand an opaque Rust value (the core's
//! [`Admission`]) to JS and take it back later. So on an *allow* we stash the
//! `Admission` in an internal map keyed by a small numeric `token` and return the
//! token; `onFinish(token, elapsedMs)` looks it up, consumes it, and calls the
//! core's `on_finish`. One token is good for exactly one finish.

use std::collections::HashMap;

use js_sys::{Array, Object, Reflect, Uint8Array};
use wasm_bindgen::prelude::*;
use wicketgate_core::{Admission, Config, Cost, Decision, Gate, Mode};

// ---------------------------------------------------------------------------
// Small JS-object helpers (no serde dependency — plain js-sys)
// ---------------------------------------------------------------------------

/// Read a property off a JS value, or `undefined` if it isn't there.
fn get(obj: &JsValue, key: &str) -> JsValue {
    Reflect::get(obj, &JsValue::from_str(key)).unwrap_or(JsValue::UNDEFINED)
}

/// Set a property on a JS object. Setting on a fresh `Object` cannot fail, so the
/// `Result` is intentionally discarded.
fn set(obj: &JsValue, key: &str, value: &JsValue) {
    let _ = Reflect::set(obj, &JsValue::from_str(key), value);
}

/// Coerce a JS `secret` argument (a string or a `Uint8Array`) to raw bytes.
fn secret_bytes(secret: &JsValue) -> Result<Vec<u8>, JsValue> {
    if let Some(s) = secret.as_string() {
        return Ok(s.into_bytes());
    }
    if let Some(bytes) = secret.dyn_ref::<Uint8Array>() {
        return Ok(bytes.to_vec());
    }
    Err(JsValue::from_str("secret must be a string or a Uint8Array"))
}

fn mode_str(mode: Mode) -> &'static str {
    match mode {
        Mode::Observe => "observe",
        Mode::Protect => "protect",
    }
}

fn cost_str(cost: Cost) -> &'static str {
    match cost {
        Cost::Cheap => "cheap",
        Cost::Expensive => "expensive",
    }
}

/// Build a [`Config`] from a JS options object, starting from the core defaults
/// and overriding only the fields that are actually present. Accepts camelCase
/// keys: `capacity`, `mode` (`"observe"`/`"protect"`), `patienceMs`,
/// `expensiveMs`, `ewmaAlpha`, `cookieTtlMs`, `cookieName`, `openPaths`.
fn config_from_options(options: &JsValue) -> Config {
    let mut cfg = Config::default();
    if !options.is_object() {
        return cfg; // undefined / null / non-object → all defaults
    }

    if let Some(n) = get(options, "capacity").as_f64() {
        cfg.capacity = n.max(0.0) as u32;
    }
    if let Some(s) = get(options, "mode").as_string() {
        cfg.mode = match s.to_ascii_lowercase().as_str() {
            "protect" => Mode::Protect,
            "observe" => Mode::Observe,
            _ => cfg.mode,
        };
    }
    if let Some(n) = get(options, "patienceMs").as_f64() {
        cfg.patience_ms = n.max(0.0) as u64;
    }
    if let Some(n) = get(options, "expensiveMs").as_f64() {
        cfg.expensive_ms = n;
    }
    if let Some(n) = get(options, "ewmaAlpha").as_f64() {
        cfg.ewma_alpha = n;
    }
    if let Some(n) = get(options, "cookieTtlMs").as_f64() {
        cfg.cookie_ttl_ms = n.max(0.0) as u64;
    }
    if let Some(s) = get(options, "cookieName").as_string() {
        cfg.cookie_name = s;
    }
    let paths = get(options, "openPaths");
    if Array::is_array(&paths) {
        let mut v = Vec::new();
        for item in Array::from(&paths).iter() {
            if let Some(s) = item.as_string() {
                v.push(s);
            }
        }
        cfg.open_paths = v;
    }

    cfg
}

// ---------------------------------------------------------------------------
// The gate, wrapped for JS
// ---------------------------------------------------------------------------

/// A cost-aware admission gate, backed by the real `wicketgate-core` engine.
///
/// Single-threaded by design — matching both the core and JS's single event
/// loop. Construct one with an options object; call [`WicketGate::on_request`]
/// per request and [`WicketGate::on_finish`] when a response completes.
#[wasm_bindgen]
pub struct WicketGate {
    gate: Gate,
    /// Live admissions awaiting their `onFinish`, keyed by the token handed to JS.
    admissions: HashMap<u32, Admission>,
    next_token: u32,
}

#[wasm_bindgen]
impl WicketGate {
    /// Build a gate from a JS options object (see [`config_from_options`] for the
    /// accepted keys). Called with no argument, every field takes the core
    /// default (observe mode, capacity 8, …).
    #[wasm_bindgen(constructor)]
    pub fn new(options: JsValue) -> WicketGate {
        WicketGate {
            gate: Gate::new(config_from_options(&options)),
            admissions: HashMap::new(),
            next_token: 1,
        }
    }

    /// Decide one request.
    ///
    /// Returns a plain JS object:
    /// * allowed → `{ decision: "allow", token: <number> }` — keep `token` and
    ///   pass it to [`WicketGate::on_finish`] when the response is done.
    /// * gated → `{ decision: "gate", status: 503, retryAfterSecs, setCookie,
    ///   body, contentType }` — send that response as-is.
    ///
    /// `cookieHeader` is the raw `Cookie:` header (or `null`); `nowMs` the host
    /// clock in ms; `secret` a string or `Uint8Array` signing key; `randNonce` a
    /// caller-supplied nonce used only when a cookie is minted.
    #[wasm_bindgen(js_name = onRequest)]
    pub fn on_request(
        &mut self,
        method: &str,
        path: &str,
        cookie_header: Option<String>,
        now_ms: f64,
        secret: JsValue,
        rand_nonce: f64,
    ) -> Result<Object, JsValue> {
        let secret = secret_bytes(&secret)?;
        let (decision, admission) = self.gate.on_request(
            method,
            path,
            cookie_header.as_deref(),
            now_ms as u64,
            &secret,
            rand_nonce as u64,
        );

        let out = Object::new();
        match decision {
            Decision::Allow => {
                let token = self.next_token;
                self.next_token = self.next_token.wrapping_add(1);
                // `on_request` only returns `None` on a gate, so this is always
                // `Some` here; be defensive rather than panic in wasm.
                if let Some(adm) = admission {
                    self.admissions.insert(token, adm);
                }
                set(&out, "decision", &JsValue::from_str("allow"));
                set(&out, "token", &JsValue::from_f64(token as f64));
            }
            Decision::Gate {
                status,
                retry_after_secs,
                set_cookie,
                body,
                content_type,
            } => {
                set(&out, "decision", &JsValue::from_str("gate"));
                set(&out, "status", &JsValue::from_f64(status as f64));
                set(&out, "retryAfterSecs", &JsValue::from_f64(retry_after_secs as f64));
                match set_cookie {
                    Some(c) => set(&out, "setCookie", &JsValue::from_str(&c)),
                    None => set(&out, "setCookie", &JsValue::NULL),
                }
                set(&out, "body", &JsValue::from_str(&body));
                set(&out, "contentType", &JsValue::from_str(content_type));
            }
        }
        Ok(out)
    }

    /// Finish an admitted request: consume its `token`, release the in-flight
    /// slot and fold `elapsedMs` into the route's measured cost. Returns `true`
    /// if the token was live, `false` if it was unknown or already finished.
    #[wasm_bindgen(js_name = onFinish)]
    pub fn on_finish(&mut self, token: f64, elapsed_ms: f64) -> bool {
        match self.admissions.remove(&(token as u32)) {
            Some(adm) => {
                self.gate.on_finish(adm, elapsed_ms);
                true
            }
            None => false,
        }
    }

    /// A snapshot of counters and learned per-route costs as a plain JS object:
    /// `{ mode, capacity, inflight, admitted, gated, wouldGate,
    ///    byReason: { open, underBudget, cheap, returning },
    ///    routes: [{ shape, ewmaMs, samples, cost }] }`.
    pub fn stats(&self) -> Object {
        let s = self.gate.stats();
        let out = Object::new();
        set(&out, "mode", &JsValue::from_str(mode_str(s.mode)));
        set(&out, "capacity", &JsValue::from_f64(s.capacity as f64));
        set(&out, "inflight", &JsValue::from_f64(s.inflight as f64));
        set(&out, "admitted", &JsValue::from_f64(s.admitted as f64));
        set(&out, "gated", &JsValue::from_f64(s.gated as f64));
        set(&out, "wouldGate", &JsValue::from_f64(s.would_gate as f64));

        let by_reason = Object::new();
        set(&by_reason, "open", &JsValue::from_f64(s.by_reason.open as f64));
        set(&by_reason, "underBudget", &JsValue::from_f64(s.by_reason.under_budget as f64));
        set(&by_reason, "cheap", &JsValue::from_f64(s.by_reason.cheap as f64));
        set(&by_reason, "returning", &JsValue::from_f64(s.by_reason.returning as f64));
        set(&out, "byReason", &by_reason);

        let routes = Array::new();
        for r in &s.routes {
            let ro = Object::new();
            set(&ro, "shape", &JsValue::from_str(&r.shape));
            set(&ro, "ewmaMs", &JsValue::from_f64(r.ewma_ms));
            set(&ro, "samples", &JsValue::from_f64(r.samples as f64));
            set(&ro, "cost", &JsValue::from_str(cost_str(r.cost)));
            routes.push(&ro);
        }
        set(&out, "routes", &routes);

        out
    }

    /// Reset all counters and learned route costs, and drop any outstanding
    /// admission tokens. Mainly for tests.
    pub fn reset(&mut self) {
        self.gate.reset();
        self.admissions.clear();
        self.next_token = 1;
    }
}

// ---------------------------------------------------------------------------
// Free functions (the core's stateless helpers)
// ---------------------------------------------------------------------------

/// The folded `"METHOD /shape"` cost key for a request — numeric, long-hex and
/// UUID path segments collapse to `#`. Mirrors the core exactly.
#[wasm_bindgen(js_name = routeShape)]
pub fn route_shape(method: &str, path: &str) -> String {
    wicketgate_core::route_shape(method, path)
}

/// The tiny, no-JavaScript, self-refreshing HTML waiting page served with a 503.
#[wasm_bindgen(js_name = waitingPage)]
pub fn waiting_page(retry_after_secs: f64) -> String {
    wicketgate_core::waiting_page(retry_after_secs.max(0.0) as u64)
}
