//! The whole gate for hosts that do one thing at a time: a JavaScript runtime, a Durable
//! Object, one Python process. The proxy has the same parts in an arrangement of its own,
//! because it answers on many threads.
//!
//! The door never waits and never looks at a clock. It says who goes, who stands in line and
//! who gets the waiting page. After every call the host asks [`Door::called`] who may go now.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt::Write as _;
use core::net::{IpAddr, Ipv4Addr};

use crate::cost::Shape;
use crate::engine::{Answer, Arrival, Decision, Engine, Who};
use crate::gate::{Lane, Limits, Verdict};
use crate::line::{Line, Soonest, hold_ms};
use crate::open::is_open;
use crate::page;
use crate::pass::{Signer, set_cookie, split_cookies};

#[derive(Clone, Debug, Default)]
pub struct Settings {
    pub limits: Limits,
    /// Make requests wait when the site is busy. Otherwise only count what would have happened.
    pub protect: bool,
    /// Refuse training crawlers instead of giving them a small share.
    pub block_collectors: bool,
    /// Paths that never wait, besides [`crate::open::ALWAYS`]. `*` and `**` work as in the proxy.
    pub open: Vec<String>,
    /// Stop counting a request this many milliseconds after it reached the site, if nothing more
    /// was heard of it. For hosts that can be stopped halfway through a request.
    pub forget_ms: Option<f64>,
}

/// One request at the door.
#[derive(Clone, Copy, Debug)]
pub struct Visit<'a> {
    /// Milliseconds on any steady clock.
    pub now_ms: f64,
    /// Seconds since 1970.
    pub unix_s: u64,
    pub method: &'a str,
    pub path: &'a str,
    pub query: Option<&'a str>,
    pub ip: Option<IpAddr>,
    pub user_agent: &'a str,
    pub accept: Option<&'a str>,
    pub cookie: Option<&'a str>,
    pub https: bool,
    /// Set by a host that knows who this is, for example from a login or a list of its own.
    pub lane: Option<Lane>,
}

