//! Records what the door does under a made-up crowd, for versions of it in other languages to
//! follow. `RECORD=1 cargo test -p wicketgate-core --test door` writes the file anew; otherwise
//! this checks that it is up to date. See `vectors/README.md`.

use std::collections::{HashMap, VecDeque};

use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use wicketgate_core::{Act, Door, Lane, Limits, Settings, Signer, Verdict, Visit};

struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// How long the made-up site works on a page, and how much it sends.
fn page(path: &str) -> (f64, u64) {
    match path {
        p if p.starts_with("/static/") => (0.4, 20_000),
        p if p.contains("/archive/") => (1500.0, 4_000_000),
        p if p.contains("/commit/") => (350.0, 60_000),
        p if p.contains("/search") => (140.0, 30_000),
        "/feed/poll" => (20_000.0, 10),
        _ => (45.0, 15_000),
    }
}

fn trace() -> Vec<Value> {
    let secret = "the same in every language";
    let options = json!({
        "secret": secret, "capacity": 2.5, "mode": "observe", "target": 0.8, "strangers": 0.5, "collectorsShare": 0.2,
        "open": ["/health", "/feed/**"], "forgetMs": 15_000.0,
    });
    let settings = Settings {
        limits: Limits { capacity: 2.5, target: 0.8, strangers: 0.5, collectors: 0.2 },
        protect: false,
        block_collectors: false,
        open: vec!["/health".into(), "/feed/**".into()],
        forget_ms: Some(15_000.0),
    };
    let seed = 0x8000_0000_8000_0000;
    let mut door = Door::new(settings, Signer::from_secret(secret.as_bytes()), seed, 0.0);
    let mut out = vec![json!({ "options": options, "seed": format!("{seed:x}") })];
    let mut dice = Dice(0x5EED);
    // The site works on three requests at a time: token, when it is done, and the page.
    let (mut busy, mut queue) = (Vec::<(u32, f64, String)>::new(), VecDeque::<u32>::new());
    let mut paths = HashMap::<u32, String>::new();
    // People keep their cookie; those told to wait come back.
    let mut people: Vec<Option<String>> = vec![None; 7];
    let mut back: Vec<(f64, Option<usize>, Option<String>, String)> = Vec::new();
    let (mut now, mut arrivals) = (0.0f64, 0u64);
    let round = |x: f64| (x * 1000.0).round() / 1000.0;

    while now < 110_000.0 {
        let storm = (15_000.0..50_000.0).contains(&now) || (80_000.0..90_000.0).contains(&now);
        let next_arrival = round(now + if storm { 40.0 } else { 300.0 } * (0.3 + dice.below(1400) as f64 / 1000.0));
        // Everything that happens before that, in order.
        loop {
            while busy.len() < 3
                && let Some(t) = queue.pop_front()
            {
                let path = paths[&t].clone();
                busy.push((t, round(now + page(&path).0), path));
            }
            let done = busy.iter().enumerate().min_by(|a, b| a.1.1.total_cmp(&b.1.1)).map(|(i, b)| (i, b.1));
            let tick = door.next_tick();
            let first = done.map_or(f64::INFINITY, |d| d.1).min(tick.unwrap_or(f64::INFINITY));
            if first > next_arrival {
                break;
            }
            now = first;
            let mut line = if tick.is_some_and(|t| t <= now) {
                door.tick(now);
                json!({ "tick": true })
            } else {
                let (i, _) = done.unwrap();
                let (token, _, path) = busy.swap_remove(i);
                let bytes = page(&path).1;
                if dice.below(12) > 0 {
                    let status = if dice.below(20) == 0 { 404 } else { 200 };
                    // Some hosts measure the work themselves.
                    let work = (dice.below(3) == 0).then(|| round(page(&path).0 * 1.1));
                    door.answered(token, status, work, now);
                    let mut line = json!({ "answered": token, "status": status, "now": now, "called": door.called(), "next": door.next_tick() });
                    if let Some(work) = work {
                        line["work"] = work.into();
                    }
                    queue.extend(line["called"].as_array().unwrap().iter().map(|t| t.as_u64().unwrap() as u32));
                    out.push(line);
                }
                door.finish(token, bytes, now);
                json!({ "finish": token, "bytes": bytes })
            };
            let called = door.called();
            queue.extend(&called);
            (line["now"], line["called"], line["next"]) = (now.into(), called.into(), door.next_tick().into());
            out.push(line);
        }
        now = next_arrival;
        if arrivals == 60 {
            door.set_protect(true);
            out.push(json!({ "mode": "protect" }));
        }

        let due = back.iter().position(|b| b.0 <= now);
        let (person, cookie, path) = if let Some(i) = due {
            let (_, person, cookie, path) = back.swap_remove(i);
            (person, cookie, path)
        } else if storm && dice.below(10) < 6 {
            let hash = dice.next();
            let path = if dice.below(8) == 0 {
                format!("/r{}/archive/{hash:016x}.zip", dice.below(5))
            } else {
                format!("/r{}/commit/{hash:016x}", dice.below(5))
            };
            (None, None, path)
        } else {
            let who = dice.below(7) as usize;
            let path = match dice.below(12) {
                0..=2 => "/static/site.css?v=3".into(),
                3 => format!("/r{}/search?q=gate&page={}", dice.below(5), dice.below(9)),
                4 => "/health".into(),
                5 if dice.below(3) == 0 => "/feed/poll".into(),
                6 => format!("/r{}/commit/{:016x}", dice.below(5), dice.next()),
                _ => format!("/r{}", dice.below(5)),
            };
            (Some(who), people[who].clone(), path)
        };
        let lane = match (person, dice.below(25)) {
            (None, 0) => Some(Lane::Collector),
            (None, 1) => Some(Lane::Search),
            (None, 2) => Some(Lane::Impostor),
            (Some(0), _) => Some(Lane::Regular),
            _ => None,
        };
        let ip = person.map_or_else(
            || format!("{}.{}.7.9", 11 + dice.below(90), dice.below(250)),
            |p| if p == 3 { "2001:db8:1:2::5".into() } else { format!("198.51.100.{p}") },
        );
        let agent = if person == Some(2) { "Lynx/2.9 (\u{e9}t\u{e9})" } else { "Firefox/146.0" };
        let html = !path.starts_with("/static/") && dice.below(15) > 0;
        let method = ["GET", "GET", "GET", "GET", "GET", "GET", "HEAD", "POST"][dice.below(8) as usize];
        let unix_ms = 1_800_000_000_000.0 + now;
        let (p, q) = path.split_once('?').map_or((path.as_str(), None), |(p, q)| (p, Some(q)));
        let g = door.arrive(&Visit {
            now_ms: now,
            unix_s: (unix_ms / 1000.0) as u64,
            method,
            path: p,
            query: q,
            ip: ip.parse().ok(),
            user_agent: agent,
            accept: html.then_some("text/html,*/*;q=0.8"),
            cookie: cookie.as_deref(),
            https: arrivals.is_multiple_of(2),
            lane,
        });
        let mut line = json!({
            "arrive": path, "now": now, "method": method, "ip": ip, "agent": agent, "html": html, "cookie": cookie, "https": arrivals.is_multiple_of(2),
            "lane": lane.map(Lane::name),
        });
        let verdict = match g.verdict {
            Verdict::Admit => "admit",
            Verdict::Wait(_) => "wait",
            Verdict::Refuse => "refuse",
        };
        let mut want = json!({ "lane": g.lane.name(), "verdict": verdict, "why": g.why, "ms": g.expected_ms, "cookie": g.cookie });
        let mut fresh = g.cookie.clone();
        match &g.act {
            Act::Go(t) => {
                (want["act"], want["token"]) = ("go".into(), (*t).into());
                paths.insert(*t, path.clone());
                queue.push_back(*t);
            }
            Act::Line(t) => {
                (want["act"], want["token"]) = ("line".into(), (*t).into());
                paths.insert(*t, path.clone());
            }
            Act::Reply(r) => {
                let digest: String = Sha256::digest(&r.body).iter().take(8).map(|b| format!("{b:02x}")).collect();
                (want["act"], want["status"], want["headers"], want["body"]) = ("reply".into(), r.status.into(), json!(r.headers), digest.into());
                fresh = r.headers.iter().find(|h| h.0 == "set-cookie").map(|h| h.1.clone());
                if let Some(wait) = r.headers.iter().find(|h| h.0 == "retry-after") {
                    let wait: f64 = wait.1.parse().unwrap();
                    // One in four comes back too soon.
                    let after = wait * if dice.below(4) == 0 { 500.0 } else { 1020.0 };
                    if person.is_some() || dice.below(4) == 0 {
                        let kept = fresh.as_ref().map(|c| c.split(';').next().unwrap().to_owned()).or(cookie.clone());
                        back.push((now + after, person, kept, path.clone()));
                    }
                }
            }
        }
        if let (Some(who), Some(c)) = (person, &fresh) {
            people[who] = Some(format!("a=1; {}", c.split(';').next().unwrap()));
        }
        let called = door.called();
        queue.extend(&called);
        want.as_object_mut().unwrap().retain(|_, v| !v.is_null());
        line.as_object_mut().unwrap().retain(|_, v| !v.is_null());
        (line["want"], line["called"], line["next"]) = (want, called.into(), door.next_tick().into());
        out.push(line);
        // Some lose patience while they stand in line.
        if let Act::Line(t) = g.act
            && dice.below(6) == 0
        {
            door.finish(t, 0, now);
            let called = door.called();
            queue.extend(&called);
            out.push(json!({ "finish": t, "bytes": 0, "now": now, "called": called, "next": door.next_tick() }));
        }
        arrivals += 1;
    }
    let stats: Value = serde_json::from_str(&door.stats(now).json()).unwrap();
    out.push(json!({ "stats": stats, "now": now }));
    out
}

#[test]
fn the_recording_is_up_to_date() {
    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/vectors/door.jsonl");
    let lines = trace();
    let count = |what: &str| lines.iter().filter(|l| l["want"]["act"] == what).count();
    assert!(count("line") > 50 && count("reply") > 300 && count("go") > 200, "{} {} {}", count("go"), count("line"), count("reply"));
    assert!(lines.iter().filter(|l| l["tick"] == true).count() > 5);
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    if std::env::var_os("RECORD").is_some() {
        std::fs::write(file, text).unwrap();
        return;
    }
    let kept = std::fs::read_to_string(file).unwrap().replace("\r\n", "\n");
    for (i, (a, b)) in text.lines().zip(kept.lines()).enumerate() {
        assert_eq!(a, b, "line {}", i + 1);
    }
    assert_eq!(text.len(), kept.len());
}
