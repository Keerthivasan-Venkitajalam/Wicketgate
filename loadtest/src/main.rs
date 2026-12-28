//! A black-box siege for Wicketgate.
//!
//! It starts a realistic origin, then the *actual release binary* in front of it (or, with `--gate`,
//! an app with one of the other versions of the gate in it), then throws a residential-proxy crawler
//! swarm and a crowd of real browsers at it over real TCP — once with the gate observing (so it does
//! nothing) and once protecting — and reports what the people saw, what the crawlers got, and how much
//! memory the gate used under a flood of never-seen addresses.

mod origin;
mod siege;

use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use clap::Parser;
use http_body_util::{BodyExt, Empty};
use hyper::body::Bytes;
use hyper::header::HOST;
use hyper::{Request, StatusCode};
use hyper_util::rt::TokioIo;
use serde::Serialize;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;

use siege::{Client, Load};

#[derive(Parser)]
#[command(about = "A real-traffic siege of the Wicketgate release binary.")]
struct Cli {
    /// Seconds of siege per phase (observe, then protect).
    #[arg(long, default_value_t = 60)]
    seconds: u64,
    /// Requests the origin can work on at once; the gate is told the same.
    #[arg(long, default_value_t = 2)]
    workers: usize,
    /// Gate capacity. Defaults to `workers`.
    #[arg(long)]
    capacity: Option<f64>,
    /// Heavy crawler requests a second, each from a new address.
    #[arg(long = "swarm", default_value_t = 150.0)]
    swarm_per_s: f64,
    /// Concurrent browsing people.
    #[arg(long, default_value_t = 12)]
    people: usize,
    /// One crawler in this many keeps cookies and waits its turn.
    #[arg(long, default_value_t = 6)]
    patient_one_in: u64,
    /// How long a person waits for a page before giving up.
    #[arg(long, default_value_t = 15)]
    patience_s: u64,
    /// Calm seconds before each siege, so the gate learns the site's page costs.
    #[arg(long, default_value_t = 10)]
    warmup_s: u64,
    /// Seed for the repeatable traffic.
    #[arg(long, default_value_t = 7)]
    seed: u64,
    /// Path to the wicketgate release binary. Defaults to target/release/wicketgate[.exe].
    #[arg(long)]
    binary: Option<PathBuf>,
    /// Start this instead of the binary, such as "node loadtest/gates/node.mjs". It is told ORIGIN,
    /// PORT, MODE and CAPACITY in its environment, and to stop by the end of its input. Its memory
    /// is not measured, because it would be that of a whole app.
    #[arg(long)]
    gate: Option<String>,
    /// Skip the memory phase (which floods unique addresses and watches the gate's RSS).
    #[arg(long, default_value_t = false)]
    no_memory: bool,
    /// Seconds for the memory flood.
    #[arg(long, default_value_t = 45)]
    mem_seconds: u64,
    /// Where to write the JSON results.
    #[arg(long)]
    out: Option<PathBuf>,
}

