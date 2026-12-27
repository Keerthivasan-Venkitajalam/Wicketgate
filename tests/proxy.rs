//! The compiled program, spoken to over plain sockets.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::thread;
use std::time::{Duration, Instant};

const CHROME: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";

fn free_port() -> SocketAddr {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap()
}

struct Gate {
    child: Child,
    at: SocketAddr,
    dashboard: SocketAddr,
    /// Kept open, so the program always has somewhere to print.
    _said: BufReader<ChildStdout>,
}

impl Drop for Gate {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A running gate. A free port can be taken by another test before the gate gets to it, and then
/// the gate stops with an error, so it is started again on other ports.
fn gate(site: SocketAddr, settings: &str) -> Gate {
    (0..5).find_map(|_| try_gate(site, settings)).expect("the gate did not start")
}

fn try_gate(site: SocketAddr, settings: &str) -> Option<Gate> {
    let (at, dashboard) = (free_port(), free_port());
    let file = std::env::temp_dir().join(format!("wicketgate-{}-{}.toml", std::process::id(), at.port()));
    std::fs::write(
        &file,
        format!("listen = \"{at}\"\nupstream = \"http://{site}\"\ndashboard = \"{dashboard}\"\nfetch_lists = false\nsigned_agents = []\n{settings}"),
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_wicketgate"))
        .args(["run", "--config"])
        .arg(&file)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    // It prints its mode once it holds both ports. Connecting to find out would also succeed when
    // another test's server is on the port, or just before the gate gives up.
    let mut said = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while !line.trim_start().starts_with("mode ") {
        line.clear();
        if said.read_line(&mut line).unwrap() == 0 {
            let _ = child.wait();
            let _ = std::fs::remove_file(file);
            return None;
        }
    }
    let _ = std::fs::remove_file(file);
    Some(Gate { child, at, dashboard, _said: said })
}

/// What the site received, and the socket to answer on.
struct Hit {
    head: String,
    stream: BufReader<TcpStream>,
}

impl Hit {
    fn header(&self, name: &str) -> Vec<String> {
        self.head.lines().filter_map(|l| l.split_once(':')).filter(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_owned()).collect()
    }
    fn reply(&mut self, text: &str) {
        self.stream.get_mut().write_all(text.as_bytes()).unwrap();
    }
}

fn head(stream: &mut BufReader<TcpStream>) -> Option<String> {
    let mut out = String::new();
    loop {
        let mut line = String::new();
        if stream.read_line(&mut line).ok()? == 0 {
            return None;
        }
        if line == "\r\n" {
            return Some(out);
        }
        out.push_str(&line);
    }
}

/// A site that hands every connection's first request to the test.
fn site() -> (SocketAddr, Receiver<Hit>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = l.local_addr().unwrap();
    let (tx, rx) = channel();
    thread::spawn(move || {
        for s in l.incoming().flatten() {
            let tx = tx.clone();
            thread::spawn(move || {
                s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
                let mut stream = BufReader::new(s);
                if let Some(head) = head(&mut stream) {
                    let _ = tx.send(Hit { head, stream });
                }
            });
        }
    });
    (at, rx)
}

/// A site that answers everything with `reply` after `ms`, one request per connection.
fn simple_site(ms: u64, reply: &'static str) -> SocketAddr {
    let (at, hits) = site();
    thread::spawn(move || {
        for mut h in hits {
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(ms));
                let _ = h.stream.get_mut().write_all(reply.as_bytes());
            });
        }
    });
    at
}

const OK: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 2\r\nConnection: close\r\n\r\nhi";

