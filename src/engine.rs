//! Ties the parts together: who is asking, what it costs, and what to do about it.

use std::collections::{HashSet, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::net::IpAddr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use hyper::HeaderMap;
use hyper::header::{ACCEPT, AUTHORIZATION, COOKIE, USER_AGENT};

use crate::bots::{self, Directory, Proof};
use crate::cache::Cache;
use crate::config::{Collectors, Config, Mode};
use crate::cost::{CostModel, service_time};
use crate::decoy::{self, Baiter, Checker, Decoys};
use crate::gate::{Gate, Lane, Request, Verdict};
use crate::pass::{Kind, PASS_DAYS, Signer, Token, set_cookie, split_cookies};
use crate::signature::{Keys, Outcome, Signed, origin_of};
use crate::stats::{Event, Stats, shorten};
use crate::waf;

/// A ticket is ripe after this long.
const RIPE_S: u64 = 4;
/// Someone still here after this long is a regular.
const SETTLED_S: u64 = 60;
const MAX_CREDENTIALS: usize = 10_000;

pub struct Visit<'a> {
    pub ip: IpAddr,
    pub method: &'a str,
    pub host: &'a str,
    pub path: &'a str,
    pub query: Option<&'a str>,
    pub headers: &'a HeaderMap,
    pub https: bool,
}

#[derive(Debug)]
pub struct Decision {
    pub lane: Lane,
    pub verdict: Verdict,
    /// What to do: the verdict, or `Admit` while observing.
    pub act: Verdict,
    pub expected_ms: f64,
    pub cookie: Option<String>,
    pub why: &'static str,
    /// A person is looking at this, so a page beats a status code.
    pub wants_page: bool,
    credential: Option<u64>,
    /// Still counted as work the site has ahead of it.
    queued: std::cell::Cell<bool>,
    /// Set once the real site has confirmed this path is safe to answer for with bait.
    pub decoy: Option<decoy::Kind>,
}

