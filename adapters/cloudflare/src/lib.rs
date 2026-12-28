//! Wicketgate as a Cloudflare Worker. The decisions are made by `wicketgate-core`, the engine of
//! the proxy, compiled to WebAssembly.
//!
//! A budget only means something if it is counted in one place, and a Worker runs in many. So
//! one Durable Object, [`Gate`], holds the engine and the waiting line for the whole site. The
//! Worker asks it about every request, and the answer is slow to come if the request has to
//! stand in line. Then the Worker fetches the page from the origin and reports what it cost.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use futures_util::future::{Either, select};
use js_sys::{Function, Promise, Reflect, Uint8Array};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use wicketgate_core::pass::split_cookies;
use wicketgate_core::{Act, Door, Limits, Settings, Signer, Visit};
use worker::*;

/// A visitor who leaves is not always noticed, and a Worker may be stopped at any time. After
/// this long the gate stops counting a request it has heard nothing more about.
const FORGET_MS: f64 = 60_000.0;

/// The one gate of the site. It lives in memory: when Cloudflare moves or restarts the object,
/// it starts to learn again.
#[durable_object]
pub struct Gate {
    door: RefCell<Door>,
    /// The name the Worker gave a request, and the door's.
    tokens: RefCell<HashMap<String, u32>>,
    /// Lets go of a request that stands in line.
    line: RefCell<HashMap<u32, Function>>,
}

impl DurableObject for Gate {
    fn new(_state: State, env: Env) -> Self {
        let mut seed = [0; 8];
        random(&mut seed);
        let door = Door::new(settings(&env), signer(&env), u64::from_le_bytes(seed), now());
        Self { door: RefCell::new(door), tokens: RefCell::default(), line: RefCell::default() }
    }

    async fn fetch(&self, req: Request) -> Result<Response> {
        match req.path().as_str() {
            "/arrive" => self.arrive(&req).await,
            "/done" => self.done(&req),
            "/stats" => {
                let json = self.door.borrow_mut().stats(now()).json();
                Ok(ResponseBuilder::new().with_header("content-type", "application/json")?.fixed(json.into_bytes()))
            }
            _ => Response::error("not found", 404),
        }
    }
}

impl Gate {
    async fn arrive(&self, req: &Request) -> Result<Response> {
        let h = req.headers();
        let header = |name: &str| h.get(name).ok().flatten();
        let id = header("x-gate-id").unwrap_or_default();
        let target = header("x-gate-url").unwrap_or_default();
        let (path, query) = target.split_once('?').map_or((target.as_str(), None), |(p, q)| (p, Some(q)));
        let greeting = self.door.borrow_mut().arrive(&Visit {
            now_ms: now(),
            unix_s: Date::now().as_millis() / 1000,
            method: &header("x-gate-method").unwrap_or_default(),
            path,
            query,
            ip: header("x-gate-ip").and_then(|s| s.parse().ok()),
            user_agent: &header("user-agent").unwrap_or_default(),
            accept: header("accept").as_deref(),
            cookie: header("cookie").as_deref(),
            https: header("x-gate-https").is_some(),
            lane: None,
        });
        let answer = match greeting.act {
            Act::Go(token) => {
                self.tokens.borrow_mut().insert(id, token);
                ResponseBuilder::new().with_status(204)
            }
            Act::Line(token) => {
                self.tokens.borrow_mut().insert(id, token);
                self.stand_in_line(token).await;
                ResponseBuilder::new().with_status(204)
            }
            Act::Reply(reply) => {
                let mut answer = ResponseBuilder::new().with_status(reply.status);
                for (name, value) in &reply.headers {
                    answer = answer.with_header(name, value)?;
                }
                self.wake();
                return Ok(answer.fixed(reply.body.into_bytes()));
            }
        };
        self.wake();
        let answer = match greeting.cookie {
            Some(cookie) => answer.with_header("x-gate-cookie", &cookie)?,
            None => answer,
        };
        Ok(answer.empty())
    }

    async fn stand_in_line(&self, token: u32) {
        let turn = Promise::new(&mut |go, _| {
            self.line.borrow_mut().insert(token, go);
        });
        self.wake();
        let mut turn = JsFuture::from(turn);
        // Somebody has to look at the clock while people wait, or a request that never ends
        // would keep its place for ever.
        while self.line.borrow().contains_key(&token) {
            let next = self.door.borrow().next_tick().unwrap_or(f64::INFINITY);
            let pause = Delay::from(Duration::from_millis((next - now()).clamp(1.0, 1000.0) as u64));
            match select(turn, pause).await {
                Either::Left(_) => return,
                Either::Right((_, still)) => turn = still,
            }
            self.door.borrow_mut().tick(now());
            self.wake();
        }
    }

