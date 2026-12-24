//! A small site, a crawler swarm and a few people, all on this computer.
//!
//! The site can work on two pages at a time. The swarm asks for expensive pages, each time
//! from a new address with an ordinary browser's name, which is what makes real ones hard to
//! stop. The people read, click and give up when a page takes too long.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use http_body_util::{BodyExt, Empty};
use hyper::body::Bytes;
use hyper::header::{ACCEPT, CONTENT_TYPE, COOKIE, HOST, RETRY_AFTER, SET_COOKIE, USER_AGENT};
use hyper::{Request, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Mutex, Semaphore, watch};

use crate::config::{Config, Mode};
use crate::engine::Engine;
use crate::proxy::respond;
use crate::serve;

const CORES: usize = 2;
const PEOPLE: usize = 8;
/// Requests a second from the swarm: about three times what the site can answer.
const SWARM_PER_S: f64 = 12.0;
/// Every sixth crawler keeps cookies and comes back when told to.
const PATIENT_ONE_IN: u64 = 6;
/// People give up after this long, crawlers a little sooner.
const PATIENCE: Duration = Duration::from_secs(15);

const BROWSERS: [&str; 4] = [
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36",
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/19.1 Safari/605.1.15",
    "Mozilla/5.0 (X11; Linux x86_64; rv:146.0) Gecko/20100101 Firefox/146.0",
    "Mozilla/5.0 (Linux; Android 16; Pixel 10) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Mobile Safari/537.36",
];

/// Small deterministic generator, so every run tells the same story.
struct Dice(AtomicU64);

impl Dice {
    fn next(&self) -> u64 {
        let mut z = self.0.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed).wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&self, n: u64) -> u64 {
        self.next() % n
    }
    fn address(&self) -> String {
        format!("{}.{}.{}.{}", 11 + self.below(180), self.below(256), self.below(256), 1 + self.below(254))
    }
    fn repo(&self) -> String {
        const OWNERS: [&str; 6] = ["ada", "grace", "linus", "margaret", "dennis", "barbara"];
        const REPOS: [&str; 7] = ["compiler", "kernel", "atlas", "weather", "notes", "tiny-http", "orbit"];
        format!("/{}/{}", OWNERS[self.below(6) as usize], REPOS[self.below(7) as usize])
    }
    fn heavy(&self) -> String {
        let (repo, hash) = (self.repo(), format!("{:016x}{:016x}", self.next(), self.next()));
        match self.below(20) {
            0..=11 => format!("{repo}/commit/{hash}"),
            12..=16 => format!("{repo}/blame/{hash}/src/main.rs"),
            _ => format!("{repo}/archive/{hash}.tar.gz"),
        }
    }
    fn light(&self) -> String {
        match self.below(10) {
            0..=2 => "/".into(),
            3..=7 => self.repo(),
            _ => format!("{}/commit/{:016x}{:016x}", self.repo(), self.next(), self.next()),
        }
    }
}

fn cost_of(path: &str) -> u64 {
    if path.starts_with("/assets/") {
        0
    } else if path.contains("/archive/") {
        1500
    } else if path.contains("/blame/") {
        500
    } else if path.contains("/commit/") {
        350
    } else if path == "/" {
        25
    } else {
        60
    }
}

/// Counts the time a worker is taken, also when the visitor leaves halfway through.
struct Work(Instant, Arc<AtomicU64>);

