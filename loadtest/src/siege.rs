//! The traffic: real browsers and a residential-proxy crawler swarm, each on its own TCP
//! connection to the gate, with a spoofed `X-Forwarded-For` so the gate sees a different address
//! every time (loopback is a trusted proxy by default, so it reads that header). The point is to
//! look, to the gate, exactly like the incidents the README cites: a new address per request,
//! an ordinary browser name, aimed at the expensive pages.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use http_body_util::{BodyExt, Empty};
use hyper::body::Bytes;
use hyper::header::{ACCEPT, CONTENT_TYPE, COOKIE, HOST, RETRY_AFTER, SET_COOKIE, USER_AGENT};
use hyper::{Request, StatusCode};
use hyper_util::rt::TokioIo;
use serde::Serialize;
use tokio::net::TcpStream;
use tokio::sync::Mutex;

const BROWSERS: [&str; 4] = [
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36",
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/19.1 Safari/605.1.15",
    "Mozilla/5.0 (X11; Linux x86_64; rv:146.0) Gecko/20100101 Firefox/146.0",
    "Mozilla/5.0 (Linux; Android 16; Pixel 10) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Mobile Safari/537.36",
];

/// A small deterministic generator, so a run is repeatable from its seed.
pub struct Dice(AtomicU64);

impl Dice {
    pub fn new(seed: u64) -> Self {
        Self(AtomicU64::new(seed))
    }
    fn next(&self) -> u64 {
        let mut z = self.0.fetch_add(0x9E37_79B9_7F4A_7C15, Ordering::Relaxed).wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&self, n: u64) -> u64 {
        self.next() % n
    }
    /// A residential-looking address, a new one almost every time.
    fn address(&self) -> String {
        format!("{}.{}.{}.{}", 11 + self.below(180), self.below(256), self.below(256), 1 + self.below(254))
    }
    fn repo(&self) -> String {
        const OWNERS: [&str; 6] = ["ada", "grace", "linus", "margaret", "dennis", "barbara"];
        const REPOS: [&str; 7] = ["compiler", "kernel", "atlas", "weather", "notes", "tiny-http", "orbit"];
        format!("/{}/{}", OWNERS[self.below(6) as usize], REPOS[self.below(7) as usize])
    }
    /// The expensive pages a crawler walks: commits, blame, archives.
    fn heavy(&self) -> String {
        let (repo, hash) = (self.repo(), format!("{:016x}{:016x}", self.next(), self.next()));
        match self.below(20) {
            0..=11 => format!("{repo}/commit/{hash}"),
            12..=16 => format!("{repo}/blame/{hash}/src/main.rs"),
            _ => format!("{repo}/archive/{hash}.tar.gz"),
        }
    }
    /// What a person clicks through: mostly the front page, a repo, the odd commit.
    fn light(&self) -> String {
        match self.below(10) {
            0..=2 => "/".into(),
            3..=7 => self.repo(),
            _ => format!("{}/commit/{:016x}{:016x}", self.repo(), self.next(), self.next()),
        }
    }
}

struct Reply {
    status: StatusCode,
    cookie: Option<String>,
    retry_s: u64,
    html: bool,
}

/// One request on its own connection, which closes when the caller gives up.
async fn fetch(at: SocketAddr, path: &str, ip: &str, agent: &str, cookie: Option<&str>, limit: Duration) -> Option<Reply> {
    let mut req = Request::get(path)
        .header(HOST, "forge.example")
        .header(USER_AGENT, agent)
        .header("x-forwarded-for", ip)
        .header(ACCEPT, if path.starts_with("/assets/") { "*/*" } else { "text/html,*/*;q=0.8" });
    if let Some(c) = cookie {
        req = req.header(COOKIE, c);
    }
    let req = req.body(Empty::<Bytes>::new()).ok()?;
    tokio::time::timeout(limit, async {
        let stream = TcpStream::connect(at).await.ok()?;
        let _ = stream.set_nodelay(true);
        // Closed politely, a connection stays with the system for a while, and with some 26,000 of
        // them Windows stops every program for up to a second at a time. So they are reset.
        let _ = stream.set_zero_linger();
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await.ok()?;
        let guard = tokio::spawn(conn);
        let res = sender.send_request(req).await.ok()?;
        let read = |n| res.headers().get(n).and_then(|v: &hyper::header::HeaderValue| v.to_str().ok());
        let reply = Reply {
            status: res.status(),
            cookie: read(SET_COOKIE).and_then(|c| c.split(';').next()).map(String::from),
            retry_s: read(RETRY_AFTER).and_then(|s| s.parse().ok()).unwrap_or(0),
            html: read(CONTENT_TYPE).is_some_and(|c| c.starts_with("text/html")),
        };
        res.into_body().collect().await.ok()?;
        guard.abort();
        Some(reply)
    })
    .await
    .ok()?
}