    /// The origin has answered, or the visitor has left.
    fn done(&self, req: &Request) -> Result<Response> {
        let h = req.headers();
        let number = |name: &str| h.get(name).ok().flatten().and_then(|s| s.parse::<f64>().ok());
        let token = h.get("x-gate-id")?.and_then(|id| self.tokens.borrow_mut().remove(&id));
        if let Some(token) = token {
            let mut door = self.door.borrow_mut();
            if let Some(status) = number("x-gate-status") {
                door.answered(token, status as u16, number("x-gate-ms"), now());
            }
            door.finish(token, number("x-gate-bytes").unwrap_or(0.0) as u64, now());
        }
        // Forgotten requests have no use for a name.
        if self.door.borrow_mut().stats(now()).in_flight == 0 {
            self.tokens.borrow_mut().clear();
        }
        if let Some(token) = token
            && let Some(go) = self.line.borrow_mut().remove(&token)
        {
            let _ = go.call0(&JsValue::NULL);
        }
        self.wake();
        Ok(ResponseBuilder::new().with_status(204).empty())
    }

    /// Lets everyone go whose turn has come.
    fn wake(&self) {
        let called = self.door.borrow_mut().called();
        for token in called {
            if let Some(go) = self.line.borrow_mut().remove(&token) {
                let _ = go.call0(&JsValue::NULL);
            }
        }
    }
}

#[event(fetch)]
async fn fetch(req: Request, env: Env, ctx: Context) -> Result<Response> {
    let Some(origin) = var(&env, "ORIGIN") else {
        return Response::error("ORIGIN is not set in wrangler.toml", 500);
    };
    let url = req.url()?;
    let gate = Rc::new(env.durable_object("GATE")?.id_from_name("gate")?.get_stub()?);
    if var(&env, "STATS_PATH").is_some_and(|p| p == url.path()) {
        return gate.fetch_with_request(Request::new("https://gate/stats", Method::Get)?).await;
    }
    let target = url.query().map_or_else(|| url.path().to_owned(), |q| format!("{}?{q}", url.path()));

    let mut id = [0; 16];
    random(&mut id);
    let id: Rc<str> = id.iter().map(|b| format!("{b:02x}")).collect::<String>().into();
    let ask = Request::new("https://gate/arrive", Method::Get)?;
    let h = ask.headers();
    h.set("x-gate-id", &id)?;
    h.set("x-gate-url", &target)?;
    h.set("x-gate-method", req.method().as_ref())?;
    if url.scheme() == "https" {
        h.set("x-gate-https", "1")?;
    }
    let ip_header = var(&env, "IP_HEADER").unwrap_or_else(|| "cf-connecting-ip".into());
    for (from, to) in [(ip_header.as_str(), "x-gate-ip"), ("user-agent", "user-agent"), ("accept", "accept"), ("cookie", "cookie")] {
        if let Some(value) = req.headers().get(from)? {
            h.set(to, &value)?;
        }
    }

    // What the gate is told once this is over, whichever way it ends.
    let report = {
        let gate = gate.clone();
        move |outcome: Option<(u16, f64, String)>| {
            let (gate, id) = (gate.clone(), id.clone());
            ctx.wait_until(async move {
                let told = async {
                    let done = Request::new("https://gate/done", Method::Get)?;
                    done.headers().set("x-gate-id", &id)?;
                    if let Some((status, ms, bytes)) = outcome {
                        done.headers().set("x-gate-status", &status.to_string())?;
                        done.headers().set("x-gate-ms", &ms.to_string())?;
                        done.headers().set("x-gate-bytes", &bytes)?;
                    }
                    gate.fetch_with_request(done).await
                };
                if let Err(e) = told.await {
                    console_error!("could not report to the gate: {e}");
                }
            });
        }
    };

    let mut gone = left(&req);
    let greeting = match select(Box::pin(gate.fetch_with_request(ask)), gone).await {
        Either::Left((greeting, still_here)) => {
            gone = still_here;
            greeting
        }
        Either::Right(_) => {
            report(None);
            return Response::empty();
        }
    };
    let cookie = match greeting {
        Ok(g) if g.status_code() == 204 => g.headers().get("x-gate-cookie")?,
        Ok(reply) => return Ok(reply),
        // A site without its gate is better than a gate without its site.
        Err(e) => {
            console_error!("the gate did not answer, letting the request through: {e}");
            None
        }
    };

    let mut init = RequestInit::new();
    init.with_method(req.method()).with_headers(for_origin(&req)?).with_redirect(RequestRedirect::Manual);
    if let Some(body) = req.inner().body() {
        init.with_body(Some(body.into()));
    }
    let to_origin = Request::new_with_init(&format!("{}{target}", origin.trim_end_matches('/')), &init)?;
    let (stop, start) = (AbortController::default(), now());
    let page = Fetch::Request(to_origin);
    let signal = stop.signal();
    let answer = match select(Box::pin(page.send_with_signal(&signal)), gone).await {
        Either::Left((answer, _)) => answer,
        Either::Right(_) => {
            stop.abort();
            report(None);
            return Response::empty();
        }
    };
    let answer = match answer {
        Ok(answer) => answer,
        Err(e) => {
            report(None);
            console_error!("the origin did not answer: {e}");
            return Response::error("The site did not answer.", 502);
        }
    };
    let bytes = answer.headers().get("content-length")?.unwrap_or_default();
    report(Some((answer.status_code(), now() - start, bytes)));
    let is_page = answer.headers().get("content-type")?.is_some_and(|t| t.starts_with("text/html"));
    match cookie {
        Some(cookie) if is_page => {
            // The headers of a fetched answer cannot be changed, those of a copy can.
            let headers = answer.headers().clone();
            headers.append("set-cookie", &cookie)?;
            Ok(answer.with_headers(headers))
        }
        _ => Ok(answer),
    }
}

