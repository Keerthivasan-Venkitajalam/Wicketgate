//! Runs an existing access log through the gate, to show what it would have done.
//!
//! Logs hold no cookies, so visitors are told apart by address and browser together: seen
//! again after a few seconds counts as having waited, after a minute as a regular.

use std::collections::HashMap;
use std::fmt::Write;
use std::io::BufRead;
use std::net::IpAddr;

use crate::bots;
use crate::config::Config;
use crate::cost::{CostModel, Sample};
use crate::gate::{Gate, Lane, Request, Verdict};

#[derive(Debug, PartialEq)]
pub struct Line {
    pub at: f64,
    pub ip: IpAddr,
    pub method: String,
    pub path: String,
    pub query: Option<String>,
    pub status: u16,
    pub bytes: u64,
    pub user_agent: String,
    /// Not every log format records it.
    pub ms: Option<f64>,
}

/// nginx or Apache "combined" (optionally ending in the request time), or Caddy's JSON.
pub fn parse(line: &str) -> Option<Line> {
    let line = line.trim();
    if line.starts_with('{') { parse_json(line) } else { parse_combined(line) }
}

fn split_uri(uri: &str) -> (String, Option<String>) {
    match uri.split_once('?') {
        Some((p, q)) => (p.to_owned(), Some(q.to_owned())),
        None => (uri.to_owned(), None),
    }
}

fn parse_json(line: &str) -> Option<Line> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let r = v.get("request")?;
    let text = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_str()).map(String::from);
    let (path, query) = split_uri(&text(r, "uri")?);
    let agent = r.get("headers").and_then(|h| h.get("User-Agent")).and_then(|a| a.get(0)).and_then(|a| a.as_str()).unwrap_or_default();
    Some(Line {
        at: v.get("ts")?.as_f64()?,
        ip: text(r, "client_ip").or_else(|| text(r, "remote_ip"))?.parse().ok()?,
        method: text(r, "method")?,
        path,
        query,
        status: u16::try_from(v.get("status")?.as_u64()?).ok()?,
        bytes: v.get("size").and_then(serde_json::Value::as_u64).unwrap_or(0),
        user_agent: agent.to_owned(),
        ms: v.get("duration").and_then(serde_json::Value::as_f64).map(|s| s * 1000.0),
    })
}

fn parse_combined(line: &str) -> Option<Line> {
    let (ip, rest) = line.split_once(' ')?;
    let rest = &rest[rest.find('[')? + 1..];
    let (time, rest) = rest.split_once(']')?;
    let (request, rest) = quoted(rest)?;
    let mut parts = request.split(' ');
    let (method, uri) = (parts.next()?.to_owned(), parts.next()?);
    let mut numbers = rest.split_whitespace();
    let status = numbers.next()?.parse().ok()?;
    let bytes = numbers.next()?.parse().unwrap_or(0);
    let (_, rest) = quoted(rest).unwrap_or_default();
    let (agent, rest) = quoted(rest).unwrap_or_default();
    // nginx's $request_time is seconds with three decimals, wherever it was appended.
    let ms = rest.split_whitespace().map(|t| t.trim_matches('"')).find(|t| t.contains('.')).and_then(|t| t.parse::<f64>().ok()).map(|s| s * 1000.0);
    let (path, query) = split_uri(uri);
    Some(Line { at: parse_time(time)?, ip: ip.parse().ok()?, method, path, query, status, bytes, user_agent: agent.to_owned(), ms })
}

/// The next `"…"`, and what follows it.
fn quoted(s: &str) -> Option<(&str, &str)> {
    let start = s.find('"')? + 1;
    let mut escaped = false;
    let end = s[start..].find(|c| {
        let stop = c == '"' && !escaped;
        escaped = c == '\\' && !escaped;
        stop
    })? + start;
    Some((&s[start..end], &s[end + 1..]))
}