#[tokio::main(flavor = "multi_thread")]
async fn main() -> Result<(), String> {
    let cli = Cli::parse();
    let capacity = cli.capacity.unwrap_or(cli.workers as f64);
    let gate = match &cli.gate {
        Some(command) => Program::Other(command.clone()),
        None => Program::Binary(cli.binary.clone().unwrap_or_else(default_binary)),
    };
    if let Program::Binary(b) = &gate
        && !b.exists()
    {
        return Err(format!("no wicketgate binary at {} — run: cargo build --release", b.display()));
    }
    let out = cli.out.clone().unwrap_or_else(|| PathBuf::from("loadtest/results/siege.json"));
    // Settings and logs of this run, apart from those of any other run going on.
    let results_dir = Path::new("loadtest/results").join(out.file_stem().unwrap_or_default());
    std::fs::create_dir_all(&results_dir).map_err(|e| e.to_string())?;

    let load = Load {
        people: cli.people,
        swarm_per_s: cli.swarm_per_s,
        patient_one_in: cli.patient_one_in,
        seconds: cli.seconds,
        patience_s: cli.patience_s,
    };

    println!("wicketgate siege");
    println!("  gate      {gate}");
    println!("  origin    {} workers", cli.workers);
    println!("  load      {} people, {:.0} heavy crawler req/s (new address each), 1 in {} patient", cli.people, cli.swarm_per_s, cli.patient_one_in);
    println!("  settings  capacity {capacity}, {} s per phase after {} s warm-up\n", cli.seconds, cli.warmup_s);

    let mut phases = Vec::new();
    for mode in ["observe", "protect"] {
        println!("── {mode} ──");
        // A new origin for each, so that none has to finish what the one before left it with.
        let site = Origin::start(cli.workers).await?;
        let phase = run_phase(&gate, &results_dir, &site, mode, capacity, load, cli.warmup_s, cli.seed).await?;
        println!("{}\n", summarise(&phase));
        phases.push(phase);
    }

    let memory = if !cli.no_memory && matches!(gate, Program::Binary(_)) {
        println!("── memory (protect, flood of unique addresses) ──");
        let site = Origin::start(cli.workers).await?;
        let m = run_memory(&gate, &results_dir, &site.url, capacity, cli.mem_seconds).await?;
        println!(
            "  {} requests answered and {} failed, from {} addresses. RSS {:.1} MB → {:.1} MB (peak {:.1} MB).\n",
            m.answered,
            m.failed,
            m.addresses,
            m.rss_start_kb as f64 / 1024.0,
            m.rss_end_kb as f64 / 1024.0,
            m.rss_peak_kb as f64 / 1024.0,
        );
        Some(m)
    } else {
        None
    };

    let results = Results {
        version: env!("CARGO_PKG_VERSION"),
        gate: gate.to_string(),
        workers: cli.workers,
        capacity,
        seconds: cli.seconds,
        swarm_per_s: cli.swarm_per_s,
        people: cli.people,
        patient_one_in: cli.patient_one_in,
        seed: cli.seed,
        phases,
        memory,
    };
    let json = serde_json::to_string_pretty(&results).map_err(|e| e.to_string())?;
    std::fs::write(&out, &json).map_err(|e| e.to_string())?;
    println!("wrote {}", out.display());
    print_table(&results);
    Ok(())
}

#[derive(Serialize)]
struct Results {
    version: &'static str,
    gate: String,
    workers: usize,
    capacity: f64,
    seconds: u64,
    swarm_per_s: f64,
    people: usize,
    patient_one_in: u64,
    seed: u64,
    phases: Vec<Phase>,
    memory: Option<Memory>,
}

#[derive(Serialize)]
struct Phase {
    mode: String,
    client: Client,
    origin_busy_pct: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    rss_peak_kb: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    rss_mean_kb: Option<u64>,
    gate: serde_json::Value,
}

#[derive(Serialize)]
struct Memory {
    answered: u64,
    failed: u64,
    addresses: usize,
    rss_start_kb: u64,
    rss_peak_kb: u64,
    rss_end_kb: u64,
}

#[allow(clippy::too_many_arguments)]
async fn run_phase(
    program: &Program,
    dir: &Path,
    site: &Origin,
    mode: &str,
    capacity: f64,
    load: Load,
    warmup_s: u64,
    seed: u64,
) -> Result<Phase, String> {
    let listen = free_port().await?;
    let dash = free_port().await?;
    let cfg = write_config(dir, mode)?;
    let running = spawn_gate(program, &cfg, &site.url, listen, dash, mode, capacity, dir)?;
    wait_ready(listen).await?;
    let at: SocketAddr = ([127, 0, 0, 1], listen).into();

    // Learn the site's costs on a calm site first.
    if warmup_s > 0 {
        print!("  warming up {warmup_s} s… ");
        let _ = std::io::stdout().flush();
        siege::warm(at, warmup_s).await;
        println!("done");
    }

    // Sample the gate's RSS throughout the siege.
    let pid = running.0.id();
    let rss = Arc::new(std::sync::Mutex::new(Vec::<u64>::new()));
    let sampling = Arc::new(AtomicBool::new(true));
    let sampler = spawn_rss_sampler(pid, rss.clone(), sampling.clone());

    let before = site.busy.load(Ordering::Relaxed);
    println!("  siege {} s…", load.seconds);
    let client = siege::run(at, load, seed).await;
    let busy = site.busy.load(Ordering::Relaxed) - before;
    let origin_busy_pct = 100.0 * busy as f64 / (load.seconds as f64 * 1000.0 * load_workers(capacity));

    let gate = match program {
        Program::Binary(_) => scrape_metrics(dash).await,
        Program::Other(_) => http_get(listen, "/wicketgate-stats").await.and_then(|s| serde_json::from_str(&s).ok()),
    };
    let gate = gate.unwrap_or(serde_json::Value::Null);

    sampling.store(false, Ordering::Relaxed);
    let _ = sampler.await;
    let (peak, mean) = peak_mean(&rss.lock().unwrap());
    let own = matches!(program, Program::Binary(_));
    let (rss_peak_kb, rss_mean_kb) = (own.then_some(peak), own.then_some(mean));

    drop(running);
    Ok(Phase { mode: mode.to_string(), client, origin_busy_pct, rss_peak_kb, rss_mean_kb, gate })
}

