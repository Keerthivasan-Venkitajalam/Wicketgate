//! The daemon: one public listener for git pushes and the status page, one listener on
//! `127.0.0.1` only for the static files every deployed app's own Wicketgate forwards to.

use std::collections::HashMap;
use std::convert::Infallible;
use std::future::Future;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Bytes, Incoming};
use hyper::header::{AUTHORIZATION, HOST};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto;
use tokio::net::TcpListener;
use tokio::process::Child;
use tokio::sync::Mutex;

use crate::apps::{self, App, Registry};
use crate::{cgi, deploy, wicket};

type Out = UnsyncBoxBody<Bytes, hyper::Error>;

/// Where a running `serve` records the address of its origin listener, so a separate
/// `courier app:audit` process — which never gets `--origin` itself — can find and audit the
/// very same origin the post-deploy audit uses. A stale file (the daemon has since stopped)
/// simply means the audit's own fetch fails plainly, which is the honest answer: with no daemon
/// running, nothing is being served to audit.
pub fn origin_record_path(data_dir: &Path) -> PathBuf {
    data_dir.join(".origin")
}

pub struct Daemon {
    pub data_dir: PathBuf,
    pub wicketgate_bin: PathBuf,
    pub public_addr: SocketAddr,
    pub origin_addr: SocketAddr,
    registry: Mutex<Registry>,
    running: Mutex<HashMap<String, Child>>,
}

impl Daemon {
    pub fn new(data_dir: PathBuf, wicketgate_bin: PathBuf, public_addr: SocketAddr, origin_addr: SocketAddr) -> Result<Self, String> {
        let registry = Registry::load(&apps::registry_path(&data_dir))?;
        Ok(Self { data_dir, wicketgate_bin, public_addr, origin_addr, registry: Mutex::new(registry), running: Mutex::new(HashMap::new()) })
    }

    fn save(&self, r: &Registry) -> Result<(), String> {
        r.save(&apps::registry_path(&self.data_dir))
    }

    /// Re-reads the registry file, since `courier app:create` and `app:remove` each run as
    /// their own process and write it independently of whatever the running daemon last loaded
    /// into memory. Also stops any app's Wicketgate that `app:remove` deleted from under it:
    /// that process is only ever known to this daemon's own memory, never to the file.
    async fn reload(&self) {
        let Ok(fresh) = Registry::load(&apps::registry_path(&self.data_dir)) else {
            return;
        };
        let gone: Vec<String> = {
            let running = self.running.lock().await;
            running.keys().filter(|n| fresh.get(n).is_none()).cloned().collect()
        };
        *self.registry.lock().await = fresh;
        if !gone.is_empty() {
            let mut running = self.running.lock().await;
            for name in gone {
                if let Some(mut child) = running.remove(&name) {
                    let _ = child.kill().await;
                }
            }
        }
    }

    /// Starts Wicketgate for every app that has deployed at least once, so a restart of Courier
    /// itself brings every app back up without a fresh push.
    pub async fn resume_all(self: &Arc<Self>) {
        let names: Vec<String> = {
            let r = self.registry.lock().await;
            r.names().filter(|n| r.get(n).is_some_and(|a| a.deployed.is_some())).map(str::to_owned).collect()
        };
        for name in names {
            if let Err(e) = self.ensure_wicketgate(&name).await {
                eprintln!("courier: could not resume {name}: {e}");
            }
        }
    }

    /// Stops every app's Wicketgate. Without this they outlive Courier and keep their ports, so
    /// the next `courier serve` cannot bring those apps back up.
    async fn stop_all(&self) {
        for (_, mut child) in self.running.lock().await.drain() {
            let _ = child.kill().await;
        }
    }