/// `23/Dec/2026:15:28:01 +0530` to Unix seconds.
fn parse_time(s: &str) -> Option<f64> {
    const MONTHS: &str = "JanFebMarAprMayJunJulAugSepOctNovDec";
    let (stamp, zone) = s.split_once(' ').unwrap_or((s, "+0000"));
    let mut p = stamp.split(['/', ':']);
    let day: i64 = p.next()?.parse().ok()?;
    let month = MONTHS.find(p.next()?)? as i64 / 3 + 1;
    let year: i64 = p.next()?.parse().ok()?;
    let mut n = || p.next()?.parse::<i64>().ok();
    let (h, m, sec) = (n()?, n()?, n()?);
    // Days since 1970, counting years from March so that leap days come last.
    let y = if month <= 2 { year - 1 } else { year };
    let (era, moy) = (y.div_euclid(400), (month + 9) % 12);
    let yoe = y - era * 400;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + (153 * moy + 2) / 5 + day - 1 - 719_468;
    let sign = if zone.starts_with('-') { -1 } else { 1 };
    let digits: i64 = zone.get(1..)?.parse().ok()?;
    let offset = sign * (digits / 100 * 3600 + digits % 100 * 60);
    Some((days * 86_400 + h * 3600 + m * 60 + sec - offset) as f64)
}

fn is_asset(path: &str) -> bool {
    let ext = path.rsplit('/').next().and_then(|f| f.rsplit_once('.')).map(|(_, e)| e.to_ascii_lowercase());
    ext.is_some_and(|e| ["css", "js", "mjs", "png", "jpg", "jpeg", "gif", "svg", "webp", "avif", "ico", "woff", "woff2", "ttf"].contains(&e.as_str()))
}

#[derive(Default)]
struct Visitor {
    first: f64,
    pages: u32,
    assets: u32,
    page_waits: u32,
    minute: (u64, u32),
}

#[derive(Default)]
pub struct Report {
    pub lines: u64,
    pub skipped: u64,
    pub first: f64,
    pub last: f64,
    pub addresses: usize,
    pub brief: usize,
    pub timed: bool,
    pub origin_ms: f64,
    pub kept_ms: f64,
    pub waits: u64,
    pub people: usize,
    pub people_pages: u64,
    pub people_waits: u64,
    pub per_address_stops: u64,
    pub bots: Vec<(String, u64)>,
    pub shapes: Vec<crate::cost::Shape>,
}

pub fn run(input: impl BufRead, config: &Config) -> Result<Report, String> {
    let mut gate: Option<Gate> = None;
    let mut costs = CostModel::default();
    let mut visitors: HashMap<(IpAddr, String), Visitor> = HashMap::new();
    let mut addresses: HashMap<IpAddr, u32> = HashMap::new();
    let mut named: HashMap<&'static str, u64> = HashMap::new();
    let mut r = Report::default();
    let mut clock = 0.0_f64;

    for line in input.split(b'\n') {
        let line = line.map_err(|e| e.to_string())?;
        let line = String::from_utf8_lossy(&line);
        if line.trim().is_empty() {
            continue;
        }
        let Some(l) = parse(&line) else {
            r.skipped += 1;
            continue;
        };
        if r.lines == 0 {
            r.first = l.at;
            clock = l.at;
            gate = Some(Gate::new(config.limits(), l.at));
        }
        // Lines are written when a request ends, so they are only roughly in order.
        clock = clock.max(l.at);
        r.lines += 1;
        r.last = clock;
        *addresses.entry(l.ip).or_default() += 1;

        let bot = bots::claimed(&l.user_agent);
        let v = visitors.entry((l.ip, l.user_agent.clone())).or_insert_with(|| Visitor { first: clock, ..Visitor::default() });
        let known = clock - v.first;
        let asset = is_asset(&l.path);
        if asset {
            v.assets += 1;
        } else {
            v.pages += 1;
        }
        let minute = (clock / 60.0) as u64;
        v.minute = if v.minute.0 == minute { (minute, v.minute.1 + 1) } else { (minute, 1) };
        if v.minute.1 > 60 {
            r.per_address_stops += 1;
        }
        let lane = match bot {
            _ if config.is_open(&l.path) => Lane::Open,
            Some(_) => Lane::Collector,
            None if known >= 60.0 => Lane::Regular,
            None if known >= 4.0 => Lane::Newcomer,
            None => Lane::Stranger,
        };
        if let Some(b) = bot {
            *named.entry(b.name).or_default() += 1;
        }

        let used = l.ms.map_or_else(|| if asset { 1.0 } else { crate::cost::UNKNOWN_MS }, |ms| ms + 0.1);
        r.timed |= l.ms.is_some();
        r.origin_ms += used;
        let expected = costs.estimate(&l.path, l.query.as_deref());
        let id = crate::visitor_key(&l.ip, &l.user_agent);
        let gate = gate.as_mut().ok_or("no gate")?;
        let verdict = gate.decide(&Request { now: clock, lane, cost_ms: expected, visitor: Some(id), waited_s: known, backlog_ms: 0.0 });
        if l.status < 300 {
            costs.learn(&l.path, l.query.as_deref(), Sample::measured(used), lane != Lane::Regular && lane != Lane::Newcomer);
        }
        if verdict == Verdict::Admit {
            gate.settle(lane, expected, used);
            r.kept_ms += used;
        } else {
            r.waits += 1;
            v.page_waits += u32::from(!asset);
        }
    }
    if r.lines == 0 {
        return Err("no line looked like an nginx, Apache or Caddy access log".into());
    }
    r.addresses = addresses.len();
    r.brief = addresses.values().filter(|n| **n <= 2).count();
    for ((_, agent), v) in &visitors {
        // Browsers fetch the pictures and styles that belong to a page; crawlers seldom do.
        if v.pages > 0 && v.assets >= v.pages && bots::claimed(agent).is_none() {
            r.people += 1;
            r.people_pages += u64::from(v.pages);
            r.people_waits += u64::from(v.page_waits);
        }
    }
    r.bots = named.into_iter().map(|(n, c)| (n.to_owned(), c)).collect();
    r.bots.sort_by_key(|b| std::cmp::Reverse(b.1));
    r.shapes = costs.top(8);
    Ok(r)
}