async fn run_memory(program: &Program, dir: &Path, origin_url: &str, capacity: f64, seconds: u64) -> Result<Memory, String> {
    let listen = free_port().await?;
    let dash = free_port().await?;
    let cfg = write_config(dir, "protect")?;
    let running = spawn_gate(program, &cfg, origin_url, listen, dash, "protect", capacity, dir)?;
    wait_ready(listen).await?;
    let at: SocketAddr = ([127, 0, 0, 1], listen).into();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let pid = running.0.id();
    let rss_start_kb = rss_kb(pid).await.unwrap_or(0);

    let rss = Arc::new(std::sync::Mutex::new(Vec::<u64>::new()));
    let sampling = Arc::new(AtomicBool::new(true));
    let sampler = spawn_rss_sampler(pid, rss.clone(), sampling.clone());

    let flood = siege::flood(at, seconds, 256).await;

    let rss_end_kb = rss_kb(pid).await.unwrap_or(0);
    sampling.store(false, Ordering::Relaxed);
    let _ = sampler.await;
    let (rss_peak_kb, _) = peak_mean(&rss.lock().unwrap());

    drop(running);
    let siege::Flood { answered, failed, addresses } = flood;
    Ok(Memory { answered, failed, addresses, rss_start_kb, rss_peak_kb: rss_peak_kb.max(rss_start_kb).max(rss_end_kb), rss_end_kb })
}

/// The simulated site, until it is dropped.
struct Origin {
    url: String,
    busy: origin::Busy,
    _stop: watch::Sender<bool>,
}

impl Origin {
    async fn start(workers: usize) -> Result<Self, String> {
        let busy = origin::Busy::default();
        let (stop, stopped) = watch::channel(false);
        let listener = TcpListener::bind("127.0.0.1:0").await.map_err(|e| e.to_string())?;
        let url = format!("http://{}", listener.local_addr().map_err(|e| e.to_string())?);
        tokio::spawn(origin::serve(listener, workers, busy.clone(), stopped));
        Ok(Self { url, busy, _stop: stop })
    }
}

/// What stands in front of the origin.
enum Program {
    Binary(PathBuf),
    Other(String),
}

impl std::fmt::Display for Program {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Binary(path) => f.write_str(&path.file_name().unwrap_or_default().to_string_lossy()),
            // Without the folders it happens to be in.
            Self::Other(command) => f.write_str(command.rsplit(['/', '\\']).next().unwrap_or(command)),
        }
    }
}

/// The gate's own process. It ends with this value, also when something else goes wrong.
struct Gate(Child);

