//! `wicketgate-core` for JavaScript. This only turns JavaScript values into Rust ones and back;
//! every decision is made in [`wicketgate_core::Door`].

use js_sys::{Array, Math, Object, Reflect, Uint8Array};
use wasm_bindgen::prelude::*;
use wicketgate_core::{Act, Door, Greeting, Lane, Limits, Settings, Signer, Verdict, Visit};

#[wasm_bindgen(typescript_custom_section)]
const TYPES: &str = r#"
export type Lane = "open" | "regular" | "newcomer" | "search" | "assistant" | "stranger" | "collector" | "impostor";

export interface Options {
  /** Signs the cookies. Keep it the same across restarts and processes. */
  secret: string | Uint8Array;
  /** How many requests the app can work on at once. Default 2. */
  capacity?: number;
  /** "observe" (the default) makes nobody wait and counts who would have; "protect" acts on it. */
  mode?: "observe" | "protect";
  /** Share of the app's time that may be used, 0 to 1. Default 0.7. */
  target?: number;
  /** Most of that time strangers may use together, 0 to 1. Default 0.4. */
  strangers?: number;
  /** "limit" (the default) gives requests in the "collector" lane a small share, "block" refuses them. */
  collectors?: "limit" | "block";
  /** Size of that share, 0 to 1. Default 0.1. */
  collectorsShare?: number;
  /** More paths that never wait. "*" is part of one segment, "**" any number of segments. */
  open?: string[];
  /** Forget requests that were never finished after this many milliseconds. Off by default. */
  forgetMs?: number;
}

export interface Visit {
  method: string;
  /** As in the request line: the path, percent-encoded, with the query. */
  url: string;
  ip?: string | null;
  userAgent?: string | null;
  accept?: string | null;
  cookie?: string | null;
  https?: boolean;
  /** Set it if you know who this is; otherwise the cookie decides. */
  lane?: Lane | null;
}

export interface Greeting {
  /** "go": handle it now. "line": hold it until `called()` names the token. "reply": send the answer below. */
  act: "go" | "line" | "reply";
  token?: number;
  status?: number;
  headers?: [string, string][];
  body?: string;
  /** With "go" and "line": add this `Set-Cookie` header if the app answers with an HTML page. */
  cookie?: string;
  lane: Lane;
  /** What the gate would do in "protect" mode. */
  verdict: "admit" | "wait" | "refuse";
  why: string;
  expectedMs: number;
}

export interface Count { admitted: number; waited: number; refused: number }

export interface Stats {
  mode: "observe" | "protect";
  capacity: number;
  /** Admitted and not finished, those in line included. */
  inFlight: number;
  inLine: number;
  /** Seconds of work the app still has ahead of it. */
  backlogS: number;
  /** How much of the budget is left, 0 to 1. */
  budgetLeft: number;
  strangersBudgetLeft: number;
  lanes: Record<Lane, Count>;
  /** The kinds of page that used the most time. */
  pages: { label: string; costMs: number; measured: boolean; requests: number; totalMs: number }[];
}
"#;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = "Options")]
    pub type JsOptions;
    #[wasm_bindgen(typescript_type = "Visit")]
    pub type JsVisit;
    #[wasm_bindgen(typescript_type = "Greeting")]
    pub type JsGreeting;
    #[wasm_bindgen(typescript_type = "Stats")]
    pub type JsStats;
}

fn get(from: &JsValue, key: &str) -> Option<JsValue> {
    Reflect::get(from, &key.into()).ok().filter(|v| !v.is_undefined() && !v.is_null())
}

fn text(from: &JsValue, key: &str) -> Option<String> {
    get(from, key)?.as_string()
}

fn set(on: &Object, key: &str, value: impl Into<JsValue>) {
    // A plain object takes any property.
    let _ = Reflect::set(on, &key.into(), &value.into());
}

/// A number between `least` and `most`, or an error that names the option.
fn number(from: &JsValue, key: &str, otherwise: f64, least: f64, most: f64) -> Result<f64, JsError> {
    let Some(v) = get(from, key) else { return Ok(otherwise) };
    v.as_f64().filter(|n| (least..=most).contains(n)).ok_or_else(|| JsError::new(&format!("`{key}` must be a number from {least} to {most}")))
}

fn choice(from: &JsValue, key: &str, first: &str, second: &str) -> Result<bool, JsError> {
    match get(from, key) {
        None => Ok(false),
        Some(v) if v.as_string().as_deref() == Some(first) => Ok(false),
        Some(v) if v.as_string().as_deref() == Some(second) => Ok(true),
        Some(_) => Err(JsError::new(&format!("`{key}` must be \"{first}\" or \"{second}\""))),
    }
}

/// The gate. It reads no clock: `nowMs` is `performance.now()`, or any clock that never goes
/// back, and `unixMs` is `Date.now()`.
#[wasm_bindgen]
pub struct WicketGate {
    door: Door,
}