    async fn ensure_wicketgate(&self, name: &str) -> Result<(), String> {
        let mut running = self.running.lock().await;
        if let Some(child) = running.get_mut(name)
            && child.try_wait().ok().flatten().is_none()
        {
            return Ok(());
        }
        let app = { self.registry.lock().await.get(name).cloned() };
        let Some(app) = app else {
            return Err(format!("no such app: {name}"));
        };
        let dir = apps::app_dir(&self.data_dir, name);
        let config = dir.join("wicketgate.toml");
        wicket::write_config(&config, app.port, self.origin_addr.port(), &app.host)?;
        let child = wicket::spawn(&self.wicketgate_bin, &config, &dir.join("wicketgate.log"))?;
        running.insert(name.to_owned(), child);
        Ok(())
    }

    /// Resolves the ref that was just pushed, builds it if it is a case Courier knows how to
    /// build, and brings the app's own Wicketgate up if this is its first deploy.
    async fn deploy(&self, name: &str) -> Result<String, String> {
        let dir = apps::app_dir(&self.data_dir, name);
        let repo_git = dir.join("repo.git");
        let out = tokio::process::Command::new("git")
            .args(["--git-dir", &repo_git.to_string_lossy(), "rev-parse", "HEAD"])
            .output()
            .await
            .map_err(|e| e.to_string())?;
        if !out.status.success() {
            return Err("nothing has been pushed yet".to_owned());
        }
        let sha = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        match deploy::detect(&repo_git, &sha).await? {
            deploy::Kind::Static => {}
            deploy::Kind::NeedsDocker => {
                return Err(format!("{sha}: has a Dockerfile; building one is not implemented yet"));
            }
            deploy::Kind::NeedsBuildpack => {
                return Err(format!("{sha}: has package.json and no Dockerfile; no buildpack yet"));
            }
        }
        deploy::materialize(&repo_git, &sha, &dir.join("public")).await?;
        {
            let mut r = self.registry.lock().await;
            if let Some(a) = r.get_mut(name) {
                a.deployed = Some(sha.clone());
            }
            self.save(&r)?;
        }
        self.ensure_wicketgate(name).await?;
        Ok(sha)
    }

    /// Runs Wicketgate's own security audit against the app's own files, through Courier's
    /// origin listener rather than through the app's live Wicketgate — not what an outside
    /// visitor's browser would see on a loaded gate, but what the app itself shipped: secrets,
    /// leaked bait files, and the security headers the app's own content would need to set.
    ///
    /// Going through the real gate instead was tried first and dropped: a freshly spawned
    /// Wicketgate, in `protect` mode with no traffic history at all yet, treats the audit's own
    /// requests exactly like any other unfamiliar stranger and can legitimately answer with its
    /// own waiting page instead of the app's real content — the same fairness behavior a real
    /// first-time visitor could see, but useless for finding what the app actually shipped.
    /// Also usable on its own, via `courier app:audit`, independent of a fresh deploy.
    pub async fn audit_app(&self, name: &str) -> Result<wicketgate_audit::Report, String> {
        let app = { self.registry.lock().await.get(name).cloned() };
        let Some(app) = app else {
            return Err(format!("no such app: {name}"));
        };
        let target = format!("http://{}", self.origin_addr);
        match tokio::time::timeout(Duration::from_secs(20), wicketgate_audit::run_as(&target, Some(&app.host))).await {
            Ok(result) => result,
            Err(_) => Err("audit timed out".to_owned()),
        }
    }

