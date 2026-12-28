//! Compiled into the proxy as it was at 0.1.0 by `record.sh`. Sends made-up traffic through the
//! engine of that version, on a clock that only moves when told to, and writes down every
//! decision. Newer engines have to make the same ones.

use std::cell::Cell;
use std::fmt::Write;

use hyper::HeaderMap;
use hyper::header::{ACCEPT, COOKIE, HeaderValue, USER_AGENT};

use crate::config::{Config, Mode};
use crate::cost::{CostModel, Sample};
use crate::engine::{Answer, Decision, Engine, Visit};
use crate::gate::Verdict;

thread_local! {
    pub static NOW: Cell<f64> = const { Cell::new(0.0) };
    pub static UNIX: Cell<u64> = const { Cell::new(0) };
    pub static ID: Cell<u64> = const { Cell::new(0) };
}

struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn pick<'a>(&mut self, of: &[&'a str]) -> &'a str {
        of[self.below(of.len() as u64) as usize]
    }
    fn repo(&mut self) -> String {
        format!("/{}/{}", self.pick(&["ada", "grace", "linus", "margaret"]), self.pick(&["compiler", "kernel", "atlas", "notes", "orbit"]))
    }
    fn heavy(&mut self) -> String {
        let (repo, hash) = (self.repo(), format!("{:016x}", self.next()));
        match self.below(20) {
            0..=11 => format!("{repo}/commit/{hash}"),
            12..=16 => format!("{repo}/blame/{hash}/src/main.rs"),
            _ => format!("{repo}/archive/{hash}.tar.gz"),
        }
    }
    fn light(&mut self) -> (String, Option<String>) {
        match self.below(12) {
            0..=2 => ("/".into(), None),
            3..=7 => (self.repo(), None),
            8 => (format!("{}/search", self.repo()), Some(format!("q={}&page={}", self.pick(&["gate", "caf%C3%A9"]), self.below(9)))),
            9 => ("/robots.txt".into(), None),
            _ => (format!("{}/commit/{:016x}", self.repo(), self.next()), None),
        }
    }
}

fn cost_of(path: &str) -> f64 {
    if path.starts_with("/assets/") {
        0.4
    } else if path.contains("/archive/") {
        1500.0
    } else if path.contains("/blame/") {
        500.0
    } else if path.contains("/commit/") {
        350.0
    } else if path.contains("/search") {
        120.0
    } else if path == "/" {
        25.0
    } else {
        60.0
    }
}

struct Client {
    ip: String,
    agent: &'static str,
    cookie: Option<String>,
    bot: bool,
    /// Reads on for the whole visit, unlike a crawler, who is somebody else every time.
    person: bool,
}

struct Under {
    n: usize,
    decision: Decision,
    path: String,
    query: Option<String>,
    until: f64,
    answered: bool,
    answer: Option<Answer>,
}

fn name(v: Verdict) -> String {
    match v {
        Verdict::Admit => "admit".into(),
        Verdict::Wait(s) => format!("wait {s}"),
        Verdict::Refuse => "refuse".into(),
    }
}

const AGENTS: [&str; 3] = ["Chrome/143 (Windows)", "Firefox/146 (Linux)", "Safari/19 (Macintosh; \u{e9}t\u{e9})"];