impl Drop for Gate {
    fn drop(&mut self) {
        // Programs with children of their own need a moment to stop them.
        if self.0.stdin.take().is_some() {
            for _ in 0..200 {
                if let Ok(Some(_)) = self.0.try_wait() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn load_workers(capacity: f64) -> f64 {
    capacity.max(1.0)
}

fn default_binary() -> PathBuf {
    let name = if cfg!(windows) { "wicketgate.exe" } else { "wicketgate" };
    PathBuf::from("target/release").join(name)
}

fn write_config(dir: &Path, mode: &str) -> Result<PathBuf, String> {
    let path = dir.join(format!("gate-{mode}.toml"));
    // Hermetic: no internet for bot lists, no cache to muddy the comparison, no decoy patrol.
    let body = "fetch_lists = false\ncache_mb = 0.0\ndecoys = false\n";
    std::fs::write(&path, body).map_err(|e| e.to_string())?;
    Ok(path)
}

#[allow(clippy::too_many_arguments)]
fn spawn_gate(
    program: &Program,
    cfg: &Path,
    origin_url: &str,
    listen: u16,
    dash: u16,
    mode: &str,
    capacity: f64,
    dir: &Path,
) -> Result<Gate, String> {
    let log = std::fs::File::create(dir.join(format!("gate-{mode}.log"))).map_err(|e| e.to_string())?;
    let err = log.try_clone().map_err(|e| e.to_string())?;
    let binary = match program {
        Program::Binary(binary) => binary,
        Program::Other(command) => {
            let mut words = command.split_whitespace();
            return Command::new(words.next().ok_or("--gate is empty")?)
                .args(words)
                .envs([("ORIGIN", origin_url), ("PORT", &listen.to_string()), ("MODE", mode), ("CAPACITY", &capacity.to_string())])
                .stdin(Stdio::piped())
                .stdout(Stdio::from(log))
                .stderr(Stdio::from(err))
                .spawn()
                .map(Gate)
                .map_err(|e| format!("cannot start {command}: {e}"));
        }
    };
    Command::new(binary)
        .args([
            "run",
            "--config",
            &cfg.to_string_lossy(),
            "--to",
            origin_url,
            "--listen",
            &format!("127.0.0.1:{listen}"),
            "--mode",
            mode,
            "--capacity",
            &capacity.to_string(),
            "--dashboard",
            &format!("127.0.0.1:{dash}"),
        ])
        .stdout(Stdio::from(log))
        .stderr(Stdio::from(err))
        .spawn()
        .map(Gate)
        .map_err(|e| format!("cannot start {}: {e}", binary.display()))
}

async fn free_port() -> Result<u16, String> {
    let l = TcpListener::bind("127.0.0.1:0").await.map_err(|e| e.to_string())?;
    let p = l.local_addr().map_err(|e| e.to_string())?.port();
    Ok(p)
}

async fn wait_ready(port: u16) -> Result<(), String> {
    for _ in 0..300 {
        if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(150)).await;
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err(format!("the gate never started listening on 127.0.0.1:{port}"))
}

fn spawn_rss_sampler(pid: u32, out: Arc<std::sync::Mutex<Vec<u64>>>, run: Arc<AtomicBool>) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while run.load(Ordering::Relaxed) {
            if let Some(kb) = rss_kb(pid).await {
                out.lock().unwrap().push(kb);
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    })
}

fn peak_mean(samples: &[u64]) -> (u64, u64) {
    if samples.is_empty() {
        return (0, 0);
    }
    let peak = *samples.iter().max().unwrap();
    let mean = samples.iter().sum::<u64>() / samples.len() as u64;
    (peak, mean)
}

/// Resident memory of a process, in kilobytes.
async fn rss_kb(pid: u32) -> Option<u64> {
    tokio::task::spawn_blocking(move || {
        if cfg!(windows) {
            let out = Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"]).output().ok()?;
            let line = String::from_utf8_lossy(&out.stdout);
            let line = line.lines().find(|l| l.contains(&pid.to_string()))?;
            let mem = line.trim().trim_matches('"').split("\",\"").last()?.to_string();
            let digits: String = mem.chars().filter(|c| c.is_ascii_digit()).collect();
            digits.parse().ok()
        } else {
            let out = Command::new("ps").args(["-o", "rss=", "-p", &pid.to_string()]).output().ok()?;
            String::from_utf8_lossy(&out.stdout).trim().parse().ok()
        }
    })
    .await
    .ok()
    .flatten()
}

/// Fetches `/metrics` from the dashboard and folds it into a small JSON summary.
async fn scrape_metrics(dash: u16) -> Option<serde_json::Value> {
    let text = http_get(dash, "/metrics").await?;
    let mut requests: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();
    let mut origin_seconds: serde_json::Map<String, serde_json::Value> = serde_json::Map::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("wicketgate_requests_total{") {
            if let (Some(lane), Some(verdict), Some(n)) = (label(rest, "lane"), label(rest, "verdict"), value(rest)) {
                let lane_entry = requests.entry(lane).or_insert_with(|| serde_json::json!({}));
                if let Some(obj) = lane_entry.as_object_mut() {
                    obj.insert(verdict, serde_json::json!(n));
                }
            }
        } else if let Some(rest) = line.strip_prefix("wicketgate_origin_seconds_total{")
            && let (Some(lane), Some(n)) = (label(rest, "lane"), value(rest))
        {
            origin_seconds.insert(lane, serde_json::json!(n));
        }
    }
    Some(serde_json::json!({ "requests": requests, "origin_seconds": origin_seconds }))
}

fn label(line: &str, key: &str) -> Option<String> {
    let at = line.find(&format!("{key}=\""))? + key.len() + 2;
    let end = line[at..].find('"')? + at;
    Some(line[at..end].to_string())
}

fn value(line: &str) -> Option<f64> {
    line.rsplit_once('}').and_then(|(_, v)| v.trim().parse().ok())
}

async fn http_get(port: u16, path: &str) -> Option<String> {
    let req = Request::get(path).header(HOST, format!("127.0.0.1:{port}")).body(Empty::<Bytes>::new()).ok()?;
    tokio::time::timeout(Duration::from_secs(5), async {
        let stream = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
        let (mut sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await.ok()?;
        let guard = tokio::spawn(conn);
        let res = sender.send_request(req).await.ok()?;
        if res.status() != StatusCode::OK {
            return None;
        }
        let body = res.into_body().collect().await.ok()?.to_bytes();
        guard.abort();
        Some(String::from_utf8_lossy(&body).into_owned())
    })
    .await
    .ok()
    .flatten()
}

fn ms(x: f64) -> String {
    if x.is_nan() {
        "—".into()
    } else if x < 1000.0 {
        format!("{x:.0} ms")
    } else {
        format!("{:.1} s", x / 1000.0)
    }
}

fn mb(kb: Option<u64>) -> String {
    kb.map_or("—".into(), |kb| format!("{:.1} MB", kb as f64 / 1024.0))
}

fn summarise(p: &Phase) -> String {
    let c = &p.client;
    format!(
        "  people: {} pages, {:.0}% gave up, page time p50 {} / p95 {} / p99 {}\n  crawlers: {} of {} got a page ({:.0}%)\n  origin kept {:.0}% busy, gate RSS peak {}",
        c.pages,
        c.gave_up_pct,
        ms(c.p50_ms),
        ms(c.p95_ms),
        ms(c.p99_ms),
        c.bot_got,
        c.bot_asked,
        c.bot_got_pct,
        p.origin_busy_pct,
        mb(p.rss_peak_kb),
    )
}

fn print_table(r: &Results) {
    let (Some(obs), Some(pro)) = (r.phases.iter().find(|p| p.mode == "observe"), r.phases.iter().find(|p| p.mode == "protect")) else {
        return;
    };
    let row = |label: &str, a: String, b: String| println!("  {label:<40}{a:>14}{b:>14}");
    println!("\n  {:<40}{:>14}{:>14}", "", "observe", "protect");
    row("people: a typical page (p50)", ms(obs.client.p50_ms), ms(pro.client.p50_ms));
    row("people: a slow page (p95)", ms(obs.client.p95_ms), ms(pro.client.p95_ms));
    row("people: worst page (p99)", ms(obs.client.p99_ms), ms(pro.client.p99_ms));
    row("people: pages opened", obs.client.pages.to_string(), pro.client.pages.to_string());
    row("people: gave up", format!("{:.0}%", obs.client.gave_up_pct), format!("{:.0}%", pro.client.gave_up_pct));
    row("crawlers: got a page", format!("{:.0}%", obs.client.bot_got_pct), format!("{:.0}%", pro.client.bot_got_pct));
    row("origin kept busy", format!("{:.0}%", obs.origin_busy_pct), format!("{:.0}%", pro.origin_busy_pct));
    row("gate RSS peak", mb(obs.rss_peak_kb), mb(pro.rss_peak_kb));
}