/// An answer to send instead of the site's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    /// Send it to the site now. Report back with `answered` and `finish`.
    Go(u32),
    /// Hold it until `called` names it, then send it. If the visitor leaves, `finish` it.
    Line(u32),
    Reply(Reply),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Greeting {
    pub act: Act,
    /// A `Set-Cookie` header to add to the site's answer, if that is an HTML page.
    pub cookie: Option<String>,
    pub lane: Lane,
    pub verdict: Verdict,
    pub why: &'static str,
    pub expected_ms: f64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Count {
    pub admitted: u64,
    pub waited: u64,
    pub refused: u64,
}

/// What the door has seen so far.
#[derive(Clone, Debug)]
pub struct Stats {
    pub protect: bool,
    pub capacity: f64,
    /// Admitted and not finished, those in line included.
    pub in_flight: u32,
    pub in_line: usize,
    pub backlog_s: f64,
    /// How much of the budget is left, 0 to 1, for everybody and for strangers.
    pub origin_level: f64,
    pub stranger_level: f64,
    /// Verdicts for each lane, in the order of [`Lane::ALL`].
    pub lanes: [Count; Lane::ALL.len()],
    /// The kinds of page that used the most time.
    pub shapes: Vec<Shape>,
}

impl Stats {
    /// The same as JSON, which is what the adapters show.
    pub fn json(&self) -> String {
        let mode = if self.protect { "protect" } else { "observe" };
        let mut out = format!(
            r#"{{"mode":"{mode}","capacity":{},"inFlight":{},"inLine":{},"backlogS":{},"budgetLeft":{},"strangersBudgetLeft":{},"lanes":{{"#,
            self.capacity, self.in_flight, self.in_line, self.backlog_s, self.origin_level, self.stranger_level
        );
        for (i, (lane, c)) in Lane::ALL.iter().zip(self.lanes).enumerate() {
            let comma = if i == 0 { "" } else { "," };
            let _ = write!(out, r#"{comma}"{}":{{"admitted":{},"waited":{},"refused":{}}}"#, lane.name(), c.admitted, c.waited, c.refused);
        }
        out.push_str(r#"},"pages":["#);
        for (i, shape) in self.shapes.iter().enumerate() {
            let comma = if i == 0 { "" } else { "," };
            let _ = write!(
                out,
                r#"{comma}{{"label":"{}","costMs":{},"measured":{},"requests":{},"totalMs":{}}}"#,
                Escaped(&shape.label),
                shape.each_ms,
                shape.measured,
                shape.hits,
                shape.total_ms
            );
        }
        out.push_str("]}");
        out
    }
}

/// Text inside a JSON string.
struct Escaped<'a>(&'a str);

impl core::fmt::Display for Escaped<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter) -> core::fmt::Result {
        for c in self.0.chars() {
            match c {
                '"' | '\\' => write!(f, "\\{c}")?,
                c if c.is_control() => write!(f, "\\u{:04x}", c as u32)?,
                c => f.write_char(c)?,
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Place {
    Line,
    /// Holding one of the site's places until then.
    Site(f64),
    /// Gave its place back, because the site answered or took too long.
    Free,
}

struct Job {
    decision: Decision,
    path: String,
    query: Option<String>,
    arrived_ms: f64,
    start_ms: f64,
    /// Requests the site was working on when this one reached it.
    company: u32,
    place: Place,
    answer: Option<Answer>,
}

pub struct Door {
    settings: Settings,
    engine: Engine,
    line: Line<u32>,
    signer: Signer,
    ids: Ids,
    jobs: BTreeMap<u32, Job>,
    next: u32,
    due: Soonest<u32>,
    called: Vec<u32>,
    counts: [Count; Lane::ALL.len()],
}

impl Door {
    /// `seed` is a random number, a new one every time the host starts.
    pub fn new(settings: Settings, signer: Signer, seed: u64, now_ms: f64) -> Self {
        Self {
            engine: Engine::new(settings.limits, settings.block_collectors, now_ms / 1000.0),
            line: Line::new(settings.limits.capacity),
            settings,
            signer,
            ids: Ids(seed),
            jobs: BTreeMap::new(),
            next: 0,
            due: Soonest::new(),
            called: Vec::new(),
            counts: Default::default(),
        }
    }

    /// Decides what happens to a request.
    pub fn arrive(&mut self, v: &Visit) -> Greeting {
        self.tick(v.now_ms);
        let ip = v.ip.unwrap_or(IpAddr::V4(Ipv4Addr::UNSPECIFIED));
        let protect = self.settings.protect;
        let who = if is_open(v.path, &self.settings.open) {
            Who::known(Lane::Open, "always open")
        } else if let Some(lane) = v.lane {
            Who::known(lane, "known to the site")
        } else {
            let token = v.cookie.and_then(|c| split_cookies(c).0).and_then(|c| self.signer.open(c, ip, v.user_agent, v.unix_s));
            token.map_or_else(Who::stranger, |t| Who::holding(t, v.unix_s))
        };
        let wants_page = matches!(v.method, "GET" | "HEAD") && v.accept.is_some_and(|a| a.contains("text/html"));
        let arrival = Arrival { now_s: v.now_ms / 1000.0, unix_s: v.unix_s, path: v.path, query: v.query, wants_page, protect };
        let ids = &mut self.ids;
        let d = self.engine.arrive(&arrival, &who, || ids.next());

        let count = &mut self.counts[d.lane as usize];
        match d.verdict {
            Verdict::Admit => count.admitted += 1,
            Verdict::Wait(_) => count.waited += 1,
            Verdict::Refuse => count.refused += 1,
        }
        let cookie = d.issue.map(|i| set_cookie(&self.signer.seal(i.token, ip, v.user_agent), i.life_s, v.https));
        let (lane, verdict, why, expected_ms) = (d.lane, d.verdict, d.why, d.expected_ms);
        let greet = |act, cookie| Greeting { act, cookie, lane, verdict, why, expected_ms };
        match d.act {
            Verdict::Admit => {}
            Verdict::Wait(s) => return greet(Act::Reply(wait(s, wants_page, cookie)), None),
            Verdict::Refuse => return greet(Act::Reply(reply(403, false, page::refused(why))), None),
        }

        while self.jobs.contains_key(&self.next) {
            self.next = self.next.wrapping_add(1);
        }
        let token = self.next;
        self.next = self.next.wrapping_add(1);
        // While observing, the site is left exactly as it was.
        let company = if protect { self.line.enter(expected_ms) } else { Some(self.line.force()) };
        if company.is_none() {
            self.line.wait(v.now_ms, lane, expected_ms, token);
        }
        self.jobs.insert(
            token,
            Job {
                decision: d,
                path: v.path.to_string(),
                query: v.query.map(ToString::to_string),
                arrived_ms: v.now_ms,
                start_ms: v.now_ms,
                company: 0,
                place: Place::Line,
                answer: None,
            },
        );
        match company {
            Some(company) => {
                self.begin(token, company, v.now_ms);
                greet(Act::Go(token), cookie)
            }
            None => greet(Act::Line(token), cookie),
        }
    }

    /// The site has begun to answer. `work_ms` is how long it took, for hosts that measured it
    /// closer to the site than the door is; otherwise it is the time since the request was let go.
    pub fn answered(&mut self, token: u32, status: u16, work_ms: Option<f64>, now_ms: f64) {
        self.tick(now_ms);
        let Some(job) = self.jobs.get_mut(&token).filter(|j| j.answer.is_none() && j.place != Place::Line) else { return };
        let holding = job.place != Place::Free;
        let company = job.company + self.line.working() + u32::from(!holding);
        job.place = Place::Free;
        job.answer = Some(Answer {
            status,
            work_ms: work_ms.unwrap_or(now_ms - job.start_ms).max(0.0),
            total_ms: (now_ms - job.arrived_ms).max(0.0),
            bytes: 0,
            company: f64::from(company) / 2.0,
        });
        self.engine.answered(&job.decision);
        if holding {
            self.release(now_ms);
        }
    }

    /// The request is over: sent in full, or given up on by the visitor. Call it once for every
    /// request that was let in or stood in line.
    pub fn finish(&mut self, token: u32, bytes: u64, now_ms: f64) {
        if let Some(mut job) = self.jobs.remove(&token) {
            if let Some(a) = &mut job.answer {
                a.bytes = bytes;
            }
            self.engine.finish(&job.decision, &job.path, job.query.as_deref(), job.answer.as_ref());
            if matches!(job.place, Place::Site(_)) {
                self.release(now_ms);
            }
        }
        self.tick(now_ms);
    }

    /// Takes back the places of requests that have held them for too long.
    pub fn tick(&mut self, now_ms: f64) {
        while self.due.next_at().is_some_and(|at| at <= now_ms) {
            let Some(token) = self.due.pop() else { break };
            let Some(job) = self.jobs.get_mut(&token) else { continue };
            match job.place {
                Place::Site(until) if until <= now_ms => {
                    job.place = Place::Free;
                    if let Some(ms) = self.settings.forget_ms {
                        self.due.push(job.start_ms + ms, token);
                    }
                    self.release(now_ms);
                }
                Place::Free if job.answer.is_none() && self.settings.forget_ms.is_some_and(|ms| job.start_ms + ms <= now_ms) => {
                    if let Some(job) = self.jobs.remove(&token) {
                        self.engine.finish(&job.decision, &job.path, job.query.as_deref(), None);
                    }
                }
                _ => {}
            }
        }
    }

    /// When to call `tick` even if nothing else happens. `None` while nobody stands in line.
    pub fn next_tick(&self) -> Option<f64> {
        if self.line.waiting() == 0 { None } else { self.due.next_at() }
    }

    /// Those in line whose turn has come since the last time this was asked, in order.
    pub fn called(&mut self) -> Vec<u32> {
        core::mem::take(&mut self.called)
    }

    pub fn set_protect(&mut self, protect: bool) {
        self.settings.protect = protect;
    }

    pub fn stats(&mut self, now_ms: f64) -> Stats {
        let (origin_level, stranger_level) = self.engine.gate.levels(now_ms / 1000.0);
        Stats {
            protect: self.settings.protect,
            capacity: self.settings.limits.capacity,
            in_flight: self.engine.in_flight(),
            in_line: self.jobs.values().filter(|j| j.place == Place::Line).count(),
            backlog_s: self.engine.backlog_s(),
            origin_level,
            stranger_level,
            lanes: self.counts,
            shapes: self.engine.costs.top(8),
        }
    }

    fn begin(&mut self, token: u32, company: u32, now_ms: f64) {
        if let Some(job) = self.jobs.get_mut(&token) {
            let until = now_ms + hold_ms(job.decision.expected_ms);
            (job.start_ms, job.company, job.place) = (now_ms, company, Place::Site(until));
            self.due.push(until, token);
        }
    }

    /// Gives one place back and calls whoever is next.
    fn release(&mut self, now_ms: f64) {
        self.line.leave();
        while let Some(token) = self.line.call() {
            if self.jobs.get(&token).is_some_and(|j| j.place == Place::Line) {
                self.begin(token, self.line.working(), now_ms);
                self.called.push(token);
            } else {
                // They left in the meantime.
                self.line.leave();
            }
        }
    }
}

fn wait(seconds: u32, wants_page: bool, cookie: Option<String>) -> Reply {
    let mut r = if wants_page { reply(503, true, page::waiting(seconds, None)) } else { reply(429, false, page::BUSY.into()) };
    r.headers.push(("retry-after", seconds.to_string()));
    r.headers.extend(cookie.map(|c| ("set-cookie", c)));
    r
}

fn reply(status: u16, html: bool, body: String) -> Reply {
    let kind = if html { "text/html; charset=utf-8" } else { "text/plain; charset=utf-8" };
    let headers = [("content-type", kind), ("cache-control", "no-store"), ("x-content-type-options", "nosniff")];
    Reply { status, headers: headers.map(|(k, v)| (k, v.to_string())).into(), body }
}

/// Numbers for new visitors. They only have to differ: a pass is worth something because it is
/// signed, not because its number is a secret.
struct Ids(u64);

impl Ids {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn door(protect: bool) -> Door {
        Door::new(Settings { protect, ..Settings::default() }, Signer::new([1; 32]), 7, 0.0)
    }

    fn visit(now_ms: f64, path: &str) -> Visit<'_> {
        Visit {
            now_ms,
            unix_s: 1_800_000_000 + (now_ms / 1000.0) as u64,
            method: "GET",
            path,
            query: None,
            ip: "203.0.113.7".parse().ok(),
            user_agent: "Firefox",
            accept: Some("text/html"),
            cookie: None,
            https: true,
            lane: None,
        }
    }

    /// Teaches the door that pages under `/slow` take a second and a half.
    fn learned(protect: bool) -> Door {
        let mut d = door(protect);
        let Act::Go(t) = d.arrive(&visit(0.0, "/slow/1")).act else { panic!() };
        d.answered(t, 200, Some(1500.0), 1500.0);
        d.finish(t, 0, 1500.0);
        d
    }

    #[test]
    fn a_crowd_gets_the_waiting_page_and_a_ticket_that_works() {
        let mut d = learned(true);
        let replies: Vec<Reply> = (0..20)
            .filter_map(|_| match d.arrive(&visit(1600.0, "/slow/2")).act {
                Act::Reply(r) => Some(r),
                _ => None,
            })
            .collect();
        assert!(replies.len() > 15, "{}", replies.len());
        let r = &replies[0];
        assert_eq!(r.status, 503);
        let header = |name| r.headers.iter().find(|h| h.0 == name).map(|h| h.1.as_str());
        assert_eq!(header("retry-after"), Some("4"));
        let ticket = header("set-cookie").unwrap().split(';').next().unwrap();
        // It counts once the four seconds are over.
        let back = Visit { cookie: Some(ticket), ..visit(6000.0, "/") };
        let g = d.arrive(&back);
        assert_eq!((g.lane, g.why), (Lane::Newcomer, "waited their turn"));
        assert!(g.cookie.unwrap().contains("Max-Age=604800"), "a pass for the next time");
    }

    #[test]
    fn programs_get_a_short_text_and_no_cookie() {
        let mut d = learned(true);
        let last = (0..20).map(|_| d.arrive(&Visit { accept: None, ..visit(1600.0, "/slow/2") }).act).last();
        let Some(Act::Reply(r)) = last else { panic!() };
        assert_eq!((r.status, r.body.as_str()), (429, page::BUSY));
        assert!(!r.headers.iter().any(|h| h.0 == "set-cookie"));
    }

    #[test]
    fn observing_holds_nobody_back_and_still_counts() {
        let mut d = learned(false);
        for _ in 0..20 {
            assert!(matches!(d.arrive(&visit(1600.0, "/slow/2")).act, Act::Go(_)));
        }
        let s = d.stats(1600.0);
        assert_eq!((s.in_flight, s.in_line), (20, 0));
        assert!(s.lanes[Lane::Stranger as usize].waited > 15);
    }

    #[test]
    fn the_line_moves_on_when_somebody_is_done_and_when_nobody_ever_is() {
        let mut d = learned(true);
        let ask = |d: &mut Door| d.arrive(&Visit { lane: Some(Lane::Regular), ..visit(10_000.0, "/slow/2") }).act;
        let (Act::Go(a), Act::Go(b)) = (ask(&mut d), ask(&mut d)) else { panic!() };
        let Act::Line(c) = ask(&mut d) else { panic!() };
        assert_eq!((d.called(), d.next_tick()), (Vec::new(), Some(14_500.0)));
        d.answered(a, 200, None, 10_900.0);
        assert_eq!((d.called(), d.next_tick()), ([c].into(), None));
        // `b` and `c` never answer. After three times the expected cost they have to make room.
        let Act::Line(e) = d.arrive(&Visit { lane: Some(Lane::Open), ..visit(11_000.0, "/slow/3") }).act else { panic!() };
        d.tick(14_499.0);
        assert!(d.called().is_empty());
        d.tick(14_500.0);
        assert_eq!(d.called(), [e]);
        for t in [a, b, c, e] {
            d.finish(t, 0, 15_000.0);
        }
        assert_eq!(d.stats(15_000.0).in_flight, 0);
    }

    #[test]
    fn requests_nobody_hears_of_again_are_forgotten_if_the_host_asks_for_it() {
        for (forget_ms, left) in [(None, 1), (Some(60_000.0), 0)] {
            let mut d = Door::new(Settings { protect: true, forget_ms, ..Settings::default() }, Signer::new([1; 32]), 7, 0.0);
            d.arrive(&visit(0.0, "/"));
            d.tick(30_000.0);
            assert_eq!(d.stats(30_000.0).in_flight, 1);
            d.tick(60_000.0);
            assert_eq!(d.stats(60_000.0).in_flight, left);
        }
    }

    #[test]
    fn the_numbers_are_valid_json() {
        let mut d = door(true);
        let Act::Go(t) = d.arrive(&visit(0.0, "/say-\"hi\"\\")).act else { panic!() };
        d.answered(t, 200, None, 80.0);
        d.finish(t, 0, 80.0);
        let v: serde_json::Value = serde_json::from_str(&d.stats(80.0).json()).unwrap();
        assert_eq!((&v["mode"], &v["lanes"]["stranger"]["admitted"]), (&"protect".into(), &1.into()));
        assert_eq!((v["pages"][0]["label"].as_str(), v["pages"][0]["costMs"].as_f64()), (Some("/say-\"hi\"\\"), Some(80.0)));
    }
}