fn siege(seed: u64) -> String {
    let mut out = String::new();
    let engine = Engine::new(Config { mode: Mode::Observe, decoys: false, waf: false, ..Config::default() }, [7; 32]);
    for feed in crate::bots::Directory::feeds() {
        engine.load_ranges(feed, br#"{"prefixes":[{"ipv4Prefix":"192.0.2.0/24"}]}"#).unwrap();
    }
    let mut dice = Dice(seed);
    let mut under: Vec<Under> = Vec::new();
    let mut n = 0;
    let mut people: Vec<Client> = Vec::new();
    for _ in 0..8 {
        let ip = if dice.below(3) == 0 { format!("2001:db8:{:x}::7", dice.below(9)) } else { format!("198.51.{}.7", dice.below(200)) };
        people.push(Client { ip, agent: AGENTS[dice.below(3) as usize], cookie: None, bot: false, person: true });
    }
    // When somebody who was told to wait comes back, and for what.
    let mut back: Vec<(f64, Client, String, Option<String>)> = Vec::new();
    let mut now = 0.0;
    while now < 210.0 {
        let storm = (20.0..80.0).contains(&now) || (130.0..180.0).contains(&now);
        now += if storm { 0.09 } else { 0.4 } * (0.5 + dice.below(1000) as f64 / 1000.0);
        // Whatever was done by now, in order.
        loop {
            under.sort_by(|a, b| a.until.total_cmp(&b.until));
            if under.first().is_none_or(|u| u.until > now) {
                break;
            }
            NOW.set(under[0].until);
            if !under[0].answered {
                under[0].answered = true;
                engine.answered(&under[0].decision);
                let _ = writeln!(out, r#"{{"answered":{}}}"#, under[0].n);
                under[0].until += dice.below(200) as f64 / 1000.0;
                continue;
            }
            let u = under.remove(0);
            match &u.answer {
                Some(a) => {
                    let _ = writeln!(
                        out,
                        r#"{{"finish":{},"status":{},"work_ms":{:?},"bytes":{},"company":{:?}}}"#,
                        u.n, a.status, a.work_ms, a.bytes, a.company
                    );
                }
                None => {
                    let _ = writeln!(out, r#"{{"finish":{}}}"#, u.n);
                }
            }
            engine.finish(&u.decision, &u.path, u.query.as_deref(), u.answer);
        }
        NOW.set(now);
        UNIX.set(1_800_000_000 + now as u64);
        engine.set_mode(if now < 26.0 { Mode::Observe } else { Mode::Protect });

        let returning = back.iter().position(|b| b.0 <= now);
        let (mut who, path, query) = if let Some(i) = returning {
            let (_, who, path, query) = back.swap_remove(i);
            (who, path, query)
        } else if people.is_empty() || storm && dice.below(10) < 7 {
            let ip = format!("{}.{}.{}.{}", 11 + dice.below(180), dice.below(256), dice.below(256), 1 + dice.below(254));
            let agent = AGENTS[dice.below(3) as usize];
            (Client { ip, agent, cookie: None, bot: false, person: false }, dice.heavy(), None)
        } else if dice.below(12) == 0 {
            let agent = dice.pick(&["GPTBot/1.3", "Mozilla/5.0 (compatible; bingbot/2.0)", "meta-externalagent/1.1", "ChatGPT-User/1.0", "ClaudeBot/1.0"]);
            // One in five is not who it says it is.
            let ip = if dice.below(5) == 0 { "203.0.113.9" } else { "192.0.2.9" };
            (Client { ip: ip.into(), agent, cookie: None, bot: true, person: false }, dice.light().0, None)
        } else {
            let i = dice.below(people.len() as u64) as usize;
            let who = people.swap_remove(i);
            let (path, query) = if dice.below(4) == 0 { ("/assets/site.css".into(), None) } else { dice.light() };
            (who, path, query)
        };
        let html = !path.starts_with("/assets/") && dice.below(20) > 0;
        let method = if dice.below(40) == 0 { "POST" } else { "GET" };
        let mut headers = HeaderMap::new();
        headers.insert(USER_AGENT, HeaderValue::from_bytes(who.agent.as_bytes()).unwrap());
        let agent = headers[USER_AGENT].to_str().unwrap_or_default().to_owned();
        headers.insert(ACCEPT, HeaderValue::from_static(if html { "text/html,*/*;q=0.8" } else { "*/*" }));
        if let Some(c) = &who.cookie {
            headers.insert(COOKIE, HeaderValue::from_str(c).unwrap());
        }
        let id = dice.next();
        ID.set(id);
        let d = engine.arrive(&Visit {
            ip: who.ip.parse().unwrap(),
            method,
            host: "forge.example",
            path: &path,
            query: query.as_deref(),
            headers: &headers,
            https: n % 2 == 0,
        });
        let mut line = serde_json::json!({
            "now": now, "unix": UNIX.get(), "protect": engine.mode() == Mode::Protect, "method": method, "path": path, "query": query,
            "ip": who.ip, "agent": agent, "html": html, "cookie": who.cookie, "https": n % 2 == 0,
            // Whether a bot is who it says it is, is found out before the engine is asked.
            "lane": who.bot.then(|| d.lane.name()),
            "want": { "lane": d.lane.name(), "verdict": name(d.verdict), "act": name(d.act), "ms": d.expected_ms, "cookie": d.cookie },
        });
        if d.cookie.is_some() {
            line["id"] = format!("{id:x}").into();
        }
        line.as_object_mut().unwrap().retain(|_, v| !v.is_null());
        line["want"].as_object_mut().unwrap().retain(|_, v| !v.is_null());
        let _ = writeln!(out, "{line}");
        if let Some(c) = &d.cookie {
            who.cookie = Some(format!("theme=dark; {}", c.split(';').next().unwrap()));
        }
        match d.act {
            Verdict::Admit => {
                let company = 1.0 + dice.below(if storm { 7 } else { 2 }) as f64 / 2.0;
                let work_ms = cost_of(&path) * (company / 2.0_f64).max(1.0) * (0.9 + dice.below(2000) as f64 / 10_000.0);
                let status = if dice.below(25) == 0 { 404 } else { 200 };
                let bytes = 200 + dice.below(90_000);
                // One in fifteen leaves before there is an answer.
                let answer = (dice.below(15) > 0).then_some(Answer { status, work_ms, total_ms: work_ms, bytes, company });
                let answered = answer.is_none();
                under.push(Under { n, decision: d, path, query, until: now + work_ms / 1000.0, answered, answer });
                if who.person {
                    people.push(who);
                }
            }
            Verdict::Wait(s) => {
                // Three in four do as they are told, the others are early.
                let early = if dice.below(4) == 0 { 0.4 } else { 1.02 };
                if who.person || !who.bot && dice.below(3) > 0 {
                    back.push((now + f64::from(s) * early, who, path, query));
                }
            }
            Verdict::Refuse => {}
        }
        n += 1;
    }
    out
}

/// Addresses of all sorts, the odd ones included.
fn costs(seed: u64) -> String {
    let mut out = String::new();
    let mut dice = Dice(seed);
    let mut m = CostModel::default();
    let odd = [
        "/", "//", "/a//b/", "/index.html", "/v1.2.3/x", "/2026-12-23/news", "/facade", "/deadbee1", "/deadbeef", "/abcdefg", "/caf\u{e9}/menu",
        "/550e8400-e29b-41d4-a716-446655440000/edit", "/dl/3f2a9c1.tar.gz", "/dl/3f2a9c1.zip", "/dl/readme.1", "/dl/12345.verylongextension",
        "/x/AbC123dEf456gHi789jKl", "/x/this-is-a-rather-long-title-that-goes-on-and-on-for-quite-a-while", "/1/2/3/4/5/6/7/8/9", "/a/b/c/d/e/f/g/h",
        "/\u{65e5}\u{672c}\u{8a9e}/\u{65e5}\u{672c}\u{8a9e}\u{65e5}\u{672c}\u{8a9e}\u{65e5}\u{672c}\u{8a9e}\u{65e5}\u{672c}\u{8a9e}\u{65e5}\u{672c}\u{8a9e}\u{65e5}\u{672c}\u{8a9e}",
    ];
    let queries = [None, None, Some("id=1"), Some("b=2&a=1"), Some("a=1&b=3&a=9"), Some("&&=x&k"), Some(""), Some("e=1&d=1&c=1&b=1&a=1"), Some("a-parameter-name-that-is-too-long=1&z=1")];
    for i in 0..900u64 {
        let path = match dice.below(6) {
            0 => dice.pick(&odd).to_owned(),
            1 => format!("/o{}x/r{}y", dice.below(30), dice.below(9)),
            2 => format!("/o{}x/r{}y/commit/{:016x}", dice.below(30), dice.below(9), dice.next()),
            3 => format!("/tag{}q", dice.below(40)),
            4 => dice.heavy(),
            _ => dice.light().0,
        };
        let query = queries[dice.below(9) as usize];
        if i % 3 == 2 {
            let _ = writeln!(out, "{}", serde_json::json!({ "estimate": path, "query": query, "ms": m.estimate(&path, query) }));
        } else {
            let sample = Sample { ms: cost_of(&path) * (0.5 + dice.below(1000) as f64 / 1000.0), measured: dice.below(4) > 0 };
            let anonymous = dice.below(2) == 0;
            m.learn(&path, query, sample, anonymous);
            let _ = writeln!(
                out,
                "{}",
                serde_json::json!({ "learn": path, "query": query, "ms": sample.ms, "measured": sample.measured, "anonymous": anonymous })
            );
        }
    }
    out
}

#[test]
fn record() {
    for (file, make, seed) in [("siege-0.1.0.jsonl", siege as fn(u64) -> String, 1), ("costs-0.1.0.jsonl", costs, 1)] {
        let text = make(seed);
        // How often a second run says something else. Without `RECORD_TO` this is all that happens.
        let again: Vec<String> = (0..20).map(|_| make(seed)).collect();
        let differ = |b: &String| b.lines().zip(text.lines()).filter(|(a, b)| a != b).count();
        println!("{file}: {} lines, of which {:?} differ in later runs", text.lines().count(), again.iter().map(differ).collect::<Vec<_>>());
        if let Ok(to) = std::env::var("RECORD_TO") {
            assert!(again.iter().all(|b| *b == text), "{file} is not the same twice");
            std::fs::write(std::path::Path::new(&to).join(file), text).unwrap();
        }
    }
}