/// Resolves when the visitor closes the connection. Needs the `enable_request_signal` flag;
/// without it this never happens, and the gate forgets the request later.
fn left(req: &Request) -> JsFuture {
    let signal = req.inner().signal();
    JsFuture::from(Promise::new(&mut |resolve, _| {
        if signal.aborted() {
            let _ = resolve.call0(&JsValue::NULL);
        }
        let _ = signal.add_event_listener_with_callback("abort", &resolve);
    }))
}

/// The visitor's headers without our cookie, which is none of the origin's business.
fn for_origin(req: &Request) -> Result<Headers> {
    let headers = Headers::new();
    for (name, value) in req.headers().entries() {
        match name.as_str() {
            "host" => {}
            "cookie" => {
                let rest = split_cookies(&value).1;
                if !rest.is_empty() {
                    headers.set("cookie", &rest)?;
                }
            }
            _ => headers.append(&name, &value)?,
        }
    }
    Ok(headers)
}

fn now() -> f64 {
    Date::now().as_millis() as f64
}

fn random(into: &mut [u8]) {
    let bytes = Uint8Array::new_with_length(into.len() as u32);
    let crypto = Reflect::get(&js_sys::global(), &"crypto".into()).unwrap_or_default();
    let fill = Reflect::get(&crypto, &"getRandomValues".into()).unwrap_or_default();
    fill.unchecked_into::<Function>().call1(&crypto, &bytes).expect("Workers have a source of randomness");
    bytes.copy_to(into);
}

fn var(env: &Env, name: &str) -> Option<String> {
    env.var(name).ok().map(|v| v.to_string()).filter(|s| !s.is_empty())
}

fn settings(env: &Env) -> Settings {
    let usual = Limits::default();
    let number = |name: &str, otherwise: f64, least: f64, most: f64| {
        let Some(raw) = var(env, name) else { return otherwise };
        raw.trim().parse().ok().filter(|n| (least..=most).contains(n)).unwrap_or_else(|| {
            console_error!("{name} must be a number from {least} to {most}, not {raw:?}; using {otherwise}");
            otherwise
        })
    };
    Settings {
        limits: Limits {
            capacity: number("CAPACITY", usual.capacity, 0.1, 100_000.0),
            target: number("TARGET", usual.target, 0.05, 1.0),
            strangers: number("STRANGERS", usual.strangers, 0.01, 1.0),
            ..usual
        },
        protect: var(env, "MODE").is_some_and(|m| m.trim().eq_ignore_ascii_case("protect")),
        open: var(env, "OPEN").map(|list| list.split(',').map(|p| p.trim().to_owned()).collect()).unwrap_or_default(),
        forget_ms: Some(FORGET_MS),
        ..Settings::default()
    }
}

fn signer(env: &Env) -> Signer {
    let secret = env.secret("WICKET_SECRET").map(|s| s.to_string()).ok().filter(|s| !s.is_empty()).or_else(|| var(env, "WICKET_SECRET"));
    match secret {
        Some(s) => Signer::from_secret(s.as_bytes()),
        None => {
            console_error!("WICKET_SECRET is not set, so visitors who have waited will have to wait again when the gate restarts");
            let mut key = [0; 32];
            random(&mut key);
            Signer::new(key)
        }
    }
}