struct Identity {
    lane: Lane,
    visitor: Option<u64>,
    waited_s: f64,
    token: Option<Token>,
    bot: Option<(String, &'static str)>,
    why: &'static str,
    credential: Option<u64>,
}

struct Inner {
    gate: Gate,
    costs: CostModel,
    stats: Stats,
    directory: Directory,
    keys: Keys,
    credentials: HashSet<u64>,
    credential_order: VecDeque<u64>,
    in_flight: u32,
    /// Expected work of the requests the site has not answered yet.
    backlog_ms: f64,
    warning: Option<String>,
    decoys: Decoys,
}

pub struct Engine {
    pub config: Config,
    signer: Signer,
    baiter: Baiter,
    checker: Checker,
    /// `None` when `cache_mb` is 0: caching is off, not just empty.
    cache: Option<Cache>,
    hasher: RandomState,
    protect: AtomicBool,
    started: Instant,
    inner: Mutex<Inner>,
}

pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn random_id() -> u64 {
    let mut b = [0; 8];
    getrandom::fill(&mut b).expect("the system provides randomness");
    u64::from_le_bytes(b)
}

impl Engine {
    pub fn new(config: Config, key: [u8; 32]) -> Self {
        let inner = Inner {
            gate: Gate::new(config.limits(), 0.0),
            costs: CostModel::default(),
            stats: Stats::default(),
            directory: Directory::default(),
            keys: Keys::default(),
            credentials: HashSet::new(),
            credential_order: VecDeque::new(),
            in_flight: 0,
            backlog_ms: 0.0,
            warning: None,
            decoys: Decoys::default(),
        };
        let protect = AtomicBool::new(config.mode == Mode::Protect);
        let cache = (config.cache_mb > 0.0).then(|| Cache::new((config.cache_mb * 1_048_576.0) as u64));
        Self {
            config,
            protect,
            signer: Signer::new(key),
            baiter: Baiter::new(key),
            checker: Checker::default(),
            cache,
            hasher: RandomState::new(),
            started: Instant::now(),
            inner: Mutex::new(inner),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn mode(&self) -> Mode {
        if self.protect.load(Ordering::Relaxed) { Mode::Protect } else { Mode::Observe }
    }

    pub fn set_mode(&self, mode: Mode) {
        self.protect.store(mode == Mode::Protect, Ordering::Relaxed);
    }

    fn clock(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    fn identify(&self, inner: &Inner, v: &Visit, user_agent: &str, unix: u64) -> Identity {
        let mut id = Identity { lane: Lane::Stranger, visitor: None, waited_s: 0.0, token: None, bot: None, why: "first visit", credential: None };
        if self.config.is_open(v.path) {
            return Identity { lane: Lane::Open, why: "always open", ..id };
        }
        match inner.keys.check(&Signed { authority: v.host, method: v.method, path: v.path, query: v.query, headers: v.headers }) {
            Outcome::Proven(origin) => {
                let name = origin.trim_start_matches("https://").to_owned();
                return Identity { lane: Lane::Assistant, bot: Some((name, "signed")), why: "valid signature", ..id };
            }
            Outcome::Forged => {
                return Identity { lane: Lane::Impostor, bot: Some(("Forged signature".into(), "false")), why: "forged signature", ..id };
            }
            Outcome::Unknown => {}
        }
        if let Some(bot) = bots::claimed(user_agent) {
            let (proof, why) = match inner.directory.check(bot, v.ip) {
                Proof::Proven => ("proven", "address belongs to this bot"),
                Proof::Unproven => ("unproven", "says it is a bot, cannot be checked"),
                Proof::Impostor => ("false", "not this bot's address"),
            };
            return Identity { lane: inner.directory.lane(bot, v.ip), bot: Some((bot.name.into(), proof)), why, ..id };
        }
        if let Some(a) = v.headers.get(AUTHORIZATION) {
            let h = self.hasher.hash_one(a.as_bytes());
            if inner.credentials.contains(&h) {
                return Identity { lane: Lane::Regular, visitor: Some(h), why: "signed in", ..id };
            }
            id.credential = Some(h);
        }
        for header in v.headers.get_all(COOKIE).iter().filter_map(|h| h.to_str().ok()) {
            let Some(t) = split_cookies(header).0.and_then(|c| self.signer.open(c, v.ip, user_agent, unix)) else { continue };
            let age = unix.saturating_sub(t.issued);
            let (lane, why) = match t.kind {
                Kind::Pass if age >= SETTLED_S => (Lane::Regular, "has been here a while"),
                Kind::Pass => (Lane::Newcomer, "arrived a moment ago"),
                Kind::Ticket if age >= RIPE_S => (Lane::Newcomer, "waited their turn"),
                Kind::Ticket => (Lane::Stranger, "came back too soon"),
            };
            let waited_s = if t.kind == Kind::Ticket { age as f64 } else { 0.0 };
            return Identity { lane, visitor: Some(t.id), waited_s, token: Some(t), why, ..id };
        }
        id
    }

    /// Decides what happens to a request. Calls to this and `finish` must come in pairs
    /// when the request is sent on.
    pub fn arrive(&self, v: &Visit) -> Decision {
        let (now, unix, mode) = (self.clock(), unix_now(), self.mode());
        let user_agent = v.headers.get(USER_AGENT).and_then(|h| h.to_str().ok()).unwrap_or_default();
        let reads = matches!(v.method, "GET" | "HEAD");
        let wants_page = reads && v.headers.get(ACCEPT).and_then(|h| h.to_str().ok()).is_some_and(|a| a.contains("text/html"));

        let mut inner = self.lock();
        let inner = &mut *inner;
        // Whoever is asking has, somewhere, found and tried a secret that was never real.
        // Nothing else needs to be checked, not even whether this path is itself a decoy.
        let caught = self.config.decoys && self.baiter.reused_in(v.headers);
        // A request shaped like an attack is refused before anything else looks at it,
        // including whether the path it happens to be aimed at is a decoy.
        let waf_hit = (!caught && self.config.waf).then(|| waf::check(v.path, v.query, v.headers)).flatten();
        let serve_decoy = if caught || waf_hit.is_some() || !self.config.decoys {
            None
        } else if v.path == self.baiter.trap_path() {
            Some(decoy::Kind::RobotsTrap)
        } else {
            decoy::lookup(v.path, &self.checker)
        };
        if let Some(kind) = serve_decoy {
            inner.decoys.serve(unix, kind, v.path);
            return Decision {
                lane: Lane::Stranger,
                verdict: Verdict::Admit,
                act: Verdict::Admit,
                expected_ms: 0.0,
                cookie: None,
                why: "decoy",
                wants_page,
                credential: None,
                queued: false.into(),
                decoy: Some(kind),
            };
        }
        let id = if caught {
            inner.decoys.catch();
            Identity {
                lane: Lane::Impostor,
                visitor: None,
                waited_s: 0.0,
                token: None,
                bot: Some(("Stolen bait".into(), "false")),
                why: "used a planted secret",
                credential: None,
            }
        } else if let Some(rule) = waf_hit {
            Identity {
                lane: Lane::Impostor,
                visitor: None,
                waited_s: 0.0,
                token: None,
                bot: Some(("Blocked request".into(), "false")),
                why: rule.name(),
                credential: None,
            }
        } else {
            self.identify(inner, v, user_agent, unix)
        };
        let expected_ms = inner.costs.estimate(v.path, v.query);
        let verdict = if id.lane == Lane::Collector && self.config.collectors == Collectors::Block {
            Verdict::Refuse
        } else {
            inner.gate.decide(&Request {
                now,
                lane: id.lane,
                cost_ms: expected_ms,
                visitor: id.visitor,
                waited_s: id.waited_s,
                backlog_ms: inner.backlog_ms,
            })
        };
        let act = if mode == Mode::Observe { Verdict::Admit } else { verdict };

        // No cookie is set on a quiet site: it has no reason to tell visitors apart.
        let mut cookie = None;
        if wants_page && matches!(id.lane, Lane::Stranger | Lane::Newcomer) && mode == Mode::Protect {
            let has = id.token.map(|t| t.kind);
            let issue = match act {
                Verdict::Admit if has == Some(Kind::Pass) => None,
                Verdict::Admit if has.is_some() || inner.gate.under_pressure(now) => Some((Kind::Pass, PASS_DAYS * 86_400)),
                Verdict::Wait(_) if has.is_none() => Some((Kind::Ticket, 900)),
                _ => None,
            };
            cookie = issue.map(|(kind, life)| {
                let t = Token { kind, id: id.visitor.unwrap_or_else(random_id), issued: unix };
                set_cookie(&self.signer.seal(t, v.ip, user_agent), life, v.https)
            });
        }
        // A ticket that is not ripe yet only needs the time that is left.
        let act = match (act, id.token) {
            (Verdict::Wait(_), Some(t)) if t.kind == Kind::Ticket && id.lane == Lane::Stranger => {
                Verdict::Wait((RIPE_S.saturating_sub(unix.saturating_sub(t.issued)) as u32).max(1))
            }
            (a, _) => a,
        };

        let who = id.bot.as_ref().map_or_else(|| shorten(v.ip), |b| b.0.clone());
        let event = Event {
            at: unix,
            lane: id.lane,
            verdict: match verdict {
                Verdict::Admit => "admit",
                Verdict::Wait(_) => "wait",
                Verdict::Refuse => "refuse",
            },
            path: v.path.chars().take(80).collect(),
            cost_ms: expected_ms,
            who,
            why: id.why,
        };
        inner.stats.arrived(event, verdict, v.ip, id.bot.as_ref().map(|b| (b.0.as_str(), b.1)));
        if act == Verdict::Admit {
            inner.in_flight += 1;
            // While observing, requests that would have waited are not part of the preview's queue.
            if verdict == Verdict::Admit {
                inner.backlog_ms += expected_ms;
            }
        }
        Decision {
            lane: id.lane,
            verdict,
            act,
            expected_ms,
            cookie,
            why: id.why,
            wants_page,
            credential: id.credential,
            queued: (verdict == Verdict::Admit).into(),
            decoy: None,
        }
    }

    /// The site has begun to answer, so its work on this request is done.
    pub fn answered(&self, d: &Decision) {
        let mut inner = self.lock();
        if d.queued.replace(false) {
            inner.backlog_ms = (inner.backlog_ms - d.expected_ms).max(0.0);
        }
    }

    /// Called once for every admitted request. `answered` is `None` if it never got an answer.
    pub fn finish(&self, d: &Decision, path: &str, query: Option<&str>, answered: Option<Answer>) {
        self.answered(d);
        let mut inner = self.lock();
        let inner = &mut *inner;
        inner.in_flight = inner.in_flight.saturating_sub(1);
        let Some(a) = answered else { return };
        let used = service_time(a.work_ms, a.bytes, a.company, self.config.capacity);
        // Error pages and redirects say nothing about what the real page costs.
        if a.status < 300 {
            inner.costs.learn(path, query, used, matches!(d.lane, Lane::Stranger | Lane::Collector));
        }
        if d.verdict == Verdict::Admit {
            inner.gate.settle(d.lane, d.expected_ms, used.ms);
        }
        inner.stats.finished(unix_now(), d.lane, used.ms, a.total_ms);
        if let Some(h) = d.credential.filter(|_| a.status < 300)
            && inner.credentials.insert(h)
        {
            inner.credential_order.push_back(h);
            if inner.credential_order.len() > MAX_CREDENTIALS
                && let Some(old) = inner.credential_order.pop_front()
            {
                inner.credentials.remove(&old);
            }
        }
    }

    pub fn baiter(&self) -> &Baiter {
        &self.baiter
    }

    pub fn decoy_checker(&self) -> &Checker {
        &self.checker
    }

    pub fn cache(&self) -> Option<&Cache> {
        self.cache.as_ref()
    }

    /// The real site answered where a decoy was expected to be safe: not something to decoy,
    /// and worth telling the owner about.
    pub fn note_leak(&self, path: &str, status: u16) {
        self.lock().decoys.leak(path, status);
    }

    pub fn load_ranges(&self, feed: &str, json: &[u8]) -> Result<usize, String> {
        self.lock().directory.load(feed, json)
    }

    pub fn load_keys(&self, origin: &str, json: &[u8]) -> Result<usize, String> {
        let origin = origin_of(origin).ok_or("not https")?;
        self.lock().keys.load(&origin, json)
    }

    pub fn warn(&self, text: String) {
        let mut inner = self.lock();
        if inner.warning.is_none() {
            eprintln!("warning: {text}");
            inner.warning = Some(text);
        }
    }

    /// Everything the dashboard shows.
    pub fn snapshot(&self) -> serde_json::Value {
        let unix = unix_now();
        let now = self.clock();
        let mut inner = self.lock();
        let inner = &mut *inner;
        let (origin, strangers) = inner.gate.levels(now);
        let (addresses, brief) = inner.stats.addresses();
        let mut bots: Vec<_> = inner.stats.bots.iter().collect();
        bots.sort_by_key(|(_, b)| std::cmp::Reverse(b.count.admitted + b.count.waited + b.count.refused));
        serde_json::json!({
            "now": unix,
            "uptime_s": now as u64,
            "mode": self.mode(),
            "upstream": self.config.upstream,
            "capacity": self.config.capacity,
            "target": self.config.target,
            "in_flight": inner.in_flight,
            "backlog_s": inner.backlog_ms / 1000.0 / self.config.capacity,
            "origin_level": origin,
            "stranger_level": strangers,
            "warning": inner.warning,
            "lanes": Lane::ALL.map(Lane::name),
            "totals": inner.stats.total,
            "history": inner.stats.history(unix, 90),
            "shapes": inner.costs.top(8).iter().map(|s| serde_json::json!({
                "label": s.label, "hits": s.hits, "each_ms": s.each_ms, "measured": s.measured, "total_ms": s.total_ms, "anonymous_ms": s.anonymous_ms,
            })).collect::<Vec<_>>(),
            "bots": bots.into_iter().take(12).map(|((n, _), b)| serde_json::json!({ "name": n, "bot": b })).collect::<Vec<_>>(),
            "recent": inner.stats.recent().take(14).collect::<Vec<_>>(),
            "addresses": addresses,
            "addresses_brief": brief,
            "decoys": inner.decoys.snapshot(),
            "cache": self.cache.as_ref().map(Cache::snapshot),
        })
    }

    pub fn metrics(&self) -> String {
        use std::fmt::Write;
        let now = self.clock();
        let mut inner = self.lock();
        let inner = &mut *inner;
        let (origin, strangers) = inner.gate.levels(now);
        let mut out = String::from("# TYPE wicketgate_requests_total counter\n");
        for lane in Lane::ALL {
            let c = inner.stats.total[lane as usize];
            for (verdict, n) in [("admit", c.admitted), ("wait", c.waited), ("refuse", c.refused)] {
                let _ = writeln!(out, "wicketgate_requests_total{{lane=\"{}\",verdict=\"{verdict}\"}} {n}", lane.name());
            }
        }
        out.push_str("# TYPE wicketgate_origin_seconds_total counter\n");
        for lane in Lane::ALL {
            let _ =
                writeln!(out, "wicketgate_origin_seconds_total{{lane=\"{}\"}} {:.3}", lane.name(), inner.stats.total[lane as usize].used_ms / 1000.0);
        }
        let _ = writeln!(out, "# TYPE wicketgate_budget_level gauge\nwicketgate_budget_level{{bucket=\"origin\"}} {origin:.4}");
        let _ = writeln!(out, "wicketgate_budget_level{{bucket=\"strangers\"}} {strangers:.4}");
        let _ = writeln!(out, "# TYPE wicketgate_in_flight gauge\nwicketgate_in_flight {}", inner.in_flight);
        out.push_str("# TYPE wicketgate_decoy_served_total counter\n");
        for (kind, n) in inner.decoys.served() {
            let _ = writeln!(out, "wicketgate_decoy_served_total{{kind=\"{kind}\"}} {n}");
        }
        let _ = writeln!(out, "# TYPE wicketgate_decoy_caught_total counter\nwicketgate_decoy_caught_total {}", inner.decoys.caught);
        // A real leak is rare and worth an alert, so it is a gauge naming the path, not just a count.
        let _ = writeln!(out, "# TYPE wicketgate_decoy_leak gauge");
        for (path, status) in inner.decoys.leaks() {
            let _ = writeln!(out, "wicketgate_decoy_leak{{path=\"{path}\",status=\"{status}\"}} 1");
        }
        if let Some(cache) = &self.cache {
            out.push_str("# TYPE wicketgate_cache_total counter\n");
            for (outcome, n) in [
                ("hit", cache.stats.hits.load(Ordering::Relaxed)),
                ("stale_hit", cache.stats.stale_hits.load(Ordering::Relaxed)),
                ("miss", cache.stats.misses.load(Ordering::Relaxed)),
            ] {
                let _ = writeln!(out, "wicketgate_cache_total{{outcome=\"{outcome}\"}} {n}");
            }
        }
        out
    }
}

pub struct Answer {
    pub status: u16,
    /// From reaching the site to the start of its answer.
    pub work_ms: f64,
    /// The same, with the time spent in line here.
    pub total_ms: f64,
    pub bytes: u64,
    /// Average number of requests the site was working on.
    pub company: f64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::header::HeaderValue;

    const CHROME: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";

    fn engine(mode: Mode) -> Engine {
        Engine::new(Config { mode, ..Config::default() }, [1; 32])
    }

    fn headers(cookie: Option<&str>, ua: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(USER_AGENT, HeaderValue::from_str(ua).unwrap());
        h.insert(ACCEPT, HeaderValue::from_static("text/html,*/*;q=0.8"));
        if let Some(c) = cookie {
            h.insert(COOKIE, HeaderValue::from_str(c.split(';').next().unwrap()).unwrap());
        }
        h
    }

    fn visit(e: &Engine, ip: &str, path: &str, h: &HeaderMap) -> Decision {
        e.arrive(&Visit { ip: ip.parse().unwrap(), method: "GET", host: "site.example", path, query: None, headers: h, https: true })
    }

    fn storm(e: &Engine) {
        let h = headers(None, CHROME);
        for i in 0..400u32 {
            let d = visit(e, &format!("198.{}.{}.7", i / 200, i % 200), "/a/b/commit/deadbeef1", &h);
            if d.act == Verdict::Admit {
                e.finish(&d, "/a/b/commit/deadbeef1", None, Some(Answer { status: 200, work_ms: 500.0, total_ms: 500.0, bytes: 0, company: 1.0 }));
            }
        }
    }

    #[test]
    fn a_quiet_site_sets_no_cookie() {
        let e = engine(Mode::Protect);
        let d = visit(&e, "192.0.2.1", "/", &headers(None, CHROME));
        assert_eq!(d.act, Verdict::Admit);
        assert_eq!(d.cookie, None);
    }

    #[test]
    fn a_person_in_a_storm_waits_once_and_then_browses() {
        let e = engine(Mode::Protect);
        storm(&e);
        let first = visit(&e, "192.0.2.1", "/a/b/commit/cafebabe1", &headers(None, CHROME));
        assert!(matches!(first.act, Verdict::Wait(_)), "{first:?}");
        let ticket = first.cookie.expect("a ticket");
        // Coming back at once does not help.
        let early = visit(&e, "192.0.2.1", "/a/b/commit/cafebabe1", &headers(Some(&ticket), CHROME));
        assert!(matches!(early.act, Verdict::Wait(1..=4)), "{early:?}");
        assert_eq!(early.cookie, None, "the first ticket keeps its place");
        // A ripe ticket, as if sealed five seconds ago.
        let old = Token { kind: Kind::Ticket, id: 9, issued: unix_now() - 5 };
        let ripe = format!("wicket={}", e.signer.seal(old, "192.0.2.1".parse().unwrap(), CHROME));
        let back = visit(&e, "192.0.2.1", "/a/b/commit/cafebabe1", &headers(Some(&ripe), CHROME));
        assert_eq!((back.act, back.lane), (Verdict::Admit, Lane::Newcomer));
        let pass = back.cookie.expect("a pass");
        let next = visit(&e, "192.0.2.1", "/a/b/commit/cafebabe2", &headers(Some(&pass), CHROME));
        assert_eq!((next.act, next.lane, next.cookie), (Verdict::Admit, Lane::Newcomer, None));
        // The same ticket is worth nothing to the next address in the swarm.
        assert_eq!(visit(&e, "203.0.113.4", "/a/b/commit/cafebabe1", &headers(Some(&ripe), CHROME)).lane, Lane::Stranger);
    }

    #[test]
    fn observing_changes_nothing_but_counts_everything() {
        let e = engine(Mode::Observe);
        storm(&e);
        let d = visit(&e, "192.0.2.1", "/a/b/commit/cafebabe1", &headers(None, CHROME));
        assert_eq!(d.act, Verdict::Admit);
        assert_eq!(d.cookie, None);
        assert!(matches!(d.verdict, Verdict::Wait(_)));
        assert!(e.lock().stats.total[Lane::Stranger as usize].waited > 100);
    }

    #[test]
    fn bots_are_sorted_by_proof() {
        let e = engine(Mode::Protect);
        let google = headers(None, "Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)");
        assert_eq!(visit(&e, "66.249.64.5", "/x", &google).lane, Lane::Collector, "no lists yet");
        for f in Directory::feeds() {
            e.load_ranges(f, br#"{"prefixes":[{"ipv4Prefix":"66.249.64.0/27"}]}"#).unwrap();
        }
        assert_eq!(visit(&e, "66.249.64.5", "/x", &google).lane, Lane::Search);
        assert_eq!(visit(&e, "203.0.113.5", "/x", &google).act, Verdict::Refuse);
        assert_eq!(visit(&e, "203.0.113.5", "/robots.txt", &google).act, Verdict::Admit);
        let blocking = Engine::new(Config { mode: Mode::Protect, collectors: Collectors::Block, ..Config::default() }, [1; 32]);
        let meta = headers(None, "meta-externalagent/1.1");
        assert_eq!(visit(&blocking, "203.0.113.5", "/x", &meta).act, Verdict::Refuse);
    }

    #[test]
    fn a_login_that_worked_is_remembered_and_one_that_failed_is_not() {
        let e = engine(Mode::Protect);
        for (token, status, lane) in [("good", 200, Lane::Regular), ("bad", 401, Lane::Stranger)] {
            let mut h = headers(None, "curl/8.17.0");
            h.insert(AUTHORIZATION, HeaderValue::from_str(token).unwrap());
            let d = visit(&e, "192.0.2.9", "/api/x", &h);
            assert_eq!(d.lane, Lane::Stranger);
            e.finish(&d, "/api/x", None, Some(Answer { status, work_ms: 5.0, total_ms: 5.0, bytes: 0, company: 1.0 }));
            assert_eq!(visit(&e, "192.0.2.9", "/api/x", &h).lane, lane, "{token}");
        }
    }

    #[test]
    fn signed_bots_are_recognised_and_forgeries_refused() {
        use crate::signature::testkit::{JWKS, sign};
        let e = engine(Mode::Protect);
        e.load_keys("https://chatgpt.com", JWKS.as_bytes()).unwrap();
        let ok = sign("site.example", "https://chatgpt.com", 60);
        assert_eq!(visit(&e, "192.0.2.1", "/x", &ok).lane, Lane::Assistant);
        let stolen = sign("elsewhere.example", "https://chatgpt.com", 60);
        assert_eq!(visit(&e, "192.0.2.1", "/x", &stolen).act, Verdict::Refuse);
    }
}
