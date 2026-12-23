//! Decoys: bait that only an attacker would use, and paths nobody honest asks for.
//!
//! A decoy never covers a real page. Every bait path is checked against the real site first;
//! Wicketgate only answers for it once the site itself has said 404. If the site ever answers
//! with real content there instead, that is not something to decoy, it is a leak to report.
//!
//! Bait "secrets" are a short sealed token, minted fresh every time and verified without being
//! stored anywhere. Seeing the same token again, on any request to any path, is proof enough
//! that whoever is asking took something they found and tried to use it.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, KeyInit, Mac};
use http_body_util::{BodyExt, Limited};
use hyper::HeaderMap;
use hyper::body::{Bytes, Incoming};
use hyper::header::{AUTHORIZATION, COOKIE};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use sha2::Sha256;

use crate::engine::Engine;

const NONCE_LEN: usize = 10;
const MAC_LEN: usize = 8;
const AGENT: &str = concat!("wicketgate/", env!("CARGO_PKG_VERSION"));
/// How often a path's "is this safe to decoy" answer is checked again.
const RECHECK: Duration = Duration::from_secs(6 * 3600);
const MAX_FORM_BYTES: usize = 8 * 1024;

/// What Wicketgate serves at a bait path, once the real site has said it has nothing there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A secrets file: `.env`, cloud credentials, a private key.
    Secret,
    /// A backup or database dump.
    Backup,
    /// A login form, worth a small reply.
    Login,
    /// Nothing to serve but a 404-shaped page; only its address is bait.
    Trap,
    /// The hidden link on the waiting page: found only by something that reads every `href` on
    /// a page without rendering it.
    RobotsTrap,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::Secret => "secret",
            Self::Backup => "backup",
            Self::Login => "login",
            Self::Trap => "trap",
            Self::RobotsTrap => "robots-trap",
        }
    }
}

/// Paths real visitors never ask for on purpose. Checked against the real site before use,
/// so a site that already has something real at one of these keeps it.
pub const BAIT_PATHS: &[(&str, Kind)] = &[
    ("/.env", Kind::Secret),
    ("/.env.local", Kind::Secret),
    ("/.env.production", Kind::Secret),
    ("/.env.backup", Kind::Secret),
    ("/.git/config", Kind::Secret),
    ("/.git/HEAD", Kind::Secret),
    ("/.aws/credentials", Kind::Secret),
    ("/.ssh/id_rsa", Kind::Secret),
    ("/.docker/config.json", Kind::Secret),
    ("/config.php.bak", Kind::Backup),
    ("/config.php.old", Kind::Backup),
    ("/config.json.bak", Kind::Backup),
    ("/backup.sql", Kind::Backup),
    ("/backup.zip", Kind::Backup),
    ("/database.sql", Kind::Backup),
    ("/dump.sql", Kind::Backup),
    ("/wp-login.php", Kind::Login),
    ("/wp-admin/", Kind::Login),
    ("/administrator/index.php", Kind::Login),
    ("/phpmyadmin/", Kind::Login),
    ("/admin/login", Kind::Login),
    ("/xmlrpc.php", Kind::Trap),
    ("/server-status", Kind::Trap),
    ("/.DS_Store", Kind::Trap),
];

/// Mints and checks bait values. Nothing it hands out is ever written down: a value that
/// verifies is proof by itself.
pub struct Baiter {
    key: [u8; 32],
    /// Derived once from the key, so it is a different path on every site, not one fixed name
    /// every install shares that a crawler could learn to skip.
    trap: String,
}

impl Baiter {
    pub fn new(key: [u8; 32]) -> Self {
        let mut m = Hmac::<Sha256>::new_from_slice(&key).expect("any key length works");
        m.update(b"robots-trap");
        let tag = m.finalize().into_bytes();
        let trap = format!("/t-{}", URL_SAFE_NO_PAD.encode(&tag[..6]));
        Self { key, trap }
    }

    /// The one path only a hidden link, never a visible one, ever names.
    pub fn trap_path(&self) -> &str {
        &self.trap
    }

