//! Wicketgate keeps a small site usable while crawlers hammer it.

mod bots;
mod cache;
mod config;
mod decoy;
mod demo;
mod engine;
mod fetch;
mod page;
mod proxy;
mod replay;
mod serve;
mod signature;
mod slots;
mod stats;
mod upstream;
mod waf;

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Args, Parser, Subcommand};
use tokio::net::TcpListener;
use tokio::sync::watch;
use wicketgate_core::{cost, gate, pass};

use config::{Config, Mode};
use engine::Engine;

#[derive(Parser)]
#[command(version, about = "A gate for small sites under crawler load. Learns what each page costs and makes the expensive ones take turns.")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Stand in front of a site
    Run(Run),
    /// Show what the gate would have done with an existing access log
    Replay {
        /// nginx, Apache or Caddy access log; "-" reads standard input
        log: PathBuf,
        /// Requests the site can work on at once
        #[arg(long, value_name = "N", default_value_t = 2.0)]
        capacity: f64,
    },
    /// Try it on this computer: a slow site, a crawler swarm and a few people
    Demo {
        /// Length of each half
        #[arg(long, default_value_t = 30, value_parser = clap::value_parser!(u64).range(5..=600))]
        seconds: u64,
        /// Print the result as JSON
        #[arg(long)]
        json: bool,
        /// Where the live dashboard is shown; "off" for none
        #[arg(long, value_name = "ADDRESS", default_value = "127.0.0.1:9180")]
        dashboard: String,
        /// Another number, another crowd
        #[arg(long, value_name = "N", default_value_t = 7)]
        seed: u64,
    },
    /// Write a commented settings file
    Init {
        #[arg(default_value = "wicketgate.toml")]
        file: PathBuf,
    },
    /// Scan a site you own for the kind of exposure that lets someone reverse-engineer or raid it
    Audit(Audit),
}

#[derive(Args)]
struct Audit {
    /// The site to scan, e.g. https://example.com; defaults to the upstream in --config, or
    /// Wicketgate's own default
    #[arg(long, value_name = "URL")]
    to: Option<String>,
    /// Settings file, read for its upstream when --to is not given
    #[arg(long, short, value_name = "FILE")]
    config: Option<PathBuf>,
    /// Print the result as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
struct Run {
    /// The site to protect, e.g. http://127.0.0.1:3000
    #[arg(long, value_name = "URL")]
    to: Option<String>,
    /// Where visitors arrive
    #[arg(long, value_name = "ADDRESS")]
    listen: Option<SocketAddr>,
    /// Watch only, or act
    #[arg(long, value_enum)]
    mode: Option<Mode>,
    /// Requests the site can work on at once
    #[arg(long, value_name = "N")]
    capacity: Option<f64>,
    /// Where the live dashboard is shown; "off" for none
    #[arg(long, value_name = "ADDRESS")]
    dashboard: Option<String>,
    /// Settings file
    #[arg(long, short, value_name = "FILE")]
    config: Option<PathBuf>,
}

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Run(r) => run(r),
        Command::Init { file } => init(&file),
        Command::Replay { log, capacity } => replay(&log, capacity),
        Command::Demo { seconds, json, dashboard: d, seed } => dashboard(&d).and_then(|d| demo(seconds, json, d, seed)),
        Command::Audit(a) => audit(a),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

/// One visitor in a log, where all there is to go by is address and browser.
fn visitor_key(ip: &std::net::IpAddr, user_agent: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut h = DefaultHasher::new();
    (ip, user_agent).hash(&mut h);
    h.finish()
}

fn replay(log: &std::path::Path, capacity: f64) -> Result<(), String> {
    let config = Config { capacity, ..Config::default() };
    config.check()?;
    let report = if log.as_os_str() == "-" {
        replay::run(std::io::stdin().lock(), &config)?
    } else {
        let f = std::fs::File::open(log).map_err(|e| format!("cannot read {}: {e}", log.display()))?;
        replay::run(std::io::BufReader::new(f), &config)?
    };
    print!("{}", replay::describe(&report, &config));
    Ok(())
}

fn audit(a: Audit) -> Result<(), String> {
    let target = match (a.to, a.config.as_deref()) {
        (Some(to), _) => to,
        (None, Some(path)) => Config::read(path)?.upstream,
        (None, None) => Config::default().upstream,
    };
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    let report = runtime.block_on(wicketgate_audit::run(&target))?;
    if a.json {
        println!("{}", serde_json::to_string(&report).map_err(|e| e.to_string())?);
    } else {
        print!("{}", wicketgate_audit::describe(&report));
    }
    Ok(())
}

fn dashboard(address: &str) -> Result<Option<SocketAddr>, String> {
    if address == "off" {
        return Ok(None);
    }
    address.parse().map(Some).map_err(|_| format!("dashboard: \"{address}\" is not an address like 127.0.0.1:9180"))
}

fn demo(seconds: u64, json: bool, dashboard: Option<SocketAddr>, seed: u64) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    if !json {
        println!("A site that can work on two pages at once, a crawler with a new address for every request, and eight people.");
    }
    let (without, with) = runtime.block_on(demo::run(seconds, dashboard, seed, !json))?;
    runtime.shutdown_background();
    if json {
        println!("{}", serde_json::json!({ "seconds": seconds, "without": without, "with": with }));
    } else {
        println!("{}", demo::describe(&without, &with));
    }
    Ok(())
}

