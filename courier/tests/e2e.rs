//! The compiled program, pushed to with the real `git` command line client, the way an app
//! owner actually would.

use std::io::Read;
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

struct Daemon {
    child: std::process::Child,
    pub public: u16,
    pub origin: u16,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start(data_dir: &Path) -> Daemon {
    start_with(data_dir, "courier-is-not-wicketgate")
}

/// The real Wicketgate binary, built alongside this one in the same workspace — not on `PATH`,
/// so it's pointed at directly by its path in `target/`. `None` if it hasn't been built (e.g.
/// `cargo test -p courier` alone, without the rest of the workspace), so a test that needs it
/// can skip itself with a clear message instead of failing on an environment, not a code, gap.
fn real_wicketgate() -> Option<std::path::PathBuf> {
    let exe = if cfg!(windows) { "wicketgate.exe" } else { "wicketgate" };
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("target").join("debug").join(exe);
    path.exists().then_some(path)
}

fn start_with(data_dir: &Path, wicketgate_bin: &str) -> Daemon {
    let (public, origin) = (free_port(), free_port());
    let child = Command::new(env!("CARGO_BIN_EXE_courier"))
        .args(["--data-dir"])
        .arg(data_dir)
        .args(["serve", "--public", &format!("127.0.0.1:{public}"), "--origin", &format!("127.0.0.1:{origin}"), "--wicketgate", wicketgate_bin])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    while std::net::TcpStream::connect(("127.0.0.1", public)).is_err() {
        assert!(start.elapsed() < Duration::from_secs(10), "courier did not start");
        std::thread::sleep(Duration::from_millis(30));
    }
    Daemon { child, public, origin }
}

/// `courier app:create`, run once and torn down: it only needs to write the registry and the
/// bare repository, not keep anything running.
fn create_app(data_dir: &Path, name: &str, host: &str, public: u16) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_courier"))
        .args(["--data-dir"])
        .arg(data_dir)
        .args(["app:create", name, "--host", host, "--public", &format!("127.0.0.1:{public}")])
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .find_map(|l| l.trim().strip_prefix("git remote add courier http://"))
        .and_then(|r| r.split(':').nth(1))
        .and_then(|r| r.split('@').next())
        .map(str::to_owned)
        .expect("a token in the printed remote")
}

fn app_list(data_dir: &Path) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_courier")).args(["--data-dir"]).arg(data_dir).args(["app:list"]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn app_remove(data_dir: &Path, name: &str) {
    let out = Command::new(env!("CARGO_BIN_EXE_courier")).args(["--data-dir"]).arg(data_dir).args(["app:remove", name]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
}

fn app_audit(data_dir: &Path, name: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_courier")).args(["--data-dir"]).arg(data_dir).args(["app:audit", name]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn get(port: u16, path: &str, host: &str) -> (String, String) {
    use std::io::Write;
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    write!(s, "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").unwrap();
    let mut out = String::new();
    s.read_to_string(&mut out).unwrap();
    let (head, body) = out.split_once("\r\n\r\n").unwrap_or((out.as_str(), ""));
    (head.to_owned(), body.to_owned())
}