    fn mac(&self, nonce: &[u8]) -> Hmac<Sha256> {
        let mut m = Hmac::<Sha256>::new_from_slice(&self.key).expect("any key length works");
        m.update(b"bait");
        m.update(nonce);
        m
    }

    /// A fresh value that looks like a real secret and verifies only against this server.
    /// Different every time, so one fixed string never ends up on a blocklist.
    pub fn mint(&self) -> String {
        let mut nonce = [0u8; NONCE_LEN];
        getrandom::fill(&mut nonce).expect("the system provides randomness");
        let mac = self.mac(&nonce).finalize().into_bytes();
        let mut body = nonce.to_vec();
        body.extend_from_slice(&mac[..MAC_LEN]);
        format!("wk_{}", URL_SAFE_NO_PAD.encode(body))
    }

    /// Whether `candidate` is exactly a value this server minted.
    pub fn verify(&self, candidate: &str) -> bool {
        let Some(rest) = candidate.strip_prefix("wk_") else { return false };
        let Ok(raw) = URL_SAFE_NO_PAD.decode(rest) else { return false };
        if raw.len() != NONCE_LEN + MAC_LEN {
            return false;
        }
        let (nonce, mac) = raw.split_at(NONCE_LEN);
        self.mac(nonce).verify_truncated_left(mac).is_ok()
    }

    /// Whether a bait value appears anywhere inside a larger piece of text: a header value,
    /// a submitted form field, a cookie. The server never stores which one it handed out, so
    /// any value that verifies counts, wherever it turns up.
    pub fn find_in(&self, text: &str) -> bool {
        text.split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-').any(|tok| tok.starts_with("wk_") && self.verify(tok))
    }

    /// Whether any header a visitor controls carries a bait value back to us: a stolen key
    /// tried as a bearer token, or planted inside a cookie.
    pub fn reused_in(&self, headers: &HeaderMap) -> bool {
        headers.get_all(AUTHORIZATION).iter().chain(headers.get_all(COOKIE).iter()).filter_map(|v| v.to_str().ok()).any(|v| self.find_in(v))
    }
}

/// A path's status: has the real site been asked, and did it have something real there.
#[derive(Clone, Copy, Debug)]
struct Checked {
    safe: bool,
    at: std::time::Instant,
}

/// What has been learned about every bait path on this site.
#[derive(Default)]
pub struct Checker {
    paths: std::sync::Mutex<HashMap<&'static str, Checked>>,
}

impl Checker {
    /// Whether `path` is confirmed safe to decoy right now. Unknown or unsafe paths are
    /// never decoyed: the request goes to the real site as it always would.
    pub fn safe(&self, path: &'static str) -> bool {
        let paths = self.paths.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        paths.get(path).is_some_and(|c| c.safe)
    }

    fn mark(&self, path: &'static str, safe: bool) {
        let mut paths = self.paths.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        paths.insert(path, Checked { safe, at: std::time::Instant::now() });
    }

    fn due(&self, path: &'static str) -> bool {
        let paths = self.paths.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        paths.get(path).is_none_or(|c| c.at.elapsed() > RECHECK)
    }
}

/// One decoy page served, for the dashboard's recent list.
#[derive(Clone, serde::Serialize)]
pub struct Hit {
    pub at: u64,
    pub kind: &'static str,
    pub path: String,
}

/// What the decoys have found and caught so far.
#[derive(Default)]
pub struct Decoys {
    served: HashMap<&'static str, u64>,
    pub caught: u64,
    leaks: Vec<(String, u16)>,
    recent: VecDeque<Hit>,
}

impl Decoys {
    pub fn serve(&mut self, at: u64, kind: Kind, path: &str) {
        *self.served.entry(kind.name()).or_default() += 1;
        if self.recent.len() == 20 {
            self.recent.pop_front();
        }
        self.recent.push_back(Hit { at, kind: kind.name(), path: path.to_owned() });
    }

    pub fn catch(&mut self) {
        self.caught += 1;
    }