#[wasm_bindgen]
impl WicketGate {
    #[wasm_bindgen(constructor)]
    pub fn new(options: &JsOptions, now_ms: f64) -> Result<Self, JsError> {
        let secret = match get(options, "secret") {
            Some(s) if s.is_string() => s.as_string().unwrap_or_default().into_bytes(),
            Some(s) => s.dyn_into::<Uint8Array>().map(|b| b.to_vec()).unwrap_or_default(),
            None => Vec::new(),
        };
        if secret.is_empty() {
            return Err(JsError::new("`secret` must be a string or a Uint8Array, and not empty"));
        }
        let open = match get(options, "open") {
            None => Vec::new(),
            Some(list) if Array::is_array(&list) => Array::from(&list).iter().filter_map(|p| p.as_string()).collect(),
            Some(_) => return Err(JsError::new("`open` must be a list of paths")),
        };
        let usual = Limits::default();
        let settings = Settings {
            limits: Limits {
                capacity: number(options, "capacity", usual.capacity, 0.1, 100_000.0)?,
                target: number(options, "target", usual.target, 0.05, 1.0)?,
                strangers: number(options, "strangers", usual.strangers, 0.01, 1.0)?,
                collectors: number(options, "collectorsShare", usual.collectors, 0.01, 1.0)?,
            },
            protect: choice(options, "mode", "observe", "protect")?,
            block_collectors: choice(options, "collectors", "limit", "block")?,
            open,
            forget_ms: get(options, "forgetMs").and_then(|v| v.as_f64()),
        };
        let half = || (Math::random() * 4_294_967_296.0) as u64;
        Ok(Self { door: Door::new(settings, Signer::from_secret(&secret), half() << 32 | half(), now_ms) })
    }

    /// Decides what happens to a request. Ask `called` afterwards who else may go.
    pub fn arrive(&mut self, visit: &JsVisit, now_ms: f64, unix_ms: f64) -> Result<JsGreeting, JsError> {
        let (method, url) = (text(visit, "method").unwrap_or_default(), text(visit, "url").unwrap_or_default());
        let (path, query) = url.split_once('?').map_or((url.as_str(), None), |(p, q)| (p, Some(q)));
        let (agent, accept, cookie) = (text(visit, "userAgent").unwrap_or_default(), text(visit, "accept"), text(visit, "cookie"));
        let lane = match text(visit, "lane") {
            None => None,
            Some(name) => Some(Lane::named(&name).ok_or_else(|| JsError::new(&format!("there is no lane called \"{name}\"")))?),
        };
        let greeting = self.door.arrive(&Visit {
            now_ms,
            unix_s: (unix_ms / 1000.0) as u64,
            method: &method,
            path,
            query,
            ip: text(visit, "ip").and_then(|s| s.parse().ok()),
            user_agent: &agent,
            accept: accept.as_deref(),
            cookie: cookie.as_deref(),
            https: get(visit, "https").is_some_and(|v| v.is_truthy()),
            lane,
        });
        Ok(told(greeting))
    }

    /// The app has begun to answer. `workMs` is how long it took, if you measured it yourself.
    pub fn answered(&mut self, token: u32, status: u16, now_ms: f64, work_ms: Option<f64>) {
        self.door.answered(token, status, work_ms, now_ms);
    }

    /// The request is over, or the visitor has left. Call it once for every token.
    pub fn finish(&mut self, token: u32, bytes: f64, now_ms: f64) {
        self.door.finish(token, bytes as u64, now_ms);
    }

    /// Takes places back from requests that hold them for too long. See `nextTick`.
    pub fn tick(&mut self, now_ms: f64) {
        self.door.tick(now_ms);
    }

    /// When `tick` has to be called even if nothing else happens, on the clock of `nowMs`.
    #[wasm_bindgen(js_name = nextTick)]
    pub fn next_tick(&self) -> Option<f64> {
        self.door.next_tick()
    }

    /// Tokens from the line whose turn has come since the last call. Ask after every other call.
    pub fn called(&mut self) -> Vec<u32> {
        self.door.called()
    }

    #[wasm_bindgen(js_name = setMode)]
    pub fn set_mode(&mut self, #[wasm_bindgen(unchecked_param_type = "\"observe\" | \"protect\"")] mode: &str) {
        self.door.set_protect(mode == "protect");
    }

    pub fn stats(&mut self, now_ms: f64) -> JsStats {
        js_sys::JSON::parse(&self.door.stats(now_ms).json()).unwrap_or_default().unchecked_into()
    }
}

fn told(g: Greeting) -> JsGreeting {
    let o = Object::new();
    match g.act {
        Act::Go(token) => {
            set(&o, "act", "go");
            set(&o, "token", token);
        }
        Act::Line(token) => {
            set(&o, "act", "line");
            set(&o, "token", token);
        }
        Act::Reply(r) => {
            set(&o, "act", "reply");
            set(&o, "status", r.status);
            let headers = Array::new();
            for (name, value) in r.headers {
                headers.push(&Array::<JsValue>::of(&[name.into(), value.into()]));
            }
            set(&o, "headers", headers);
            set(&o, "body", r.body);
        }
    }
    if let Some(cookie) = g.cookie {
        set(&o, "cookie", cookie);
    }
    set(&o, "lane", g.lane.name());
    set(
        &o,
        "verdict",
        match g.verdict {
            Verdict::Admit => "admit",
            Verdict::Wait(_) => "wait",
            Verdict::Refuse => "refuse",
        },
    );
    set(&o, "why", g.why);
    set(&o, "expectedMs", g.expected_ms);
    JsValue::from(o).unchecked_into()
}