    pub async fn create_app(&self, name: &str, host: &str) -> Result<(String, u16), String> {
        if !apps::valid_name(name) {
            return Err(format!("\"{name}\" must be letters, digits and hyphens only"));
        }
        let dir = apps::app_dir(&self.data_dir, name);
        let repo_git = dir.join("repo.git");
        if repo_git.exists() {
            return Err(format!("{name} already exists"));
        }
        tokio::fs::create_dir_all(&dir).await.map_err(|e| e.to_string())?;
        for args in [
            vec!["init".to_owned(), "-q".to_owned(), "--bare".to_owned(), repo_git.to_string_lossy().into_owned()],
            vec![
                "-C".to_owned(),
                repo_git.to_string_lossy().into_owned(),
                "symbolic-ref".to_owned(),
                "HEAD".to_owned(),
                "refs/heads/main".to_owned(),
            ],
            vec!["-C".to_owned(), repo_git.to_string_lossy().into_owned(), "config".to_owned(), "http.receivepack".to_owned(), "true".to_owned()],
        ] {
            let status = tokio::process::Command::new("git").args(&args).status().await.map_err(|e| e.to_string())?;
            if !status.success() {
                return Err(format!("git {args:?} failed"));
            }
        }
        // git relays a post-receive hook's own stdout back to the pushing client as "remote:"
        // lines, so letting curl's response flow through (via tee, not a redirect into a log
        // file) is what makes `deployed <sha>` or an error show up in `git push`'s own output.
        let hook = format!(
            // 30s, not 15: the hook now waits out a post-deploy audit sweep too, bounded to
            // 20s worst case by audit_app's own timeout, plus margin for the build itself.
            "#!/bin/sh\ncurl -fsS -m 30 -X POST http://127.0.0.1:{}/_hook/{name} 2>&1 | tee /tmp/courier-hook-{name}.log\nexit 0\n",
            self.public_addr.port()
        );
        let hooks_dir = repo_git.join("hooks");
        tokio::fs::write(hooks_dir.join("post-receive"), hook).await.map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            tokio::fs::set_permissions(hooks_dir.join("post-receive"), std::fs::Permissions::from_mode(0o755)).await.map_err(|e| e.to_string())?;
        }
        let token = apps::mint_token();
        let mut r = self.registry.lock().await;
        let port = r.free_port(9100);
        r.insert(name.to_owned(), App { token_hash: apps::hash_token(&token), host: host.to_owned(), port, deployed: None });
        self.save(&r)?;
        Ok((token, port))
    }

    pub async fn snapshot(&self) -> serde_json::Value {
        self.reload().await;
        let r = self.registry.lock().await;
        serde_json::json!({
            "apps": r.names().filter_map(|n| r.get(n).map(|a| serde_json::json!({
                "name": n, "host": a.host, "port": a.port, "deployed": a.deployed,
            }))).collect::<Vec<_>>(),
        })
    }

    /// Every app, sorted by name, for `courier app:list`.
    pub async fn list_apps(&self) -> Vec<(String, App)> {
        let r = self.registry.lock().await;
        let mut v: Vec<_> = r.names().filter_map(|n| r.get(n).map(|a| (n.to_owned(), a.clone()))).collect();
        v.sort_by(|a, b| a.0.cmp(&b.0));
        v
    }

    /// Drops an app from the registry and deletes its directory (its bare repository, its
    /// built `public/`, its Wicketgate config and log). Run as its own one-shot process, the
    /// same way `app:create` is: the already-running daemon notices on its own next `reload()`
    /// and stops that app's Wicketgate then, since a child process handle only ever lives in
    /// the daemon that spawned it, never in the registry file this reads and writes.
    pub async fn remove_app(&self, name: &str) -> Result<(), String> {
        if !apps::valid_name(name) {
            return Err(format!("\"{name}\" must be letters, digits and hyphens only"));
        }
        let existed = {
            let mut r = self.registry.lock().await;
            let existed = r.remove(name).is_some();
            if existed {
                self.save(&r)?;
            }
            existed
        };
        if !existed {
            return Err(format!("no such app: {name}"));
        }
        let dir = apps::app_dir(&self.data_dir, name);
        match tokio::fs::remove_dir_all(&dir).await {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("removed {name} from the registry, but could not delete {}: {e}", dir.display())),
        }
    }
}

fn text(status: StatusCode, body: impl Into<Bytes>) -> Response<Out> {
    let mut r = Response::new(Full::new(body.into()).map_err(|never| match never {}).boxed_unsync());
    *r.status_mut() = status;
    r.headers_mut().insert(hyper::header::CONTENT_TYPE, hyper::header::HeaderValue::from_static("text/plain; charset=utf-8"));
    r
}

