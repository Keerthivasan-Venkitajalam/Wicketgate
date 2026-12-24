//! Courier: git push to deploy, self-hosted. Builds a static site and fronts it with
//! Wicketgate — a cost-aware gate, decoys, a cache and a WAF — without asking the app owner to
//! find and configure a reverse proxy themselves.

mod apps;
mod cgi;
mod deploy;
mod serve;
mod wicket;

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Args, Parser, Subcommand};

#[derive(Parser)]
#[command(version, about = "Git push to deploy, self-hosted. Fronts what it runs with Wicketgate.")]
struct Cli {
    /// Where apps, their repositories and their settings live
    #[arg(long, global = true, value_name = "DIR", default_value = "./courier-data")]
    data_dir: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Run the daemon: receives pushes, builds, and serves
    Serve(Serve),
    /// Create a new app and print its git remote and push token
    #[command(name = "app:create")]
    AppCreate {
        name: String,
        /// The hostname this app answers to; point your own TLS proxy at its Wicketgate port
        #[arg(long)]
        host: String,
        /// Where the daemon's public listener is, so the right git remote can be printed
        #[arg(long, default_value = "127.0.0.1:7420")]
        public: SocketAddr,
    },
    /// List every app, its host, its Wicketgate port, and what's deployed
    #[command(name = "app:list")]
    AppList,
    /// Delete an app's repository and built files, and drop it from the registry
    #[command(name = "app:remove")]
    AppRemove { name: String },
    /// Run Wicketgate's own security audit against an app's live, already-deployed Wicketgate
    /// port — the same check that also runs automatically right after every deploy
    #[command(name = "app:audit")]
    AppAudit {
        name: String,
        /// Print the result as JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Args)]
struct Serve {
    /// Where git pushes and the status page are served
    #[arg(long, default_value = "0.0.0.0:7420")]
    public: SocketAddr,
    /// Where deployed apps' own Wicketgate is told to find their files; never expose this
    #[arg(long, default_value = "127.0.0.1:7421")]
    origin: SocketAddr,
    /// The `wicketgate` binary to run for each app
    #[arg(long, default_value = "wicketgate")]
    wicketgate: PathBuf,
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Command::Serve(s) => run_serve(cli.data_dir, s),
        Command::AppCreate { name, host, public } => run_create(cli.data_dir, name, host, public),
        Command::AppList => run_list(cli.data_dir),
        Command::AppRemove { name } => run_remove(cli.data_dir, name),
        Command::AppAudit { name, json } => run_audit(cli.data_dir, name, json),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run_serve(data_dir: PathBuf, s: Serve) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    let daemon = Arc::new(serve::Daemon::new(data_dir, s.wicketgate, s.public, s.origin)?);
    runtime.block_on(serve::run(daemon))
}

fn run_create(data_dir: PathBuf, name: String, host: String, public: SocketAddr) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    let daemon = throwaway_daemon(data_dir, public)?;
    let (token, port) = runtime.block_on(daemon.create_app(&name, &host))?;
    println!("created {name}, answering to {host}");
    println!();
    println!("  git remote add courier http://{name}:{token}@{public}/{name}.git");
    println!("  git push courier main");
    println!();
    println!("once deployed, point your own TLS proxy for {host} at 127.0.0.1:{port} (Wicketgate, not the app directly).");
    Ok(())
}

/// Builds a throwaway, non-listening `Daemon` purely to reuse its registry logic — the same
/// trick `run_create`, `run_list` and `run_remove` use, since none of these need a daemon
/// actually running. `public_addr` matters only to `create_app` (it is baked into the
/// post-receive hook it writes), so callers that don't create an app can pass any address.
fn throwaway_daemon(data_dir: PathBuf, public_addr: SocketAddr) -> Result<serve::Daemon, String> {
    serve::Daemon::new(data_dir, PathBuf::from("wicketgate"), public_addr, "127.0.0.1:1".parse().unwrap())
}

/// The origin address a running `courier serve` recorded on startup. A missing file is the
/// ordinary "no daemon running" case and gets a plain explanation rather than a raw I/O error.
/// An unspecified bind IP (e.g. `0.0.0.0`) is mapped to loopback, which is what you actually
/// connect to — though the origin is documented as localhost-only anyway.
fn read_origin_addr(data_dir: &Path) -> Result<SocketAddr, String> {
    let path = serve::origin_record_path(data_dir);
    let text = std::fs::read_to_string(&path)
        .map_err(|_| "no running courier daemon found; its live origin listener is what gets audited, so start `courier serve` first".to_owned())?;
    let addr: SocketAddr =
        text.trim().parse().map_err(|e| format!("the origin record at {} is unreadable ({e}); is `courier serve` running?", path.display()))?;
    Ok(if addr.ip().is_unspecified() { SocketAddr::new(std::net::Ipv4Addr::LOCALHOST.into(), addr.port()) } else { addr })
}

fn run_list(data_dir: PathBuf) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    let daemon = throwaway_daemon(data_dir, "127.0.0.1:1".parse().unwrap())?;
    let apps = runtime.block_on(daemon.list_apps());
    if apps.is_empty() {
        println!("no apps yet; see `courier app:create --help`");
        return Ok(());
    }
    for (name, app) in apps {
        let deployed = app.deployed.as_deref().unwrap_or("not deployed yet");
        println!("{name}  {}  127.0.0.1:{}  {deployed}", app.host, app.port);
    }
    Ok(())
}

fn run_remove(data_dir: PathBuf, name: String) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    let daemon = throwaway_daemon(data_dir, "127.0.0.1:1".parse().unwrap())?;
    runtime.block_on(daemon.remove_app(&name))?;
    println!("removed {name}. if `courier serve` is running, it stops that app's Wicketgate on its own next request.");
    Ok(())
}

fn run_audit(data_dir: PathBuf, name: String, json: bool) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().map_err(|e| e.to_string())?;
    // The audit must hit the same local origin listener the automatic post-deploy audit uses,
    // which only a running `courier serve` holds open. It records that address on startup; read
    // it here. `app:audit` runs as its own process and is never given `--origin`, so without this
    // it would have no way to know where that listener is.
    let origin = read_origin_addr(&data_dir)?;
    let daemon = serve::Daemon::new(data_dir, PathBuf::from("wicketgate"), "127.0.0.1:1".parse().unwrap(), origin)?;
    let report = runtime.block_on(daemon.audit_app(&name))?;
    if json {
        println!("{}", serde_json::to_string(&report).map_err(|e| e.to_string())?);
    } else {
        print!("{}", wicketgate_audit::describe(&report));
    }
    Ok(())
}