fn init(file: &std::path::Path) -> Result<(), String> {
    use std::io::Write;
    let mut f = std::fs::File::create_new(file).map_err(|e| format!("cannot create {}: {e}", file.display()))?;
    f.write_all(config::EXAMPLE.as_bytes()).map_err(|e| e.to_string())?;
    println!("wrote {0}. Start with: wicketgate run --config {0}", file.display());
    Ok(())
}

/// The key that signs visitors' passes. Random unless a file keeps it.
fn key(config: &Config) -> Result<[u8; 32], String> {
    let mut key = [0; 32];
    let Some(path) = &config.key_file else {
        getrandom::fill(&mut key).map_err(|e| e.to_string())?;
        return Ok(key);
    };
    match std::fs::read(path) {
        Ok(b) => b.try_into().map_err(|_| format!("{} is not a Wicketgate key", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            use std::io::Write;
            getrandom::fill(&mut key).map_err(|e| e.to_string())?;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            options.open(path).and_then(|mut f| f.write_all(&key)).map_err(|e| format!("cannot create {}: {e}", path.display()))?;
            Ok(key)
        }
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

fn run(r: Run) -> Result<(), String> {
    let mut config = r.config.as_deref().map_or_else(|| Ok(Config::default()), Config::read)?;
    if let Some(to) = r.to {
        config.upstream = to;
    }
    config.listen = r.listen.unwrap_or(config.listen);
    config.mode = r.mode.unwrap_or(config.mode);
    config.capacity = r.capacity.unwrap_or(config.capacity);
    if let Some(d) = r.dashboard {
        config.dashboard = dashboard(&d)?;
    }
    config.check()?;
    let key = key(&config)?;
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    runtime.block_on(serve_all(Arc::new(Engine::new(config, key))))
}

async fn bind(a: SocketAddr) -> Result<TcpListener, String> {
    TcpListener::bind(a).await.map_err(|e| format!("cannot listen on {a}: {e}"))
}

async fn serve_all(engine: Arc<Engine>) -> Result<(), String> {
    let c = engine.config.clone();
    let front = bind(c.listen).await?;
    let (stop, stopped) = watch::channel(false);
    println!("wicketgate {}", env!("CARGO_PKG_VERSION"));
    println!("  visitors   http://{}  ->  {}", c.listen, c.upstream);
    let mut side = None;
    if let Some(a) = c.dashboard {
        let l = bind(a).await?;
        println!("  dashboard  http://{a}");
        side = Some(tokio::spawn(serve::dashboard(l, engine.clone(), stopped.clone())));
    }
    match c.mode {
        Mode::Observe => println!("  mode       observe: nothing is held back yet. Add --mode protect when the dashboard looks right."),
        Mode::Protect => println!("  mode       protect"),
    }
    if c.fetch_lists || !c.signed_agents.is_empty() {
        tokio::spawn(fetch::keep_fresh(engine.clone()));
    }
    if c.decoys {
        tokio::spawn(decoy::patrol(engine.clone()));
    }
    let proxy = tokio::spawn(serve::proxy(front, engine, stopped));
    shutdown().await;
    println!("stopping: finishing open requests");
    let _ = stop.send(true);
    let _ = proxy.await;
    if let Some(s) = side {
        let _ = s.await;
    }
    Ok(())
}

async fn shutdown() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! { _ = term.recv() => {}, _ = tokio::signal::ctrl_c() => {} }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