impl Drop for Work {
    fn drop(&mut self) {
        self.1.fetch_add(self.0.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
}

async fn origin(listener: TcpListener, busy_ms: Arc<AtomicU64>, stop: watch::Receiver<bool>) {
    let cores = Arc::new(Semaphore::new(CORES));
    serve::listen(listener, stop, move |req, _| {
        let (cores, busy_ms) = (cores.clone(), busy_ms.clone());
        async move {
            let ms = cost_of(req.uri().path());
            if ms > 0 {
                let _core = cores.acquire().await;
                let _work = Work(Instant::now(), busy_ms);
                tokio::time::sleep(Duration::from_millis(ms)).await;
            }
            Ok(respond(StatusCode::OK, "text/html; charset=utf-8", "<!doctype html><title>Demo</title><p>A page."))
        }
    })
    .await;
}

struct HangUp<T>(tokio::task::JoinHandle<T>);

impl<T> Drop for HangUp<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Reply {
    status: StatusCode,
    cookie: Option<String>,
    retry_s: u64,
    html: bool,
}

/// One request on its own connection, which closes when the visitor gives up.
async fn fetch(at: SocketAddr, path: &str, ip: &str, agent: &str, cookie: Option<&str>, limit: Duration) -> Option<Reply> {
    let mut req = Request::get(path)
        .header(HOST, "demo.example")
        .header(USER_AGENT, agent)
        .header("x-forwarded-for", ip)
        .header(ACCEPT, if path.starts_with("/assets/") { "*/*" } else { "text/html,*/*;q=0.8" });
    if let Some(c) = cookie {
        req = req.header(COOKIE, c);
    }
    let req = req.body(Empty::<Bytes>::new()).ok()?;
    tokio::time::timeout(limit, async {
        let stream = TcpStream::connect(at).await.ok()?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await.ok()?;
        let _hang_up = HangUp(tokio::spawn(conn));
        let res = sender.send_request(req).await.ok()?;
        let read = |n| res.headers().get(n).and_then(|v: &hyper::header::HeaderValue| v.to_str().ok());
        let reply = Reply {
            status: res.status(),
            cookie: read(SET_COOKIE).and_then(|c| c.split(';').next()).map(String::from),
            retry_s: read(RETRY_AFTER).and_then(|s| s.parse().ok()).unwrap_or(0),
            html: read(CONTENT_TYPE).is_some_and(|c| c.starts_with("text/html")),
        };
        res.into_body().collect().await.ok()?;
        Some(reply)
    })
    .await
    .ok()?
}

#[derive(Default)]
struct Tally {
    /// Seconds from click to page, waiting included.
    pages: Mutex<Vec<f64>>,
    gave_up: AtomicU64,
    waited: AtomicU64,
    bot_asked: AtomicU64,
    bot_got: AtomicU64,
}

struct World {
    at: SocketAddr,
    dice: Dice,
    running: AtomicBool,
    tally: Tally,
}

/// Opens a page like a browser: waits when told to, keeps the cookie, gives up eventually.
async fn open(w: &World, path: &str, ip: &str, agent: &str, cookie: &mut Option<String>, patience: Duration) -> bool {
    let start = Instant::now();
    loop {
        let Some(left) = patience.checked_sub(start.elapsed()) else { return false };
        let Some(r) = fetch(w.at, path, ip, agent, cookie.as_deref(), left).await else { return false };
        *cookie = r.cookie.or(cookie.take());
        if r.status == StatusCode::OK {
            return true;
        }
        if r.status != StatusCode::SERVICE_UNAVAILABLE || !r.html {
            return false;
        }
        tokio::time::sleep(Duration::from_secs(r.retry_s.max(1)).min(patience.saturating_sub(start.elapsed()))).await;
    }
}

async fn person(w: Arc<World>, n: usize) {
    tokio::time::sleep(Duration::from_millis(400 * n as u64)).await;
    while w.running.load(Ordering::Relaxed) {
        // Someone new, who reads a handful of pages and leaves.
        let (ip, agent, mut cookie) = (w.dice.address(), BROWSERS[n % 4], None);
        for _ in 0..(3 + w.dice.below(4)) {
            if !w.running.load(Ordering::Relaxed) {
                return;
            }
            let (path, start) = (w.dice.light(), Instant::now());
            let first = fetch(w.at, &path, &ip, agent, cookie.as_deref(), PATIENCE).await;
            let ok = match first {
                Some(r) if r.status == StatusCode::OK => {
                    cookie = r.cookie.or(cookie);
                    true
                }
                Some(r) => {
                    w.tally.waited.fetch_add(1, Ordering::Relaxed);
                    cookie = r.cookie.or(cookie);
                    tokio::time::sleep(Duration::from_secs(r.retry_s)).await;
                    open(&w, &path, &ip, agent, &mut cookie, PATIENCE.saturating_sub(start.elapsed())).await
                }
                None => false,
            };
            if !w.running.load(Ordering::Relaxed) {
                return;
            }
            if ok {
                w.tally.pages.lock().await.push(start.elapsed().as_secs_f64());
                for a in ["/assets/site.css", "/assets/logo.svg"] {
                    fetch(w.at, a, &ip, agent, cookie.as_deref(), PATIENCE).await;
                }
            } else {
                w.tally.gave_up.fetch_add(1, Ordering::Relaxed);
            }
            tokio::time::sleep(Duration::from_millis(1000 + w.dice.below(2000))).await;
        }
    }
}

async fn swarm(w: Arc<World>) {
    let mut tick = tokio::time::interval(Duration::from_secs_f64(1.0 / SWARM_PER_S));
    while w.running.load(Ordering::Relaxed) {
        tick.tick().await;
        let w = w.clone();
        tokio::spawn(async move {
            let (path, ip) = (w.dice.heavy(), w.dice.address());
            let agent = BROWSERS[w.dice.below(4) as usize];
            w.tally.bot_asked.fetch_add(1, Ordering::Relaxed);
            let limit = Duration::from_secs(10);
            let got = if w.dice.below(PATIENT_ONE_IN) == 0 {
                open(&w, &path, &ip, agent, &mut None, limit).await
            } else {
                fetch(w.at, &path, &ip, agent, None, limit).await.is_some_and(|r| r.status == StatusCode::OK)
            };
            if got && w.running.load(Ordering::Relaxed) {
                w.tally.bot_got.fetch_add(1, Ordering::Relaxed);
            }
        });
    }
}

/// Bots that give their name: two real ones, one that anybody could claim to be, and a liar.
async fn named_bots(w: Arc<World>) {
    let mut tick = tokio::time::interval(Duration::from_millis(600));
    let mut turn = 0;
    while w.running.load(Ordering::Relaxed) {
        tick.tick().await;
        let (agent, ip) = match turn % 4 {
            0 => ("Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)", "66.249.64.9".to_owned()),
            1 => ("meta-externalagent/1.1 (+https://developers.facebook.com/docs/sharing/webmasters/crawler)", w.dice.address()),
            2 => {
                ("Mozilla/5.0 AppleWebKit/537.36 (KHTML, like Gecko; compatible; GPTBot/1.3; +https://openai.com/gptbot)", "132.196.86.20".to_owned())
            }
            _ => ("Mozilla/5.0 (compatible; Googlebot/2.1; +http://www.google.com/bot.html)", w.dice.address()),
        };
        turn += 1;
        let (w, path) = (w.clone(), w.dice.light());
        tokio::spawn(async move { fetch(w.at, &path, &ip, agent, None, Duration::from_secs(10)).await });
    }
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct Outcome {
    pub typical_s: f64,
    /// One page in twenty is slower than this.
    pub slow_s: f64,
    pub pages: usize,
    pub gave_up: u64,
    pub waited: u64,
    pub bot_asked: u64,
    pub bot_got: u64,
    pub origin_busy: f64,
}

async fn phase(at: SocketAddr, seconds: u64, seed: u64, busy_ms: &AtomicU64) -> Outcome {
    let w = Arc::new(World { at, dice: Dice(AtomicU64::new(seed)), running: AtomicBool::new(true), tally: Tally::default() });
    let before = busy_ms.load(Ordering::Relaxed);
    let mut tasks = vec![tokio::spawn(swarm(w.clone())), tokio::spawn(named_bots(w.clone()))];
    // The swarm arrives first.
    tokio::time::sleep(Duration::from_secs(2)).await;
    tasks.extend((0..PEOPLE).map(|n| tokio::spawn(person(w.clone(), n))));
    tokio::time::sleep(Duration::from_secs(seconds.saturating_sub(2))).await;
    let busy = busy_ms.load(Ordering::Relaxed) - before;
    w.running.store(false, Ordering::Relaxed);
    for t in tasks {
        t.abort();
    }
    let mut pages = w.tally.pages.lock().await.clone();
    pages.sort_by(f64::total_cmp);
    let at_share = |q: f64| pages.get(((pages.len() as f64 * q) as usize).min(pages.len().saturating_sub(1))).copied().unwrap_or(f64::NAN);
    let read = |a: &AtomicU64| a.load(Ordering::Relaxed);
    Outcome {
        typical_s: at_share(0.5),
        slow_s: at_share(0.95),
        pages: pages.len(),
        gave_up: read(&w.tally.gave_up),
        waited: read(&w.tally.waited),
        bot_asked: read(&w.tally.bot_asked),
        bot_got: read(&w.tally.bot_got),
        origin_busy: busy as f64 / (seconds as f64 * 1000.0 * CORES as f64),
    }
}

/// Runs both halves and returns what the visitors saw without and with the gate.
pub async fn run(seconds: u64, dashboard: Option<SocketAddr>, seed: u64, talk: bool) -> Result<(Outcome, Outcome), String> {
    let local = |l: &TcpListener| l.local_addr().map_err(|e| e.to_string());
    let any: SocketAddr = ([127, 0, 0, 1], 0).into();
    let (stop, stopped) = watch::channel(false);
    let site = crate::bind(any).await?;
    let config = Config {
        upstream: format!("http://{}", local(&site)?),
        capacity: CORES as f64,
        fetch_lists: false,
        signed_agents: Vec::new(),
        // The decoy patrol would otherwise probe the simulated site in the background.
        decoys: false,
        ..Config::default()
    };
    let busy_ms = Arc::new(AtomicU64::new(0));
    tokio::spawn(origin(site, busy_ms.clone(), stopped.clone()));
    let mut key = [0; 32];
    getrandom::fill(&mut key).map_err(|e| e.to_string())?;
    let engine = Arc::new(Engine::new(config, key));
    // Stand-ins for the published lists, so the demo needs no internet.
    for feed in crate::bots::Directory::feeds() {
        engine.load_ranges(feed, br#"{"prefixes":[{"ipv4Prefix":"66.249.64.0/27"},{"ipv4Prefix":"132.196.86.0/24"}]}"#)?;
    }
    let front = crate::bind(any).await?;
    let at = local(&front)?;
    tokio::spawn(serve::proxy(front, engine.clone(), stopped.clone()));
    if let Some(a) = dashboard {
        tokio::spawn(serve::dashboard(crate::bind(a).await?, engine.clone(), stopped.clone()));
        if talk {
            println!("  watch it live at http://{a}\n");
        }
    }
    if talk {
        println!("  {seconds} s without the gate…");
    }
    let without = phase(at, seconds, seed, &busy_ms).await;
    // Both halves start with a quiet site: the last crawlers of the first give up after ten seconds.
    if talk {
        println!("  letting the site recover…");
    }
    tokio::time::sleep(Duration::from_secs(11)).await;
    engine.set_mode(Mode::Protect);
    if talk {
        println!("  {seconds} s with it…");
    }
    let with = phase(at, seconds, seed, &busy_ms).await;
    let _ = stop.send(true);
    Ok((without, with))
}

pub fn describe(a: &Outcome, b: &Outcome) -> String {
    let secs = |s: f64| {
        if s.is_nan() {
            "never".into()
        } else if s < 1.0 {
            format!("{:.0} ms", s * 1000.0)
        } else {
            format!("{s:.1} s")
        }
    };
    let rate = |n: u64, all: u64| if all == 0 { "–".into() } else { format!("{:.0}%", 100.0 * n as f64 / all as f64) };
    let rows = [
        ("People: a typical page takes", secs(a.typical_s), secs(b.typical_s)),
        ("People: one page in twenty is slower than", secs(a.slow_s), secs(b.slow_s)),
        ("People: gave up on a page", rate(a.gave_up, a.gave_up + a.pages as u64), rate(b.gave_up, b.gave_up + b.pages as u64)),
        ("People: pages opened", a.pages.to_string(), b.pages.to_string()),
        ("People: saw the waiting page", rate(a.waited, a.gave_up + a.pages as u64), rate(b.waited, b.gave_up + b.pages as u64)),
        ("Crawlers: requests that got a page", rate(a.bot_got, a.bot_asked), rate(b.bot_got, b.bot_asked)),
        ("The site: kept busy", format!("{:.0}%", a.origin_busy * 100.0), format!("{:.0}%", b.origin_busy * 100.0)),
    ];
    let mut out = format!("\n  {:<44}{:>12}{:>12}\n", "", "without", "with");
    for (label, x, y) in rows {
        out.push_str(&format!("  {label:<44}{x:>12}{y:>12}\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The whole program over real connections. Takes half a minute.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn people_get_their_site_back() {
        let (without, with) = run(14, None, 7, false).await.unwrap();
        println!("{}", describe(&without, &with));
        // Counts, not clocks: throughput and give-ups are what the gate restores, and they do not
        // depend on how fast or loaded the machine running this real-time simulation is. People
        // open at least twice the pages and almost nobody gives up. The typical page time is held
        // to a generous lower-bound speed-up only — the real, larger improvement is in the table
        // describe() prints — because a loaded runner inflates both halves together and makes a
        // tight ratio (or any absolute wall-clock number) flaky.
        assert!(with.pages > without.pages * 2, "{without:?} {with:?}");
        assert!(with.gave_up * 20 <= with.pages as u64, "{with:?}");
        assert!(with.typical_s * 1.5 < without.typical_s || without.typical_s.is_nan(), "{without:?} {with:?}");
    }
}