#[derive(Default)]
struct Tally {
    /// Seconds from click to full page, waiting included.
    page_s: Mutex<Vec<f64>>,
    gave_up: AtomicU64,
    waited: AtomicU64,
    bot_asked: AtomicU64,
    bot_got: AtomicU64,
}

pub struct World {
    at: SocketAddr,
    dice: Dice,
    running: AtomicBool,
    tally: Tally,
    patience: Duration,
    patient_one_in: u64,
}

/// How a person browses: waits when told to, keeps the cookie, gives up eventually.
async fn open_page(w: &World, path: &str, ip: &str, agent: &str, cookie: &mut Option<String>) -> (bool, bool) {
    let start = Instant::now();
    let mut ever_waited = false;
    loop {
        let Some(left) = w.patience.checked_sub(start.elapsed()) else { return (false, ever_waited) };
        let Some(r) = fetch(w.at, path, ip, agent, cookie.as_deref(), left).await else { return (false, ever_waited) };
        *cookie = r.cookie.or(cookie.take());
        if r.status == StatusCode::OK {
            return (true, ever_waited);
        }
        if r.status != StatusCode::SERVICE_UNAVAILABLE || !r.html {
            return (false, ever_waited);
        }
        ever_waited = true;
        let nap = Duration::from_secs(r.retry_s.max(1)).min(w.patience.saturating_sub(start.elapsed()));
        tokio::time::sleep(nap).await;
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
            let (ok, waited) = open_page(&w, &path, &ip, agent, &mut cookie).await;
            if !w.running.load(Ordering::Relaxed) {
                return;
            }
            if waited {
                w.tally.waited.fetch_add(1, Ordering::Relaxed);
            }
            if ok {
                w.tally.page_s.lock().await.push(start.elapsed().as_secs_f64());
                // A page pulls its stylesheet and logo.
                for a in ["/assets/site.css", "/assets/logo.svg"] {
                    fetch(w.at, a, &ip, agent, cookie.as_deref(), w.patience).await;
                }
            } else {
                w.tally.gave_up.fetch_add(1, Ordering::Relaxed);
            }
            tokio::time::sleep(Duration::from_millis(1000 + w.dice.below(2000))).await;
        }
    }
}

async fn swarm(w: Arc<World>, per_s: f64) {
    let mut tick = tokio::time::interval(Duration::from_secs_f64(1.0 / per_s.max(0.001)));
    while w.running.load(Ordering::Relaxed) {
        tick.tick().await;
        let w = w.clone();
        tokio::spawn(async move {
            let (path, ip) = (w.dice.heavy(), w.dice.address());
            let agent = BROWSERS[w.dice.below(4) as usize];
            w.tally.bot_asked.fetch_add(1, Ordering::Relaxed);
            let limit = Duration::from_secs(10);
            // One in a few keeps cookies and waits its turn, like the crawlers that now run a
            // real browser; the rest fire and forget.
            let got = if w.dice.below(w.patient_one_in.max(1)) == 0 {
                open_page(&w, &path, &ip, agent, &mut None).await.0
            } else {
                fetch(w.at, &path, &ip, agent, None, limit).await.is_some_and(|r| r.status == StatusCode::OK)
            };
            if got && w.running.load(Ordering::Relaxed) {
                w.tally.bot_got.fetch_add(1, Ordering::Relaxed);
            }
        });
    }
}