#[test]
fn a_real_git_push_builds_and_serves_a_static_site() {
    let data_dir = std::env::temp_dir().join(format!("courier-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data_dir);
    std::fs::create_dir_all(&data_dir).unwrap();
    let d = start(&data_dir);
    let token = create_app(&data_dir, "site", "site.example", d.public);

    // A real git client, pushing to Courier's smart-HTTP endpoint with the printed token.
    let work = data_dir.join("src-work");
    std::fs::create_dir_all(work.join("sub")).unwrap();
    std::fs::write(work.join("index.html"), "<p>hello from courier</p>").unwrap();
    std::fs::write(work.join("sub/a.txt"), "nested").unwrap();
    let git = |args: &[&str]| -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(&work)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "first"]);
    let remote = format!("http://site:{token}@127.0.0.1:{}/site.git", d.public);
    // Not `-q`: the post-receive hook's own output is what we're checking for here, and `-q`
    // would suppress the "remote: ..." lines git relays it as.
    let push_output = git(&["push", &remote, "main"]);
    // "deployed <sha>" when Wicketgate is on PATH, "not deployed: cannot run ..." when it isn't
    // (as here) — either way, this is the hook's own response reaching the push output, not a
    // silent success that hides whether the build actually ran.
    assert!(push_output.contains("remote:") && push_output.contains("eployed"), "the push itself should show the deploy result: {push_output}");

    // The push already waited for the hook above, so this should pass immediately; it polls
    // rather than asserting on the first try only so a slower deploy still gets a fair chance.
    let start = Instant::now();
    loop {
        let (h, body) = get(d.origin, "/", "site.example");
        if body.contains("hello from courier") {
            assert!(h.starts_with("HTTP/1.1 200"), "{h}");
            break;
        }
        assert!(start.elapsed() < Duration::from_secs(15), "never deployed: {h} {body}");
        std::thread::sleep(Duration::from_millis(100));
    }
    let (h, body) = get(d.origin, "/sub/a.txt", "site.example");
    assert!(h.starts_with("HTTP/1.1 200") && body == "nested", "{h} {body}");

    // Wrong credentials never reach git at all.
    let bad_remote = format!("http://site:wrong@127.0.0.1:{}/site.git", d.public);
    let out = Command::new("git").args(["ls-remote", &bad_remote]).output().unwrap();
    assert!(!out.status.success(), "a wrong token must not be accepted");

    // A host nothing answers to gets a clear response, not someone else's site.
    let (h, _) = get(d.origin, "/", "nobody.example");
    assert!(h.starts_with("HTTP/1.1 421"), "{h}");

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[test]
fn an_app_created_and_removed_while_the_daemon_runs_is_noticed_without_a_restart() {
    let data_dir = std::env::temp_dir().join(format!("courier-e2e-list-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data_dir);
    std::fs::create_dir_all(&data_dir).unwrap();
    let d = start(&data_dir);

    assert!(app_list(&data_dir).contains("no apps yet"));

    let token = create_app(&data_dir, "temp", "temp.example", d.public);
    let listing = app_list(&data_dir);
    assert!(listing.contains("temp") && listing.contains("temp.example"), "{listing}");

    // The already-running daemon never saw `app:create` run, so this only works if it reloads
    // the registry from disk on its own, which is the whole point of this test.
    let remote = format!("http://temp:{token}@127.0.0.1:{}/temp.git", d.public);
    let out = Command::new("git").args(["ls-remote", &remote]).output().unwrap();
    assert!(out.status.success(), "a freshly created app must be reachable without restarting courier: {}", String::from_utf8_lossy(&out.stderr));

    let app_dir = data_dir.join("apps").join("temp");
    assert!(app_dir.exists());
    app_remove(&data_dir, "temp");
    assert!(!app_dir.exists(), "app:remove must delete the app's own directory");
    assert!(app_list(&data_dir).contains("no apps yet"));

    // And the running daemon must stop trusting that token just as promptly.
    let out = Command::new("git").args(["ls-remote", &remote]).output().unwrap();
    assert!(!out.status.success(), "a removed app's token must stop working without restarting courier");

    let _ = std::fs::remove_dir_all(&data_dir);
}

/// The flagship integration this workspace exists for: Courier runs Wicketgate's own
/// `wicketgate-audit` against every app right after deploying it, through a *real* Wicketgate
/// process sitting in front, not a stand-in. Needs `cargo build -p wicketgate` to have run
/// first (CI always does; a lone `cargo test -p courier` on a fresh checkout might not have).
#[test]
fn a_deploy_is_audited_through_a_real_wicketgate_and_the_findings_are_real() {
    let Some(wicketgate_bin) = real_wicketgate() else {
        eprintln!("skipping: wicketgate binary not built; run `cargo build -p wicketgate` first");
        return;
    };
    let data_dir = std::env::temp_dir().join(format!("courier-e2e-audit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&data_dir);
    std::fs::create_dir_all(&data_dir).unwrap();
    let d = start_with(&data_dir, wicketgate_bin.to_str().unwrap());
    let token = create_app(&data_dir, "leaky", "leaky.example", d.public);

    // A site with two real, deliberate problems: a secrets file it should never have shipped,
    // and a script with something AWS-access-key-shaped sitting in it.
    let work = data_dir.join("src-work");
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("index.html"), "<html><script src=\"/app.js\"></script></html>").unwrap();
    std::fs::write(work.join("app.js"), "const apiKey = \"AKIAIOSFODNN7EXAMPLE\";").unwrap();
    std::fs::write(work.join(".env"), "DB_PASSWORD=hunter2courierintegrationtest").unwrap();
    let git = |args: &[&str]| -> String {
        let out = Command::new("git")
            .args(args)
            .current_dir(&work)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stderr).into_owned()
    };
    git(&["init", "-q", "-b", "main"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "first"]);
    let remote = format!("http://leaky:{token}@127.0.0.1:{}/leaky.git", d.public);
    let push_output = git(&["push", &remote, "main"]);
    assert!(push_output.contains("remote: deployed"), "a real wicketgate should be found and started: {push_output}");
    assert!(
        push_output.contains("audit:") && push_output.contains("finding") && !push_output.contains("audit: clean"),
        "the push should show that real problems were found, not just that a deploy happened: {push_output}"
    );

    // The same findings are reachable on demand, independent of the push that triggered them.
    let report = app_audit(&data_dir, "leaky");
    assert!(report.contains("/.env"), "{report}");
    assert!(report.contains("AKIA") && report.contains("…"), "a preview of the secret, not the whole thing: {report}");

    // The app's gate must not outlive what started it, or it keeps the port for good.
    let settings = std::fs::read_to_string(data_dir.join("apps").join("leaky").join("wicketgate.toml")).unwrap();
    let gate: u16 = settings.split("listen = \"127.0.0.1:").nth(1).and_then(|s| s.split('"').next()).unwrap().parse().unwrap();
    let start = Instant::now();
    while !answers(gate) {
        assert!(start.elapsed() < Duration::from_secs(10), "the gate on port {gate} never came up");
        std::thread::sleep(Duration::from_millis(50));
    }
    if cfg!(unix) {
        // What systemd does to stop a service.
        assert!(Command::new("kill").args(["-TERM", &d.child.id().to_string()]).status().unwrap().success());
    } else {
        // Windows has no such signal, so take the app away. The daemon notices on its next request.
        app_remove(&data_dir, "leaky");
        let _ = get(d.public, "/", "127.0.0.1");
    }
    let start = Instant::now();
    while answers(gate) {
        assert!(start.elapsed() < Duration::from_secs(10), "the gate on port {gate} is still running");
        std::thread::sleep(Duration::from_millis(50));
    }

    let _ = std::fs::remove_dir_all(&data_dir);
}

fn answers(port: u16) -> bool {
    std::net::TcpStream::connect(("127.0.0.1", port)).is_ok()
}