fn percent(part: f64, whole: f64) -> String {
    if whole <= 0.0 { "0%".into() } else { format!("{:.0}%", 100.0 * part / whole) }
}

fn grouped(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

pub fn describe(r: &Report, c: &Config) -> String {
    let mut o = String::new();
    let hours = (r.last - r.first).max(1.0) / 3600.0;
    let _ = writeln!(o, "\n  {} requests over {hours:.1} hours, from {} addresses", grouped(r.lines), grouped(r.addresses as u64));
    if r.skipped > 0 {
        let _ = writeln!(o, "  {} lines were not understood and left out", grouped(r.skipped));
    }
    let _ = writeln!(o, "\nWho came");
    let _ = writeln!(o, "  {:>5}  of addresses made only one or two requests", percent(r.brief as f64, r.addresses as f64));
    let bots: u64 = r.bots.iter().map(|b| b.1).sum();
    let _ = writeln!(o, "  {:>5}  of requests came from bots that say so", percent(bots as f64, r.lines as f64));
    for (name, n) in r.bots.iter().take(5) {
        let _ = writeln!(o, "           {name:<18} {:>10}", grouped(*n));
    }
    let _ = writeln!(o, "  {:>5}  visitors behaved like a browser", grouped(r.people as u64));
    if r.timed {
        let _ = writeln!(o, "\nWhat cost the most                           requests   each   share");
        for s in &r.shapes {
            let label: String = s.label.chars().take(40).collect();
            let _ = writeln!(o, "  {label:<41} {:>9} {:>4.0}ms  {:>5}", grouped(s.hits), s.each_ms, percent(s.total_ms, r.origin_ms));
        }
    }
    let _ = writeln!(o, "\nWith Wicketgate (capacity {})", c.capacity);
    let _ = writeln!(o, "  {:>5}  less work for your site", percent(r.origin_ms - r.kept_ms, r.origin_ms));
    let _ = writeln!(o, "  {:>5}  of requests would have been told to wait", percent(r.waits as f64, r.lines as f64));
    let _ = writeln!(o, "  {:>5}  of pages opened by browser-like visitors would have waited", percent(r.people_waits as f64, r.people_pages as f64));
    let _ = writeln!(
        o,
        "\nFor comparison, 60 requests a minute per address would have stopped {} of requests.",
        percent(r.per_address_stops as f64, r.lines as f64)
    );
    if !r.timed {
        let _ = writeln!(
            o,
            "\nThis log has no request times, so every page was counted as equally expensive and the\nsaving is only a rough guess. In nginx, add $request_time to the end of log_format."
        );
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) Chrome/143.0.0.0 Safari/537.36";

    #[test]
    fn reads_nginx_apache_and_caddy() {
        let nginx = format!(r#"203.0.113.9 - - [23/Dec/2026:15:28:01 +0530] "GET /a/b?id=1 HTTP/1.1" 200 5120 "-" "{UA}" 0.431"#);
        let l = parse(&nginx).unwrap();
        assert_eq!((l.path.as_str(), l.query.as_deref(), l.status, l.bytes, l.ms), ("/a/b", Some("id=1"), 200, 5120, Some(431.0)));
        assert_eq!(l.at, 1_798_019_881.0);
        assert_eq!(l.user_agent, UA);
        let apache = r#"2001:db8::1 - bob [01/Mar/2024:00:00:00 +0000] "GET / HTTP/2.0" 304 - "https://x.example/\"q\"" "Fire\"fox""#;
        let l = parse(apache).unwrap();
        assert_eq!((l.bytes, l.ms, l.at), (0, None, 1_709_251_200.0));
        assert_eq!(l.user_agent, "Fire\\\"fox");
        let caddy = r#"{"ts":1798019881.5,"request":{"remote_ip":"10.0.0.1","client_ip":"203.0.113.9","method":"GET","uri":"/x?y=1","headers":{"User-Agent":["curl/8"]}},"duration":0.25,"size":9,"status":200}"#;
        let l = parse(caddy).unwrap();
        assert_eq!((l.ip.to_string().as_str(), l.ms, l.path.as_str()), ("203.0.113.9", Some(250.0), "/x"));
        for junk in ["", "hello", "{}", "1.2.3.4 - - [bad] \"GET / HTTP/1.1\" 200 1", "é \"\" ["] {
            assert_eq!(parse(junk), None, "{junk}");
        }
    }

    /// An hour like the ones described by people who run small forges: thousands of addresses,
    /// one or two requests each, on expensive pages, while a few people browse.
    fn siege() -> String {
        let mut events: Vec<(u32, String)> = Vec::new();
        let stamp = |t: u32| format!("23/Dec/2026:{:02}:{:02}:{:02} +0000", 10 + t / 3600, t / 60 % 60, t % 60);
        for i in 0..18_000u32 {
            let t = i / 5;
            events.push((
                t,
                format!(
                    r#"{}.{}.{}.{} - - [{}] "GET /o{}/r{}/commit/{:040x} HTTP/1.1" 200 9000 "-" "{UA}" 0.900"#,
                    20 + i % 90,
                    i / 256 % 256,
                    i % 256,
                    i % 250,
                    stamp(t),
                    i % 9,
                    i % 31,
                    u64::from(i) * 1_000_003 + 99_999_999
                ),
            ));
        }
        for person in 0..6u32 {
            for page in 0..60u32 {
                let t = 300 + person * 40 + page * 40;
                events.push((
                    t,
                    format!(r#"192.0.2.{person} - - [{}] "GET /o{person}/r{page} HTTP/1.1" 200 9000 "-" "{UA} P{person}" 0.060"#, stamp(t)),
                ));
                for a in ["site.css", "logo.svg"] {
                    events.push((t, format!(r#"192.0.2.{person} - - [{}] "GET /assets/{a} HTTP/1.1" 200 900 "-" "{UA} P{person}" 0.001"#, stamp(t))));
                }
            }
        }
        events.sort_by_key(|e| e.0);
        events.into_iter().map(|e| e.1).collect::<Vec<_>>().join("\n")
    }

    #[test]
    fn a_siege_is_held_off_and_people_barely_notice() {
        let r = run(siege().as_bytes(), &Config::default()).unwrap();
        assert_eq!(r.skipped, 0);
        assert!((r.origin_ms - r.kept_ms) / r.origin_ms > 0.8, "saved {}", percent(r.origin_ms - r.kept_ms, r.origin_ms));
        assert_eq!(r.people, 6);
        assert!(r.people_waits * 100 <= r.people_pages * 2, "{} of {}", r.people_waits, r.people_pages);
        assert_eq!(r.per_address_stops, 0, "a limit per address sees nothing wrong");
        assert_eq!(r.shapes[0].label, "/*/*/commit/#");
        let text = describe(&r, &Config::default());
        assert!(text.contains("/*/*/commit/#") && !text.contains("NaN"), "{text}");
    }

    #[test]
    fn an_empty_or_foreign_log_says_so() {
        assert!(run("".as_bytes(), &Config::default()).is_err());
        assert!(run("not a log\n\n".as_bytes(), &Config::default()).is_err());
    }
}