#[derive(Clone, Copy)]
pub struct Load {
    pub people: usize,
    pub swarm_per_s: f64,
    pub patient_one_in: u64,
    pub seconds: u64,
    pub patience_s: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Client {
    pub pages: usize,
    pub gave_up: u64,
    /// Pages on which the person saw a waiting screen at least once.
    pub waited_pages: u64,
    pub gave_up_pct: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub max_ms: f64,
    pub bot_asked: u64,
    pub bot_got: u64,
    pub bot_got_pct: f64,
}

fn pct(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    let i = ((sorted.len() as f64 * q) as usize).min(sorted.len() - 1);
    sorted[i] * 1000.0
}

/// Runs the traffic against `at` for the load's duration and returns what the clients saw.
pub async fn run(at: SocketAddr, load: Load, seed: u64) -> Client {
    let w = Arc::new(World {
        at,
        dice: Dice::new(seed),
        running: AtomicBool::new(true),
        tally: Tally::default(),
        patience: Duration::from_secs(load.patience_s),
        patient_one_in: load.patient_one_in,
    });
    let mut tasks = vec![tokio::spawn(swarm(w.clone(), load.swarm_per_s))];
    // The swarm gets a head start, so the people walk into a site already under attack.
    tokio::time::sleep(Duration::from_secs(2)).await;
    tasks.extend((0..load.people).map(|n| tokio::spawn(person(w.clone(), n))));
    tokio::time::sleep(Duration::from_secs(load.seconds.saturating_sub(2))).await;
    w.running.store(false, Ordering::Relaxed);
    for t in &tasks {
        t.abort();
    }
    let mut pages = w.tally.page_s.lock().await.clone();
    pages.sort_by(f64::total_cmp);
    let read = |a: &AtomicU64| a.load(Ordering::Relaxed);
    let (gave_up, bot_asked, bot_got) = (read(&w.tally.gave_up), read(&w.tally.bot_asked), read(&w.tally.bot_got));
    let attempted = gave_up + pages.len() as u64;
    Client {
        pages: pages.len(),
        gave_up,
        waited_pages: read(&w.tally.waited),
        gave_up_pct: if attempted == 0 { 0.0 } else { 100.0 * gave_up as f64 / attempted as f64 },
        p50_ms: pct(&pages, 0.50),
        p95_ms: pct(&pages, 0.95),
        p99_ms: pct(&pages, 0.99),
        max_ms: pages.last().copied().unwrap_or(f64::NAN) * 1000.0,
        bot_asked,
        bot_got,
        bot_got_pct: if bot_asked == 0 { 0.0 } else { 100.0 * bot_got as f64 / bot_asked as f64 },
    }
}

/// Teaches the gate its page costs the way a real site does: calm traffic, one request at a time,
/// so the origin is never crowded and every sample is a real measurement. A fresh deployment gets
/// this for free in its first quiet minutes; the siege then begins against a gate that knows the
/// site, which is the honest steady state to measure.
pub async fn warm(at: SocketAddr, seconds: u64) {
    let dice = Dice::new(1);
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while Instant::now() < deadline {
        for path in ["/".to_string(), dice.repo(), dice.heavy(), dice.light()] {
            let _ = fetch(at, &path, &dice.address(), BROWSERS[0], None, Duration::from_secs(10)).await;
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }
}

/// What a flood of new addresses did.
#[derive(Default)]
pub struct Flood {
    /// Requests the gate answered, with a page or a waiting page.
    pub answered: u64,
    pub failed: u64,
    /// Different addresses among the answered ones.
    pub addresses: usize,
}

/// Sends as many requests as it can, each from a freshly made address, to watch the gate's own memory.
pub async fn flood(at: SocketAddr, seconds: u64, concurrency: usize) -> Flood {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let workers: Vec<_> = (0..concurrency)
        .map(|k| {
            tokio::spawn(async move {
                let (mut seen, mut answered, mut failed) = (HashSet::new(), 0, 0);
                let dice = Dice::new(0xC0FFEE ^ (k as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15));
                while Instant::now() < deadline {
                    let (path, ip) = (dice.heavy(), dice.address());
                    if fetch(at, &path, &ip, BROWSERS[0], None, Duration::from_secs(5)).await.is_some() {
                        answered += 1;
                        seen.insert(ip);
                    } else {
                        failed += 1;
                    }
                }
                (seen, answered, failed)
            })
        })
        .collect();
    let (mut all, mut flood) = (HashSet::new(), Flood::default());
    for w in workers {
        if let Ok((seen, answered, failed)) = w.await {
            all.extend(seen);
            flood.answered += answered;
            flood.failed += failed;
        }
    }
    flood.addresses = all.len();
    flood
}