fn unauthorized() -> Response<Out> {
    let mut r = text(StatusCode::UNAUTHORIZED, "A push token is required.\n");
    r.headers_mut().insert(hyper::header::WWW_AUTHENTICATE, hyper::header::HeaderValue::from_static("Basic realm=\"courier\""));
    r
}

/// Whether the Basic Auth password on this request hashes to `name`'s own push token; the
/// username is not checked, since the token alone is the credential.
async fn authorized_app(d: &Daemon, headers: &hyper::HeaderMap, name: &str) -> bool {
    d.reload().await;
    let Some(app) = d.registry.lock().await.get(name).cloned() else {
        return false;
    };
    let Some(v) = headers.get(AUTHORIZATION).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let Some(b64) = v.strip_prefix("Basic ") else {
        return false;
    };
    use base64::Engine as _;
    let Ok(raw) = base64::engine::general_purpose::STANDARD.decode(b64) else {
        return false;
    };
    let Ok(s) = String::from_utf8(raw) else {
        return false;
    };
    let Some((_user, pass)) = s.split_once(':') else {
        return false;
    };
    apps::verify_token(pass, &app.token_hash)
}

async fn handle_public(d: Arc<Daemon>, req: Request<Incoming>) -> Result<Response<Out>, Infallible> {
    let path = req.uri().path().to_owned();
    if let Some(rest) = path.strip_prefix('/')
        && let Some((repo, git_path)) = rest.split_once(".git")
        && apps::valid_name(repo)
    {
        if !authorized_app(&d, req.headers(), repo).await {
            return Ok(unauthorized());
        }
        let query = req.uri().query().unwrap_or("").to_owned();
        let content_type = req.headers().get(hyper::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(str::to_owned);
        let method = req.method().as_str().to_owned();
        let body = match Limited::new(req.into_body(), cgi::MAX_BODY_BYTES).collect().await {
            Ok(c) => c.to_bytes().to_vec(),
            Err(_) => {
                return Ok(text(StatusCode::PAYLOAD_TOO_LARGE, "The push is too large.\n"));
            }
        };
        let repo_git = apps::app_dir(&d.data_dir, repo).join("repo.git");
        return Ok(match cgi::run(&repo_git, &method, git_path, &query, content_type.as_deref(), "127.0.0.1", body).await {
            Ok(r) => {
                let mut resp = Response::new(Full::new(Bytes::from(r.body)).map_err(|never| match never {}).boxed_unsync());
                *resp.status_mut() = StatusCode::from_u16(r.status).unwrap_or(StatusCode::OK);
                for (k, v) in r.headers {
                    if let (Ok(name), Ok(value)) = (hyper::header::HeaderName::from_bytes(k.as_bytes()), hyper::header::HeaderValue::from_str(&v)) {
                        resp.headers_mut().append(name, value);
                    }
                }
                resp
            }
            Err(e) => text(StatusCode::BAD_GATEWAY, format!("git http-backend failed: {e}\n")),
        });
    }
    if req.method() == Method::POST
        && let Some(name) = path.strip_prefix("/_hook/")
        && apps::valid_name(name)
    {
        return Ok(match d.deploy(name).await {
            Ok(sha) => {
                let mut msg = format!("deployed {sha}\n");
                match d.audit_app(name).await {
                    Ok(report) if report.is_clean() => msg.push_str("audit: clean\n"),
                    Ok(report) => {
                        let n = report.finding_count();
                        let s = if n == 1 { "" } else { "s" };
                        msg.push_str(&format!("audit: {n} finding{s} — see `courier app:audit {name}`\n"));
                    }
                    Err(e) => msg.push_str(&format!("audit: could not run it ({e})\n")),
                }
                text(StatusCode::OK, msg)
            }
            Err(e) => text(StatusCode::OK, format!("not deployed: {e}\n")),
        });
    }
    if path == "/" || path == "/api/apps" {
        return Ok(text(StatusCode::OK, d.snapshot().await.to_string()));
    }
    Ok(text(StatusCode::NOT_FOUND, "Not found.\n"))
}

async fn handle_origin(d: Arc<Daemon>, req: Request<Incoming>) -> Result<Response<Out>, Infallible> {
    d.reload().await;
    let host = req.headers().get(HOST).and_then(|v| v.to_str().ok()).unwrap_or("").split(':').next().unwrap_or("").to_owned();
    let name = {
        let r = d.registry.lock().await;
        r.names().find(|n| r.get(n).is_some_and(|a| a.host == host)).map(str::to_owned)
    };
    let Some(name) = name else {
        return Ok(text(StatusCode::MISDIRECTED_REQUEST, "No app answers to that host.\n"));
    };
    let root = apps::app_dir(&d.data_dir, &name).join("public");
    let Some(candidate) = safe_join(&root, req.uri().path()) else {
        return Ok(text(StatusCode::NOT_FOUND, "Not found.\n"));
    };
    let file = if candidate.is_dir() { candidate.join("index.html") } else { candidate };
    Ok(match tokio::fs::read(&file).await {
        Ok(body) => {
            let kind = guess_type(&file);
            let mut r = Response::new(Full::new(Bytes::from(body)).map_err(|never| match never {}).boxed_unsync());
            r.headers_mut().insert(hyper::header::CONTENT_TYPE, hyper::header::HeaderValue::from_static(kind));
            r
        }
        Err(_) => text(StatusCode::NOT_FOUND, "Not found.\n"),
    })
}

/// Resolves `.` and `..` in `rel` against `root` without ever touching the filesystem, and
/// rejects anything that would land outside `root` once fully resolved — including a path that
/// wanders out and reconstructs its way back in by name, not only an immediate `../`. Deployed
/// content can still contain a symlink that itself points outside `public/`; that is the app
/// owner's own repository, not something a request's path can reach on its own.
fn safe_join(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut out = root.to_path_buf();
    for part in rel.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                if !out.pop() {
                    return None;
                }
            }
            p => out.push(p),
        }
    }
    out.starts_with(root).then_some(out)
}