/// A site that answers by path: `f` sees the path and returns a status, content type and body.
fn path_site(f: impl Fn(&str) -> (u16, &'static str, &'static str) + Send + Sync + 'static) -> SocketAddr {
    let (at, hits) = site();
    let f = std::sync::Arc::new(f);
    thread::spawn(move || {
        for mut h in hits {
            let f = f.clone();
            thread::spawn(move || {
                let path = h.head.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/").to_owned();
                let (status, ct, body) = f(&path);
                let reason = if status == 404 { "Not Found" } else { "OK" };
                h.reply(&format!(
                    "HTTP/1.1 {status} {reason}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                ));
            });
        }
    });
    at
}

fn open(at: SocketAddr, request: &str) -> BufReader<TcpStream> {
    let mut s = TcpStream::connect(at).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    s.write_all(request.as_bytes()).unwrap();
    BufReader::new(s)
}

fn ask(at: SocketAddr, request: &str) -> (String, String) {
    let mut s = open(at, request);
    let h = head(&mut s).unwrap_or_default();
    let mut body = Vec::new();
    let _ = s.read_to_end(&mut body);
    (h, String::from_utf8_lossy(&body).into_owned())
}

fn get(path: &str, extra: &str) -> String {
    format!("GET {path} HTTP/1.1\r\nHost: site.example\r\nUser-Agent: {CHROME}\r\nAccept: text/html\r\nConnection: close\r\n{extra}\r\n")
}

fn wait_for(rx: &Receiver<Hit>) -> Hit {
    rx.recv_timeout(Duration::from_secs(10)).expect("the site was asked")
}

#[test]
fn the_site_sees_a_clean_request() {
    let (at, hits) = site();
    let g = gate(at, "");
    let mut s = open(
        g.at,
        "GET /a%20b/../c?x=%2F HTTP/1.1\r\nHost: Site.example:81\r\nCookie: a=1; wicket=junk\r\nConnection: close, X-Hop\r\nX-Hop: 1\r\n\
         X-Forwarded-For: 203.0.113.9\r\nX-Forwarded-Proto: https\r\nProxy-Authorization: secret\r\n\r\n",
    );
    let mut h = wait_for(&hits);
    assert!(h.head.starts_with("GET /a%20b/../c?x=%2F HTTP/1.1\r\n"), "the address arrives untouched: {}", h.head);
    assert_eq!(h.header("host"), ["Site.example:81"]);
    assert_eq!(h.header("cookie"), ["a=1"]);
    assert_eq!(h.header("x-forwarded-for"), ["203.0.113.9, 127.0.0.1"]);
    assert_eq!(h.header("x-forwarded-proto"), ["https"]);
    assert!(h.header("x-hop").is_empty() && h.header("proxy-authorization").is_empty(), "{}", h.head);
    h.reply("HTTP/1.1 404 Not Found\r\nSet-Cookie: s=1\r\nSet-Cookie: t=2\r\nContent-Length: 4\r\nX-Site: yes\r\n\r\ngone");
    let answer = head(&mut s).unwrap();
    assert!(answer.starts_with("HTTP/1.1 404") && answer.to_lowercase().contains("x-site: yes"), "{answer}");
    assert_eq!(answer.to_lowercase().matches("set-cookie").count(), 2);
}

#[test]
fn a_stranger_cannot_claim_another_address() {
    let (at, hits) = site();
    let g = gate(at, "trusted_proxies = [\"10.9.9.9\"]\n");
    let _s = open(g.at, &get("/", "X-Forwarded-For: 8.8.8.8\r\nX-Forwarded-Proto: https\r\n"));
    let h = wait_for(&hits);
    assert_eq!(h.header("x-forwarded-for"), ["127.0.0.1"]);
    assert_eq!(h.header("x-forwarded-proto"), ["http"]);
}

#[test]
fn answers_are_streamed_not_stored() {
    let (at, hits) = site();
    let g = gate(at, "");
    let mut s = open(g.at, &get("/events", ""));
    let mut h = wait_for(&hits);
    h.reply("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nfirst\r\n");
    head(&mut s).unwrap();
    // The first piece arrives while the site has not finished.
    let mut seen = String::new();
    while !seen.contains("first") {
        let mut b = [0; 1];
        s.read_exact(&mut b).unwrap();
        seen.push(b[0] as char);
    }
    h.reply("4\r\nlast\r\n0\r\n\r\n");
    s.read_to_string(&mut seen).unwrap();
    assert!(seen.contains("last"));
}

#[test]
fn large_uploads_and_downloads_arrive_whole() {
    let (at, hits) = site();
    let g = gate(at, "");
    let size = 6_000_000;
    let mut s = open(g.at, &format!("POST /up HTTP/1.1\r\nHost: a\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n"));
    let mut writer = s.get_ref().try_clone().unwrap();
    let sent: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
    let copy = sent.clone();
    thread::spawn(move || writer.write_all(&copy).unwrap());
    let mut h = wait_for(&hits);
    let mut got = vec![0; size];
    h.stream.read_exact(&mut got).unwrap();
    assert!(got == sent, "upload differs");
    h.reply(&format!("HTTP/1.1 200 OK\r\nContent-Length: {size}\r\n\r\n"));
    let back = got.clone();
    let mut w = h.stream.get_ref().try_clone().unwrap();
    thread::spawn(move || w.write_all(&back).unwrap());
    head(&mut s).unwrap();
    let mut down = vec![0; size];
    s.read_exact(&mut down).unwrap();
    assert!(down == sent, "download differs");
}

#[test]
fn websockets_pass_through() {
    let (at, hits) = site();
    let g = gate(at, "mode = \"protect\"\n");
    let mut s = open(g.at, "GET /ws HTTP/1.1\r\nHost: a\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: k\r\n\r\n");
    let mut h = wait_for(&hits);
    assert_eq!(h.header("upgrade"), ["websocket"]);
    h.reply("HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\r\n");
    let answer = head(&mut s).unwrap();
    assert!(answer.starts_with("HTTP/1.1 101") && answer.to_lowercase().contains("upgrade: websocket"), "{answer}");
    s.get_mut().write_all(b"ping").unwrap();
    let mut b = [0; 4];
    h.stream.read_exact(&mut b).unwrap();
    assert_eq!(&b, b"ping");
    h.reply("pong");
    s.read_exact(&mut b).unwrap();
    assert_eq!(&b, b"pong");
}

#[test]
fn when_a_visitor_leaves_the_site_can_stop() {
    let (at, hits) = site();
    let g = gate(at, "");
    let s = open(g.at, &get("/slow", ""));
    let mut h = wait_for(&hits);
    drop(s);
    h.stream.get_ref().set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut b = [0; 1];
    // End of the connection, or a reset. A timeout would mean the proxy still waits.
    match h.stream.read(&mut b) {
        Ok(0) => {}
        Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset || e.kind() == std::io::ErrorKind::ConnectionAborted => {}
        other => panic!("still connected: {other:?}"),
    }
}

#[test]
fn a_site_that_is_down_gets_a_page_not_a_hang() {
    let g = gate(free_port(), "");
    let (h, body) = ask(g.at, &get("/", ""));
    assert!(h.starts_with("HTTP/1.1 502"), "{h}");
    assert!(body.contains("not answering"));
}

#[test]
fn requests_that_make_no_sense_are_turned_away() {
    let g = gate(simple_site(0, OK), "hosts = [\"site.example\"]\n");
    assert!(ask(g.at, &get("/", "")).0.starts_with("HTTP/1.1 200"));
    assert!(ask(g.at, "GET / HTTP/1.1\r\nHost: other.example\r\nConnection: close\r\n\r\n").0.starts_with("HTTP/1.1 421"));
    assert!(ask(g.at, "GET / HTTP/1.1\r\nConnection: close\r\n\r\n").0.starts_with("HTTP/1.1 400"));
    // Two lengths are how requests are smuggled past proxies.
    let smuggled = "POST / HTTP/1.1\r\nHost: site.example\r\nContent-Length: 5\r\nContent-Length: 6\r\nConnection: close\r\n\r\nhello";
    assert!(ask(g.at, smuggled).0.starts_with("HTTP/1.1 400"));
}

/// Floods the gate until it makes people wait, and returns one such answer.
fn under_siege(g: &Gate) -> (String, String) {
    let flood: Vec<_> = (0..90)
        .map(|i| {
            let at = g.at;
            thread::spawn(move || {
                ask(at, &get(&format!("/r/commit/{:016x}", 0xabc_0000_0000_u64 + i), &format!("X-Forwarded-For: 198.51.{}.{}\r\n", i, i + 1)))
            })
        })
        .collect();
    let answers: Vec<_> = flood.into_iter().map(|t| t.join().unwrap()).collect();
    answers.into_iter().find(|a| a.0.starts_with("HTTP/1.1 503")).expect("someone had to wait")
}

#[test]
fn a_person_waits_on_a_page_and_then_gets_in() {
    let g = gate(simple_site(150, OK), "mode = \"protect\"\ncapacity = 1\n");
    let (h, body) = under_siege(&g);
    let lower = h.to_lowercase();
    assert!(lower.contains("retry-after:") && lower.contains("no-store") && body.contains("http-equiv=\"refresh\""), "{h}");
    let me = "X-Forwarded-For: 192.0.2.44\r\n";
    let (h, _) = ask(g.at, &get("/r/commit/feedbeef00000001", me));
    let cookie =
        |h: &str| h.lines().find_map(|l| l.to_lowercase().starts_with("set-cookie: wicket=").then(|| l[12..].split(';').next().unwrap().to_owned()));
    if h.starts_with("HTTP/1.1 503") {
        let ticket = cookie(&h).expect("a ticket");
        assert!(h.contains("HttpOnly") && h.contains("SameSite=Lax"), "{h}");
        thread::sleep(Duration::from_millis(5200));
        let (h, body) = ask(g.at, &get("/r/commit/feedbeef00000001", &format!("{me}Cookie: {ticket}\r\n")));
        assert!(h.starts_with("HTTP/1.1 200") && body == "hi", "{h}");
        assert!(cookie(&h).is_some(), "a pass for next time");
    }
    // Programs get a status they understand instead of a page.
    let feed = "GET /r/commit/feedbeef00000002 HTTP/1.1\r\nHost: a\r\nUser-Agent: feed\r\nAccept: */*\r\nConnection: close\r\n\r\n";
    let (h, _) = ask(g.at, feed);
    assert!(h.starts_with("HTTP/1.1 200") || h.starts_with("HTTP/1.1 429"), "{h}");
}

#[test]
fn observing_never_holds_anyone_back() {
    let g = gate(simple_site(60, OK), "capacity = 1\n");
    let flood: Vec<_> = (0..60)
        .map(|i| {
            let at = g.at;
            thread::spawn(move || ask(at, &get(&format!("/r/commit/{i:016x}abc1"), &format!("X-Forwarded-For: 198.51.{i}.1\r\n"))).0)
        })
        .collect();
    for t in flood {
        let h = t.join().unwrap();
        assert!(h.starts_with("HTTP/1.1 200") && !h.to_lowercase().contains("wicket="), "{h}");
    }
}

#[test]
fn the_dashboard_and_metrics_answer_locally_only() {
    let g = gate(simple_site(0, OK), "");
    for _ in 0..3 {
        ask(g.at, &get("/page", ""));
    }
    let (h, body) = ask(g.dashboard, "GET /api/state HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    assert!(h.starts_with("HTTP/1.1 200"), "{h}");
    assert!(body.contains("\"mode\":\"observe\"") && body.contains("/page"), "{body}");
    let (_, m) = ask(g.dashboard, "GET /metrics HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    assert!(m.contains("wicketgate_requests_total{lane=\"stranger\",verdict=\"admit\"} 3"), "{m}");
    let (h, _) = ask(g.dashboard, "GET /api/state HTTP/1.1\r\nHost: evil.example\r\nConnection: close\r\n\r\n");
    assert!(h.starts_with("HTTP/1.1 421"), "{h}");
}

#[test]
fn decoys_wait_for_confirmation_catch_reuse_and_report_leaks() {
    let backend = path_site(|path| match path {
        "/.env" => (404, "text/plain", ""),
        "/.git/config" => (200, "text/plain", "a real leak"),
        _ => (200, "text/html", "hi"),
    });
    let g = gate(backend, "decoys = true\nmode = \"protect\"\n");
    // The patrol takes a moment to confirm each bait path against the real site.
    let start = Instant::now();
    let decoyed = loop {
        let (_, body) = ask(g.at, &get("/.env", ""));
        if body.contains("wk_") {
            break body;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "never confirmed safe to decoy: {body}");
        thread::sleep(Duration::from_millis(100));
    };
    assert!(decoyed.contains("DB_PASSWORD=wk_"), "{decoyed}");
    // A path where the real site answers for real is never decoyed.
    let (h, body) = ask(g.at, &get("/.git/config", ""));
    assert!(h.starts_with("HTTP/1.1 200") && body == "a real leak", "{h} {body}");
    // The bait found in the decoy, tried anywhere else, is caught.
    let stolen = decoyed.lines().find(|l| l.starts_with("DB_PASSWORD=")).unwrap().trim_start_matches("DB_PASSWORD=").to_owned();
    let (h, body) = ask(g.at, &get("/", &format!("Authorization: Bearer {stolen}\r\n")));
    assert!(h.starts_with("HTTP/1.1 403") && body.contains("planted secret"), "{h} {body}");
    // A real credential is never mistaken for bait.
    let (h, _) = ask(g.at, &get("/", "Authorization: Bearer sk_live_somethingelse\r\n"));
    assert!(h.starts_with("HTTP/1.1 200"), "{h}");
    // Both show up on the dashboard.
    let start = Instant::now();
    loop {
        let (_, state) = ask(g.dashboard, "GET /api/state HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
        if state.contains(".git/config") {
            assert!(state.contains("\"caught\":1"), "{state}");
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "leak never reported");
        thread::sleep(Duration::from_millis(100));
    }
    let (_, m) = ask(g.dashboard, "GET /metrics HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n");
    assert!(m.contains("wicketgate_decoy_served_total{kind=\"secret\"}"), "{m}");
    assert!(m.contains("wicketgate_decoy_caught_total 1"), "{m}");
    assert!(m.contains(r#"wicketgate_decoy_leak{path="/.git/config",status="200"} 1"#), "{m}");
}

#[test]
fn a_cacheable_answer_is_served_without_asking_the_site_again() {
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let (at, incoming) = site();
    let counted = hits.clone();
    thread::spawn(move || {
        for mut h in incoming {
            counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let path = h.head.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/").to_owned();
            let (body, cc) = match path.as_str() {
                "/page" => ("cached page", "Cache-Control: public, max-age=60\r\n"),
                "/zipped" => ("cached page", "Cache-Control: public, max-age=60\r\nContent-Encoding: gzip\r\n"),
                _ => ("private", ""),
            };
            h.reply(&format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n{cc}Connection: close\r\n\r\n{body}", body.len()));
        }
    });
    let g = gate(at, "");
    for _ in 0..3 {
        let (_, body) = ask(g.at, &get("/page", ""));
        assert_eq!(body, "cached page");
    }
    assert_eq!(hits.load(std::sync::atomic::Ordering::Relaxed), 1, "only the first request reached the real site");
    // A request carrying a cookie is never served from, or allowed to populate, the cache.
    ask(g.at, &get("/page", "Cookie: a=1\r\n"));
    assert_eq!(hits.load(std::sync::atomic::Ordering::Relaxed), 2);
    // A path the site did not mark cacheable is asked every time.
    ask(g.at, &get("/other", ""));
    ask(g.at, &get("/other", ""));
    assert_eq!(hits.load(std::sync::atomic::Ordering::Relaxed), 4);
    // A Range request is never answered from, or allowed to populate, the cache: it asks for a
    // slice, not the whole page this cache holds.
    ask(g.at, &get("/page", "Range: bytes=0-4\r\n"));
    assert_eq!(hits.load(std::sync::atomic::Ordering::Relaxed), 5);
    // A response the origin already compressed is never cached, so the next visitor's own
    // Accept-Encoding is never silently ignored.
    ask(g.at, &get("/zipped", ""));
    ask(g.at, &get("/zipped", ""));
    assert_eq!(hits.load(std::sync::atomic::Ordering::Relaxed), 7, "both reached the site: neither was served from a cache");
    let (_, state) = ask(g.dashboard, "GET /api/state HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    // "entries" and "stale_hits" are unique to the cache's own stats, unlike "hits" (the cost
    // table has its own, unrelated, per-shape count).
    assert!(state.contains("\"entries\":1") && state.contains("\"stale_hits\":0"), "{state}");
}

#[test]
fn the_waf_refuses_an_attack_shaped_request_only_in_protect_mode() {
    let g = gate(simple_site(0, OK), "mode = \"protect\"\n");
    let (h, body) = ask(g.at, &get("/files/../../etc/passwd", ""));
    assert!(h.starts_with("HTTP/1.1 403") && body.contains("path traversal"), "{h} {body}");
    let (h, _) = ask(g.at, &get("/x?id=1%20UNION%20SELECT%20user%2Cpass%20FROM%20users", ""));
    assert!(h.starts_with("HTTP/1.1 403"), "{h}");
    // An ordinary request is unaffected.
    let (h, _) = ask(g.at, &get("/blog/my-trip", ""));
    assert!(h.starts_with("HTTP/1.1 200"), "{h}");

    let observing = gate(simple_site(0, OK), "");
    let (h, _) = ask(observing.at, &get("/files/../../etc/passwd", ""));
    assert!(h.starts_with("HTTP/1.1 200"), "observe mode never blocks: {h}");
    let (_, state) = ask(observing.dashboard, "GET /api/state HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    assert!(state.contains("Blocked request"), "still recorded: {state}");

    let off = gate(simple_site(0, OK), "mode = \"protect\"\nwaf = false\n");
    let (h, _) = ask(off.at, &get("/files/../../etc/passwd", ""));
    assert!(h.starts_with("HTTP/1.1 200"), "waf = false turns it off entirely: {h}");
}

#[test]
fn the_waiting_pages_hidden_link_is_a_trap_the_real_site_never_sees() {
    let hits = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
    let counted = hits.clone();
    let backend = path_site(move |_| {
        counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // Hold the one capacity slot long enough that the flood below reliably piles up behind it
        // and someone is turned away — an instant reply makes the 503 a race that a slow CI runner
        // loses, the same slow-page shape `simple_site(150, …)` uses for the other siege tests.
        thread::sleep(Duration::from_millis(150));
        (200, "text/html", "hi")
    });
    let g = gate(backend, "mode = \"protect\"\ncapacity = 1\ndecoys = true\n");
    let (_, body) = under_siege(&g);
    let before = hits.load(std::sync::atomic::Ordering::Relaxed);
    let href = body.split("href=\"").nth(1).and_then(|r| r.split('"').next()).expect("a hidden link on the waiting page");
    assert!(href.starts_with("/t-"), "{href}");
    let (h, trap_body) = ask(g.at, &get(href, ""));
    assert!(h.starts_with("HTTP/1.1 200") && trap_body.contains("robots.txt"), "{h} {trap_body}");
    assert_eq!(hits.load(std::sync::atomic::Ordering::Relaxed), before, "the real site was never asked");
    // Off entirely without decoys.
    let plain = gate(simple_site(150, OK), "mode = \"protect\"\ncapacity = 1\n");
    let (_, plain_body) = under_siege(&plain);
    assert!(!plain_body.contains("href="), "no hidden link when decoys are off");
}

#[test]
fn commands_explain_themselves() {
    let run = |args: &[&str]| {
        let o = Command::new(env!("CARGO_BIN_EXE_wicketgate")).args(args).output().unwrap();
        (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr))
    };
    let (ok, text) = run(&["run", "--to", "ftp://x"]);
    assert!(!ok && text.contains("must look like http://127.0.0.1:3000"), "{text}");
    let file = std::env::temp_dir().join(format!("wicketgate-init-{}.toml", std::process::id()));
    let name = file.to_str().unwrap();
    assert!(run(&["init", name]).0);
    let (ok, text) = run(&["init", name]);
    assert!(!ok && text.contains("cannot create"), "never overwrites: {text}");
    let log = std::env::temp_dir().join(format!("wicketgate-log-{}.log", std::process::id()));
    std::fs::write(&log, "203.0.113.9 - - [23/Dec/2026:15:28:01 +0530] \"GET /a HTTP/1.1\" 200 5 \"-\" \"GPTBot\" 0.4\n").unwrap();
    let (ok, text) = run(&["replay", log.to_str().unwrap()]);
    assert!(ok && text.contains("GPTBot"), "{text}");
    let _ = (std::fs::remove_file(file), std::fs::remove_file(log));
}