    /// The real site answered where a decoy was expected to be safe: not something to decoy,
    /// and worth telling the owner about.
    pub fn leak(&mut self, path: &str, status: u16) {
        if !self.leaks.iter().any(|(p, _)| p == path) {
            self.leaks.push((path.to_owned(), status));
        }
    }

    /// How many of each kind have been served, for `/metrics`.
    pub fn served(&self) -> impl Iterator<Item = (&'static str, u64)> + '_ {
        self.served.iter().map(|(k, n)| (*k, *n))
    }

    /// Paths where the real site itself answered, not a decoy.
    pub fn leaks(&self) -> &[(String, u16)] {
        &self.leaks
    }

    pub fn snapshot(&self) -> serde_json::Value {
        serde_json::json!({
            "served": self.served,
            "caught": self.caught,
            "leaks": self.leaks,
            "recent": self.recent.iter().rev().collect::<Vec<_>>(),
        })
    }
}

/// Finds `path` under `base` (e.g. `http://127.0.0.1:3000`). `None` means the site could not
/// be reached at all, which decides nothing either way.
async fn probe(client: &Client<HttpConnector, http_body_util::Empty<Bytes>>, base: &str, path: &str) -> Option<(u16, bool)> {
    let req = hyper::Request::get(format!("{base}{path}")).header("user-agent", AGENT).body(http_body_util::Empty::new()).ok()?;
    let work = async {
        let res = client.request(req).await.ok()?;
        let status = res.status().as_u16();
        let html = res.headers().get(hyper::header::CONTENT_TYPE).is_some_and(|v| v.as_bytes().starts_with(b"text/html"));
        Some((status, html))
    };
    tokio::time::timeout(Duration::from_secs(10), work).await.ok().flatten()
}

/// Checks every bait path against the real site, on a loop. A path the site answers with 404
/// becomes safe to decoy. A path the site answers with something real that is not HTML is a
/// leak, reported on the dashboard, and never decoyed.
pub async fn patrol(engine: Arc<Engine>) {
    let client: Client<HttpConnector, http_body_util::Empty<Bytes>> = Client::builder(TokioExecutor::new()).build(HttpConnector::new());
    let base = engine.config.upstream.clone();
    loop {
        for (path, _) in BAIT_PATHS {
            if !engine.decoy_checker().due(path) {
                continue;
            }
            match probe(&client, &base, path).await {
                Some((404, _)) => engine.decoy_checker().mark(path, true),
                Some((status, html)) if (200..300).contains(&status) && !html => {
                    engine.decoy_checker().mark(path, false);
                    engine.note_leak(path, status);
                }
                Some(_) => engine.decoy_checker().mark(path, false),
                None => {}
            }
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
}

fn kind_for(path: &str) -> Option<(&'static str, Kind)> {
    BAIT_PATHS.iter().find(|(p, _)| p.eq_ignore_ascii_case(path)).copied()
}

/// What a decoy serves for `path`, and whether the real site has confirmed it is safe to.
pub fn lookup(path: &str, checker: &Checker) -> Option<Kind> {
    let (canon, kind) = kind_for(path)?;
    checker.safe(canon).then_some(kind)
}

fn text(body: String) -> hyper::Response<crate::proxy::Out> {
    crate::proxy::respond(hyper::StatusCode::OK, "text/plain; charset=utf-8", body)
}

fn html(body: String) -> hyper::Response<crate::proxy::Out> {
    crate::proxy::respond(hyper::StatusCode::OK, "text/html; charset=utf-8", body)
}

/// A plain-looking page. No branding: a convincing decoy cannot say what it is.
const LOGIN_FORM: &str = r#"<!doctype html><html><head><meta charset="utf-8"><title>Admin Login</title></head>
<body><h2>Admin Login</h2><form method="post"><p>Username <input name="username"></p>
<p>Password <input name="password" type="password"></p><p><button type="submit">Log in</button></p></form></body></html>"#;

fn console_page(bait: &str, next: &str) -> String {
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Dashboard</title></head><body><h2>Welcome back</h2>\
<p>Session restored.</p><table><tr><td>API key</td><td><code>{bait}</code></td></tr></table>\
<p><a href=\"{next}\">Latest backup</a></p></body></html>"
    )
}

/// The GET reply for a bait path, with a freshly minted secret where one fits.
pub fn get(kind: Kind, baiter: &Baiter) -> hyper::Response<crate::proxy::Out> {
    match kind {
        Kind::Secret => text(format!("DB_HOST=127.0.0.1\nDB_USER=root\nDB_PASSWORD={}\nAWS_SECRET_ACCESS_KEY={}\n", baiter.mint(), baiter.mint())),
        Kind::Backup => text(format!("-- dump\nINSERT INTO users (email, token) VALUES ('admin@example.com', '{}');\n", baiter.mint())),
        Kind::Login => html(LOGIN_FORM.to_owned()),
        Kind::Trap => crate::proxy::respond(hyper::StatusCode::NOT_FOUND, "text/plain; charset=utf-8", "Not found.\n"),
        Kind::RobotsTrap => html(crate::page::crawl_politely()),
    }
}

/// The reply to a POST on a login decoy: always "succeeds", and hands over something else
/// worth trying elsewhere. What was typed is never kept, only that something was submitted.
pub async fn post_login(body: Incoming, baiter: &Baiter) -> hyper::Response<crate::proxy::Out> {
    let _ = Limited::new(body, MAX_FORM_BYTES).collect().await;
    html(console_page(&baiter.mint(), "/backup.sql"))
}

#[cfg(test)]
mod tests {
    use std::ops::Not;

    use super::*;

    #[test]
    fn a_minted_value_verifies_and_nothing_else_does() {
        let b = Baiter::new([7; 32]);
        let v = b.mint();
        assert!(v.starts_with("wk_"));
        assert!(b.verify(&v));
        assert!(Baiter::new([9; 32]).verify(&v).not());
        assert!(b.verify("wk_not-even-close").not());
        assert!(b.verify("sk_live_realkeyfromsomeoneelse").not());
    }

    #[test]
    fn two_mints_never_match() {
        let b = Baiter::new([1; 32]);
        assert_ne!(b.mint(), b.mint());
    }

    #[test]
    fn a_bait_value_is_found_wherever_it_sits() {
        let b = Baiter::new([3; 32]);
        let v = b.mint();
        assert!(b.find_in(&format!("Bearer {v}")));
        assert!(b.find_in(&format!("session=abc; wicket={v}")));
        assert!(b.find_in("Bearer sk_live_somethingelse").not());
    }

    #[test]
    fn headers_carrying_a_bait_value_are_caught() {
        let b = Baiter::new([4; 32]);
        let v = b.mint();
        let mut h = HeaderMap::new();
        h.insert(AUTHORIZATION, format!("Bearer {v}").parse().unwrap());
        assert!(b.reused_in(&h));
        let mut clean = HeaderMap::new();
        clean.insert(AUTHORIZATION, "Bearer sk_live_real".parse().unwrap());
        assert!(b.reused_in(&clean).not());
    }

    #[test]
    fn a_path_is_not_decoyed_until_confirmed_safe() {
        let c = Checker::default();
        assert_eq!(lookup("/.env", &c), None);
        c.mark("/.env", true);
        assert_eq!(lookup("/.env", &c), Some(Kind::Secret));
        c.mark("/.env", false);
        assert_eq!(lookup("/.env", &c), None, "a real answer withdraws the decoy");
    }

    #[test]
    fn matching_is_exact_and_case_insensitive() {
        assert_eq!(kind_for("/.ENV").map(|(_, k)| k), Some(Kind::Secret));
        assert_eq!(kind_for("/.env/nested"), None);
        assert_eq!(kind_for("/env"), None);
    }

    #[test]
    fn a_fresh_checker_rechecks_everything_at_once() {
        let c = Checker::default();
        assert!(c.due("/.env"));
        c.mark("/.env", true);
        assert!(!c.due("/.env"), "just checked");
    }
}