fn guess_type(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js") => "text/javascript; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        _ => "application/octet-stream",
    }
}

async fn serve_on<F, Fut>(listener: TcpListener, handler: F)
where
    F: Fn(Request<Incoming>) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = Result<Response<Out>, Infallible>> + Send + 'static,
{
    let builder = Arc::new(auto::Builder::new(TokioExecutor::new()));
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            continue;
        };
        let (handler, builder) = (handler.clone(), builder.clone());
        tokio::spawn(async move {
            let service = service_fn(handler);
            let _ = builder.serve_connection(TokioIo::new(stream), service).await;
        });
    }
}

pub async fn run(daemon: Arc<Daemon>) -> Result<(), String> {
    daemon.resume_all().await;
    let public = TcpListener::bind(daemon.public_addr).await.map_err(|e| format!("cannot listen on {}: {e}", daemon.public_addr))?;
    let origin = TcpListener::bind(daemon.origin_addr).await.map_err(|e| format!("cannot listen on {}: {e}", daemon.origin_addr))?;
    if let Err(e) = std::fs::write(origin_record_path(&daemon.data_dir), daemon.origin_addr.to_string()) {
        // Not fatal to serving — it only means `courier app:audit` can't locate this origin on
        // its own and will say so; the automatic post-deploy audit is unaffected.
        eprintln!("warning: could not record the origin address for `app:audit`: {e}");
    }
    println!("courier");
    println!("  git + status   http://{}", daemon.public_addr);
    println!("  origin (local) http://{}", daemon.origin_addr);
    let d1 = daemon.clone();
    let d2 = daemon.clone();
    tokio::select! {
        _ = async { tokio::join!(serve_on(public, move |req| handle_public(d1.clone(), req)), serve_on(origin, move |req| handle_origin(d2.clone(), req))) } => {}
        () = asked_to_stop() => daemon.stop_all().await,
    }
    Ok(())
}

/// Ctrl-C, or the signal a service manager sends to stop a program.
async fn asked_to_stop() {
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
