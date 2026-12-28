//! Puts the engine of `wicketgate_core` to work for the proxy: finds out who is asking, asks it
//! what to do, and keeps the statistics. Decoys, the attack patterns and the bot lists live
//! only here.

use std::collections::{HashSet, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::net::IpAddr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use hyper::HeaderMap;
use hyper::header::{ACCEPT, AUTHORIZATION, COOKIE, USER_AGENT};
pub use wicketgate_core::engine::Answer;
use wicketgate_core::engine::{Arrival, Decision as Verdicts, Engine as Core, Who};

use crate::bots::{self, Directory, Proof};
use crate::cache::Cache;
use crate::config::{Collectors, Config, Mode};
use crate::decoy::{self, Baiter, Checker, Decoys};
use crate::gate::{Lane, Verdict};
use crate::pass::{Signer, set_cookie, split_cookies};
use crate::signature::{Keys, Outcome, Signed, origin_of};
use crate::stats::{Event, Stats, shorten};
use crate::waf;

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

/// What the core decided, and what only the proxy knows about the request.
#[derive(Debug)]
pub struct Decision {
    core: Verdicts,
    pub cookie: Option<String>,
    credential: Option<u64>,
    /// Set once the real site has confirmed this path is safe to answer for with bait.
    pub decoy: Option<decoy::Kind>,
}

impl std::ops::Deref for Decision {
    type Target = Verdicts;

    fn deref(&self) -> &Verdicts {
        &self.core
    }
}

struct Identity {
    who: Who,
    bot: Option<(String, &'static str)>,
    credential: Option<u64>,
}

impl Identity {
    fn bot(lane: Lane, name: impl Into<String>, proof: &'static str, why: &'static str) -> Self {
        Self { who: Who::known(lane, why), bot: Some((name.into(), proof)), credential: None }
    }
}

impl From<Who> for Identity {
    fn from(who: Who) -> Self {
        Self { who, bot: None, credential: None }
    }
}

struct Inner {
    core: Core,
    stats: Stats,
    directory: Directory,
    keys: Keys,
    credentials: HashSet<u64>,
    credential_order: VecDeque<u64>,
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
            core: Core::new(config.limits(), config.collectors == Collectors::Block, 0.0),
            stats: Stats::default(),
            directory: Directory::default(),
            keys: Keys::default(),
            credentials: HashSet::new(),
            credential_order: VecDeque::new(),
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
        if self.config.is_open(v.path) {
            return Who::known(Lane::Open, "always open").into();
        }
        match inner.keys.check(&Signed { authority: v.host, method: v.method, path: v.path, query: v.query, headers: v.headers }) {
            Outcome::Proven(origin) => {
                return Identity::bot(Lane::Assistant, origin.trim_start_matches("https://"), "signed", "valid signature");
            }
            Outcome::Forged => return Identity::bot(Lane::Impostor, "Forged signature", "false", "forged signature"),
            Outcome::Unknown => {}
        }
        if let Some(bot) = bots::claimed(user_agent) {
            let (proof, why) = match inner.directory.check(bot, v.ip) {
                Proof::Proven => ("proven", "address belongs to this bot"),
                Proof::Unproven => ("unproven", "says it is a bot, cannot be checked"),
                Proof::Impostor => ("false", "not this bot's address"),
            };
            return Identity::bot(inner.directory.lane(bot, v.ip), bot.name, proof, why);
        }
        let mut credential = None;
        if let Some(a) = v.headers.get(AUTHORIZATION) {
            let h = self.hasher.hash_one(a.as_bytes());
            if inner.credentials.contains(&h) {
                return Who { visitor: Some(h), ..Who::known(Lane::Regular, "signed in") }.into();
            }
            credential = Some(h);
        }
        let cookies = v.headers.get_all(COOKIE).iter().filter_map(|h| h.to_str().ok());
        let token = cookies.filter_map(|h| split_cookies(h).0.and_then(|c| self.signer.open(c, v.ip, user_agent, unix))).next();
        Identity { who: token.map_or_else(Who::stranger, |t| Who::holding(t, unix)), bot: None, credential }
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
            return Decision { core: Verdicts::aside(Lane::Stranger, "decoy", wants_page), cookie: None, credential: None, decoy: Some(kind) };
        }
        let id = if caught {
            inner.decoys.catch();
            Identity::bot(Lane::Impostor, "Stolen bait", "false", "used a planted secret")
        } else if let Some(rule) = waf_hit {
            Identity::bot(Lane::Impostor, "Blocked request", "false", rule.name())
        } else {
            self.identify(inner, v, user_agent, unix)
        };
        let arrival = Arrival { now_s: now, unix_s: unix, path: v.path, query: v.query, wants_page, protect: mode == Mode::Protect };
        let d = inner.core.arrive(&arrival, &id.who, random_id);
        let cookie = d.issue.map(|i| set_cookie(&self.signer.seal(i.token, v.ip, user_agent), i.life_s, v.https));

        let who = id.bot.as_ref().map_or_else(|| shorten(v.ip), |b| b.0.clone());
        let event = Event {
            at: unix,
            lane: d.lane,
            verdict: match d.verdict {
                Verdict::Admit => "admit",
                Verdict::Wait(_) => "wait",
                Verdict::Refuse => "refuse",
            },
            path: v.path.chars().take(80).collect(),
            cost_ms: d.expected_ms,
            who,
            why: d.why,
        };
        inner.stats.arrived(event, d.verdict, v.ip, id.bot.as_ref().map(|b| (b.0.as_str(), b.1)));
        Decision { core: d, cookie, credential: id.credential, decoy: None }
    }

    /// The site has begun to answer, so its work on this request is done.
    pub fn answered(&self, d: &Decision) {
        self.lock().core.answered(d);
    }

    /// Called once for every admitted request. `answered` is `None` if it never got an answer.
    pub fn finish(&self, d: &Decision, path: &str, query: Option<&str>, answered: Option<Answer>) {
        let mut inner = self.lock();
        let inner = &mut *inner;
        let used = inner.core.finish(d, path, query, answered.as_ref());
        let (Some(a), Some(used)) = (answered, used) else { return };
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
        let (origin, strangers) = inner.core.gate.levels(now);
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
            "in_flight": inner.core.in_flight(),
            "backlog_s": inner.core.backlog_s(),
            "origin_level": origin,
            "stranger_level": strangers,
            "warning": inner.warning,
            "lanes": Lane::ALL.map(Lane::name),
            "totals": inner.stats.total,
            "history": inner.stats.history(unix, 90),
            "shapes": inner.core.costs.top(8).iter().map(|s| serde_json::json!({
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
        let (origin, strangers) = inner.core.gate.levels(now);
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
        let _ = writeln!(out, "# TYPE wicketgate_in_flight gauge\nwicketgate_in_flight {}", inner.core.in_flight());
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pass::{Kind, Token};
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
