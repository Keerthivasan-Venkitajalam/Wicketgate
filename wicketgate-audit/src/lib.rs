//! A one-shot, read-only scan for the kind of exposure that lets someone reverse-engineer or
//! raid a site you own: bait paths that answer with real content instead of a 404, security
//! headers a browser would otherwise rely on, source maps that hand back the original source,
//! and secrets shipped straight to the browser.
//!
//! This is the scan behind Wicketgate's own `wicketgate audit` command, pulled out into its own
//! crate so anything else that deploys or operates a site — [Courier](https://github.com/Keerthivasan-Venkitajalam/Wicketgate/tree/main/courier)
//! runs it against every app right after a deploy — can call the exact same check as a library,
//! rather than shelling out to the CLI and parsing its text output.
//!
//! This is not `decoy::patrol` in the main `wicketgate` crate, which runs continuously inside
//! the proxy and only decides what is safe to decoy. `run` here is a single pass against a site
//! you already operate: it fetches the home page (reading the secrets in its inline scripts too),
//! the known bait paths, and up to 20 same-origin scripts, and never follows a link anywhere else.

use std::fmt::Write as _;
use std::time::Duration;

use futures_util::future::join_all;
use http_body_util::{BodyExt, Empty, Limited};
use hyper::body::Bytes;
use hyper::header::CONTENT_TYPE;
use hyper::{HeaderMap, Request, Uri};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use serde::Serialize;

const AGENT: &str = concat!("wicketgate-audit/", env!("CARGO_PKG_VERSION"));
const TIMEOUT: Duration = Duration::from_secs(5);
/// A script this large is not going to be read line by line anyway.
const MAX_BYTES: usize = 2 * 1024 * 1024;
const MAX_SCRIPTS: usize = 20;

/// Paths real visitors never ask for on purpose. Kept in sync by hand with the path half of
/// `wicketgate`'s own `decoy::BAIT_PATHS`, which pairs each one with what to serve a crawler
/// that uses it; this crate only needs to know whether the real site already answers for one.
const BAIT_PATHS: &[&str] = &[
    "/.env",
    "/.env.local",
    "/.env.production",
    "/.env.backup",
    "/.git/config",
    "/.git/HEAD",
    "/.aws/credentials",
    "/.ssh/id_rsa",
    "/.docker/config.json",
    "/config.php.bak",
    "/config.php.old",
    "/config.json.bak",
    "/backup.sql",
    "/backup.zip",
    "/database.sql",
    "/dump.sql",
    "/wp-login.php",
    "/wp-admin/",
    "/administrator/index.php",
    "/phpmyadmin/",
    "/admin/login",
    "/xmlrpc.php",
    "/server-status",
    "/.DS_Store",
];

#[derive(Debug, Serialize)]
pub struct Leak {
    pub path: &'static str,
    pub status: u16,
}

#[derive(Debug, Serialize)]
pub struct HeaderCheck {
    pub name: &'static str,
    pub present: bool,
    /// False for Strict-Transport-Security on a plain http target: a browser ignores it there,
    /// so its absence is not a finding.
    pub applicable: bool,
}

#[derive(Debug, Serialize)]
pub struct ExposedMap {
    pub script: String,
    pub map: String,
}

#[derive(Debug, Serialize)]
pub struct SecretFinding {
    pub script: String,
    pub kind: String,
    /// First and last four characters only: enough to find the thing again, not enough to use
    /// it, and not something to leave sitting in a terminal's scrollback.
    pub preview: String,
}

/// An external script or stylesheet loaded in a way a browser can't protect: without Subresource
/// Integrity, or over plain http on an https page.
#[derive(Debug, Serialize)]
pub struct Subresource {
    pub url: String,
    /// "script" or "stylesheet".
    pub kind: &'static str,
    pub issue: &'static str,
}

/// A cookie the home page sets without the attributes that keep it from being read by script or
/// sent cross-site.
#[derive(Debug, Serialize)]
pub struct CookieIssue {
    pub name: String,
    /// The protective attributes left off: any of "Secure", "HttpOnly", "SameSite".
    pub missing: Vec<&'static str>,
}

/// Server software naming its own version in a response header — a free hint to an attacker about
/// which known vulnerabilities to try.
#[derive(Debug, Serialize)]
pub struct Disclosure {
    /// "Server" or "X-Powered-By".
    pub header: &'static str,
    pub value: String,
}

/// A directive inside a Content-Security-Policy that is present but weak enough to undercut the
/// header it sits in. Only ever reported when a CSP is actually set — a site with no CSP at all is
/// already covered by `header_checks`, not here.
#[derive(Debug, Serialize)]
pub struct CspWeakness {
    /// The directive at fault: "script-src" or "default-src".
    pub directive: &'static str,
    /// What is wrong with it: "allows 'unsafe-inline'", "allows 'unsafe-eval'", or "uses a bare
    /// * source".
    pub issue: &'static str,
}

/// A Strict-Transport-Security header that is present but weaker than it should be: too short a
/// `max-age`, or no `includeSubDomains`. Only reported when the header is actually set and the
/// target is https — its absence (or presence over plain http, where a browser ignores it) is a
/// matter for `header_checks`, not here.
#[derive(Debug, Serialize)]
pub struct HstsWeakness {
    pub issue: &'static str,
}

/// A security header that is set but to a value a browser treats as no protection at all, such as
/// X-Content-Type-Options set to anything other than `nosniff`. This is a separate finding from
/// the header being absent, which `header_checks` already reports.
#[derive(Debug, Serialize)]
pub struct WeakHeaderValue {
    pub header: &'static str,
    pub value: String,
    /// The one value the header has to carry to do its job.
    pub expected: &'static str,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub target: String,
    pub root_reachable: bool,
    pub root_error: Option<String>,
    pub leaks: Vec<Leak>,
    pub leaks_checked: usize,
    pub leaks_skipped: usize,
    pub headers: Vec<HeaderCheck>,
    pub csp_weaknesses: Vec<CspWeakness>,
    pub hsts_weaknesses: Vec<HstsWeakness>,
    pub weak_header_values: Vec<WeakHeaderValue>,
    pub cookies: Vec<CookieIssue>,
    pub disclosures: Vec<Disclosure>,
    pub subresources: Vec<Subresource>,
    pub scripts_found: usize,
    pub scripts_checked: usize,
    pub scripts_skipped: usize,
    pub exposed_maps: Vec<ExposedMap>,
    pub secrets: Vec<SecretFinding>,
}

impl Report {
    /// Whether this report found anything worth a human's attention: a real leak, a missing
    /// applicable header, a header set to a value that does nothing, a weak CSP or HSTS, an exposed
    /// source map, or a secret-shaped value. Used by callers like Courier that want one yes/no to
    /// fold into a short status line, without restating every field `describe` already lays out in
    /// full.
    pub fn is_clean(&self) -> bool {
        self.root_reachable
            && self.leaks.is_empty()
            && self.exposed_maps.is_empty()
            && self.secrets.is_empty()
            && self.cookies.is_empty()
            && self.disclosures.is_empty()
            && self.subresources.is_empty()
            && self.csp_weaknesses.is_empty()
            && self.hsts_weaknesses.is_empty()
            && self.weak_header_values.is_empty()
            && self.headers.iter().all(|h| h.present || !h.applicable)
    }

    /// How many individual things were found, across leaks, missing headers, weak header values,
    /// weak CSP and HSTS directives, exposed maps and secrets — for a one-line count rather than
    /// the full `describe` report.
    pub fn finding_count(&self) -> usize {
        self.leaks.len()
            + self.headers.iter().filter(|h| h.applicable && !h.present).count()
            + self.cookies.len()
            + self.disclosures.len()
            + self.subresources.len()
            + self.exposed_maps.len()
            + self.secrets.len()
            + self.csp_weaknesses.len()
            + self.hsts_weaknesses.len()
            + self.weak_header_values.len()
    }
}

struct Fetched {
    status: u16,
    headers: HeaderMap,
    body: Bytes,
}

enum AnyClient {
    Http(Client<HttpConnector, Empty<Bytes>>),
    Https(Client<HttpsConnector<HttpConnector>, Empty<Bytes>>),
}

impl AnyClient {
    fn for_target(base: &str) -> Result<Self, String> {
        if base.starts_with("https://") {
            let connector = HttpsConnectorBuilder::new()
                .with_provider_and_webpki_roots(tls())
                .expect("the built-in TLS settings are valid")
                .https_only()
                .enable_http1()
                .build();
            Ok(Self::Https(Client::builder(TokioExecutor::new()).build(connector)))
        } else {
            Ok(Self::Http(Client::builder(TokioExecutor::new()).build(HttpConnector::new())))
        }
    }
}

/// Only scanning the target's own pages, so the simpler provider without post-quantum key
/// exchange is enough here too (see `wicketgate`'s own `fetch::tls`, which this copies).
#[allow(deprecated)]
fn tls() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

async fn get(client: &AnyClient, url: &str, host_override: Option<&str>) -> Option<Fetched> {
    let uri: Uri = url.parse().ok()?;
    let mut builder = Request::get(uri).header("user-agent", AGENT);
    if let Some(host) = host_override {
        builder = builder.header(hyper::header::HOST, host);
    }
    let req = builder.body(Empty::<Bytes>::new()).ok()?;
    let work = async move {
        let res = match client {
            AnyClient::Http(c) => c.request(req).await.ok()?,
            AnyClient::Https(c) => c.request(req).await.ok()?,
        };
        let status = res.status().as_u16();
        let headers = res.headers().clone();
        let body = Limited::new(res.into_body(), MAX_BYTES).collect().await.ok()?.to_bytes();
        Some(Fetched { status, headers, body })
    };
    tokio::time::timeout(TIMEOUT, work).await.ok().flatten()
}

fn is_html(headers: &HeaderMap) -> bool {
    headers.get(CONTENT_TYPE).is_some_and(|v| v.as_bytes().starts_with(b"text/html"))
}

fn base_url(target: &str) -> Result<String, String> {
    if !target.starts_with("http://") && !target.starts_with("https://") {
        return Err(format!("\"{target}\" must start with http:// or https://"));
    }
    Ok(target.trim_end_matches('/').to_owned())
}

/// `scheme://host[:port]` for same-origin comparisons; `None` if `base` has no host.
fn origin_of(base: &str) -> Option<String> {
    let uri: Uri = base.parse().ok()?;
    Some(format!("{}://{}", uri.scheme_str()?, uri.authority()?.as_str()))
}

fn scheme_of(origin: &str) -> &str {
    origin.split("://").next().unwrap_or("http")
}

/// Resolves `path.join(rel)` the way a browser would, including `.` and `..`.
fn resolve_rel(base_path: &str, rel: &str) -> String {
    let dir_end = base_path.rfind('/').map_or(0, |i| i + 1);
    normalize(&format!("{}{rel}", &base_path[..dir_end]))
}

fn normalize(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s),
        }
    }
    format!("/{}", out.join("/"))
}

/// Where `rel` (a script `src`, or the name in a `sourceMappingURL` comment) points, if that is
/// on the same origin as `origin` and so worth fetching ourselves. `base_path` is the path of
/// the page or script `rel` was found in, for resolving a relative reference.
fn resolve_same_origin(rel: &str, origin: &str, base_path: &str) -> Option<String> {
    if rel.is_empty() || rel.starts_with("data:") {
        return None;
    }
    let absolute = if let Some(rest) = rel.strip_prefix("//") {
        format!("{}:{rest}", scheme_of(origin))
    } else if rel.starts_with("http://") || rel.starts_with("https://") {
        rel.to_owned()
    } else if let Some(stripped) = rel.strip_prefix('/') {
        format!("{origin}/{stripped}")
    } else {
        format!("{origin}{}", resolve_rel(base_path, rel))
    };
    let uri: Uri = absolute.parse().ok()?;
    if format!("{}://{}", uri.scheme_str()?, uri.authority()?.as_str()) != origin {
        return None;
    }
    let path = uri.path();
    Some(if path.is_empty() { "/".to_owned() } else { path.to_owned() })
}

/// Same-origin `<script src="...">` references, found by a plain string scan rather than a real
/// HTML parser. That means a script tag split across a template, or one built by JavaScript
/// after the page loads, is missed; it also means a `src=` that happens to sit inside an
/// attribute value or a comment could be picked up. Good enough to point at real scripts on a
/// page that was not trying to hide them, not a substitute for rendering the page.
fn script_srcs(html: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("<script") {
        let tag_start = pos + rel;
        let Some(end_rel) = lower[tag_start..].find('>') else { break };
        let tag = &html[tag_start..tag_start + end_rel];
        if let Some(src) = find_src(tag) {
            out.push(src);
        }
        pos = tag_start + end_rel + 1;
    }
    out
}

/// The text content of each inline `<script>` on the page: the ones with no `src`, whose body
/// sits between the opening and closing tags. External scripts (`<script src="...">`) are fetched
/// and scanned on their own; this is what catches a secret written straight into the page — an
/// inline `<script>window.STRIPE_KEY = "..."</script>`, or a server-rendered JSON config block
/// such as Next.js's `__NEXT_DATA__` — which the external-script scan never sees.
///
/// The same crude, parser-free scan as `script_srcs`, with the same blind spots: a `>` inside an
/// attribute value ends the opening tag early, a `</script>` inside a string literal ends the body
/// early, and a script element assembled by other script after load is not here to be read. Good
/// enough to read a secret that was written into the page, not a substitute for rendering it.
fn inline_scripts(html: &str) -> Vec<&str> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find("<script") {
        let tag_start = pos + rel;
        let Some(open_end_rel) = lower[tag_start..].find('>') else { break };
        let open_end = tag_start + open_end_rel;
        let tag = &html[tag_start..open_end];
        let body_start = open_end + 1;
        let Some(close_rel) = lower[body_start..].find("</script") else { break };
        let close = body_start + close_rel;
        if find_src(tag).is_none() {
            let body = &html[body_start..close];
            if !body.trim().is_empty() {
                out.push(body);
            }
        }
        pos = close + "</script".len();
    }
    out
}

/// The value of a `src` attribute in one tag.
fn find_src(tag: &str) -> Option<String> {
    find_attr(tag, "src")
}

/// The value of attribute `name` (lowercase) in one opening tag, using a leading-whitespace
/// boundary so `data-src=` is not mistaken for `src=`. The same crude single-tag scan `find_src`
/// used, generalized so the subresource checks can also read `href`, `rel` and `integrity`.
fn find_attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let needle = format!("{name}=");
    let mut from = 0;
    while let Some(rel) = lower[from..].find(&needle) {
        let at = from + rel;
        let boundary = tag[..at].chars().next_back().is_none_or(|c| c.is_whitespace());
        if boundary {
            let rest = &tag[at + needle.len()..];
            let mut chars = rest.chars();
            if let Some(q) = chars.next() {
                if q == '"' || q == '\'' {
                    let body = chars.as_str();
                    if let Some(end) = body.find(q) {
                        return Some(body[..end].to_owned());
                    }
                } else {
                    let end = rest.find(|c: char| c.is_whitespace() || c == '>').unwrap_or(rest.len());
                    return Some(rest[..end].to_owned());
                }
            }
        }
        from = at + needle.len();
    }
    None
}

/// Each `<name…>` opening tag's text (from `<` up to just before `>`), by the same plain scan
/// `script_srcs` uses, with the same blind spots.
fn opening_tags<'a>(html: &'a str, name: &str) -> Vec<&'a str> {
    let lower = html.to_ascii_lowercase();
    let open = format!("<{name}");
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(rel) = lower[pos..].find(&open) {
        let tag_start = pos + rel;
        let Some(end_rel) = lower[tag_start..].find('>') else { break };
        out.push(&html[tag_start..tag_start + end_rel]);
        pos = tag_start + end_rel + 1;
    }
    out
}

/// The name in a trailing `//# sourceMappingURL=...` (or the older `//@`, or a block-comment
/// form), if there is one. Minifiers put this on its own last line, so the last match in the
/// file is taken.
fn source_map_name(js: &str) -> Option<&str> {
    let marker = "sourceMappingURL=";
    let idx = js.rfind(marker)?;
    let rest = &js[idx + marker.len()..];
    let end = rest.find(|c: char| c.is_whitespace()).unwrap_or(rest.len());
    let name = rest[..end].trim_end_matches("*/").trim();
    (!name.is_empty()).then_some(name)
}

/// Whether the source map a script points to is actually fetchable. A `data:` URL is already
/// embedded in the script itself, so it counts as exposed without a fetch.
async fn exposed_map(client: &AnyClient, base: &str, origin: &str, script_path: &str, js: &str, host_override: Option<&str>) -> Option<String> {
    let name = source_map_name(js)?;
    if name.starts_with("data:") {
        return Some("inline (data: URL in the script itself)".to_owned());
    }
    let map_path = resolve_same_origin(name, origin, script_path)?;
    let f = get(client, &format!("{base}{map_path}"), host_override).await?;
    (200..300).contains(&f.status).then_some(map_path)
}

fn is_boundary(c: Option<char>) -> bool {
    !c.is_some_and(|c| c.is_ascii_alphanumeric())
}

/// Every run of exactly `run_len` characters passing `valid` right after `prefix`, with a
/// non-alphanumeric (or nothing) on both sides so a key is not reported as a substring of a
/// longer token.
fn find_fixed_run(text: &str, prefix: &str, run_len: usize, valid: impl Fn(char) -> bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = text[from..].find(prefix) {
        let start = from + rel;
        let rest = &text[start + prefix.len()..];
        let mut chars = rest.chars();
        let run: String = chars.by_ref().take(run_len).collect();
        if is_boundary(text[..start].chars().next_back()) && run.chars().count() == run_len && run.chars().all(&valid) && is_boundary(chars.next()) {
            out.push(format!("{prefix}{run}"));
        }
        from = start + prefix.len();
    }
    out
}

/// Every run of at least `min_len` characters passing `valid` right after `prefix`, as long as
/// it is not itself glued to the end of a longer such run.
fn find_min_run(text: &str, prefix: &str, min_len: usize, valid: impl Fn(char) -> bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = text[from..].find(prefix) {
        let start = from + rel;
        let rest = &text[start + prefix.len()..];
        let run: String = rest.chars().take_while(|&c| valid(c)).collect();
        if is_boundary(text[..start].chars().next_back()) && run.chars().count() >= min_len {
            out.push(format!("{prefix}{run}"));
        }
        from = start + prefix.len();
    }
    out
}

/// AWS access key IDs: real ones, minted by AWS, always look exactly like this. A false
/// positive here would need another system to independently invent the same `AKIA` + 16
/// uppercase letters and digits by chance.
fn find_aws_keys(text: &str) -> Vec<String> {
    find_fixed_run(text, "AKIA", 16, |c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

/// Google API keys: `AIza` followed by 35 characters. The same shape can appear in a key that
/// was already revoked or was never usable outside its configured referrers, so finding one is
/// a reason to check, not proof of a working credential.
fn find_google_keys(text: &str) -> Vec<String> {
    find_fixed_run(text, "AIza", 35, |c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Stripe live secret keys. `sk_test_` keys are deliberately not flagged: they only work in
/// Stripe's sandbox, so shipping one to the browser is not the same kind of mistake.
fn find_stripe_keys(text: &str) -> Vec<String> {
    find_min_run(text, "sk_live_", 20, |c| c.is_ascii_alphanumeric())
}

/// GitHub tokens: classic and fine-grained personal access tokens, OAuth, app and refresh
/// tokens all share this shape, a fixed prefix naming the kind followed by a fixed-length run
/// of letters, digits and underscores that only GitHub's own servers mint.
fn find_github_tokens(text: &str) -> Vec<String> {
    let body = |c: char| c.is_ascii_alphanumeric() || c == '_';
    ["ghp_", "gho_", "ghu_", "ghs_", "ghr_"]
        .iter()
        .flat_map(|p| find_fixed_run(text, p, 36, body))
        .chain(find_fixed_run(text, "github_pat_", 82, body))
        .collect()
}

/// Slack bot, user, app, legacy and refresh tokens: `xox` plus a kind letter and a dash, then a
/// long run of the letters, digits and dashes Slack's own servers mint. The exact length is not
/// published and has changed before, so this only asks for "long enough to not be a coincidence"
/// rather than an exact size, the way the other signatures here do.
fn find_slack_tokens(text: &str) -> Vec<String> {
    let body = |c: char| c.is_ascii_alphanumeric() || c == '-';
    ["xoxb-", "xoxp-", "xoxa-", "xoxr-", "xoxs-"].iter().flat_map(|p| find_min_run(text, p, 20, body)).collect()
}

/// A PEM private key header, e.g. `-----BEGIN RSA PRIVATE KEY-----`. This only catches a key
/// that was pasted into the bundle in text form; one baked into a binary or compiled asset
/// looks nothing like this and will not be found.
fn find_pem_headers(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = text[from..].find("-----BEGIN") {
        let start = from + rel;
        let mut window_end = (start + 80).min(text.len());
        while !text.is_char_boundary(window_end) {
            window_end -= 1;
        }
        let window = &text[start..window_end];
        if let Some(end) = window.find("PRIVATE KEY-----") {
            out.push(window[..end + "PRIVATE KEY-----".len()].to_owned());
        }
        from = start + "-----BEGIN".len();
    }
    out
}

const SECRET_KEYWORDS: &[&str] = &["secret", "apikey", "api_key", "token", "password"];

/// Whether a quoted literal looks like a real secret rather than a human sentence: long, no
/// spaces, almost entirely letters and digits. This is the weak link in the whole scan: it
/// will miss a secret split across a template, built at runtime, or stored in a form this
/// check does not expect, and it will flag a long random-looking test fixture or a hash that
/// is not secret at all. Treat every hit as "worth a look", never as a confirmed leak.
fn secret_shaped(lit: &str) -> bool {
    let len = lit.chars().count();
    if len < 20 || lit.chars().any(char::is_whitespace) {
        return false;
    }
    let alnum = lit.chars().filter(char::is_ascii_alphanumeric).count();
    alnum as f64 >= 0.8 * len as f64
}

/// The quoted literal right after an `=` or `:` starting at `text[pos..]`, skipping whitespace,
/// and rejecting `==` or `=>` so a comparison or an arrow function is not mistaken for one.
fn literal_after(text: &str) -> Option<String> {
    let rest = text.trim_start();
    let mut chars = rest.chars();
    let op = chars.next()?;
    if op != '=' && op != ':' {
        return None;
    }
    let after_op = chars.as_str();
    if op == '=' && after_op.starts_with(['=', '>']) {
        return None;
    }
    let after_op = after_op.trim_start();
    let mut qchars = after_op.chars();
    let q = qchars.next()?;
    if q != '"' && q != '\'' && q != '`' {
        return None;
    }
    let body = qchars.as_str();
    let mut escaped = false;
    for (i, c) in body.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
        } else if c == q {
            return Some(body[..i].to_owned());
        } else if c == '\n' {
            return None;
        }
    }
    None
}

/// Identifiers that mention a secret-ish word, assigned a literal that is shaped like one.
/// `const apiKey = "AKIAIOSFODNN7EXAMPLE"` is flagged; `const apiKeyPlaceholder = "Enter your
/// API key"` is not, because its value is a short sentence with spaces, not a token.
fn find_generic_secrets(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if (bytes[i] as char).is_ascii_alphabetic() || bytes[i] == b'_' || bytes[i] == b'$' {
            let start = i;
            while i < bytes.len() && ((bytes[i] as char).is_ascii_alphanumeric() || bytes[i] == b'_' || bytes[i] == b'$') {
                i += 1;
            }
            let ident = &text[start..i];
            if SECRET_KEYWORDS.iter().any(|k| ident.to_ascii_lowercase().contains(k))
                && let Some(lit) = literal_after(&text[i..])
                && secret_shaped(&lit)
            {
                out.push(lit);
            }
        } else {
            i += 1;
        }
    }
    out
}

/// First and last four characters, so a finding can be confirmed and searched for again without
/// a working secret sitting in a terminal's scrollback or a saved log.
fn preview(secret: &str) -> String {
    let n = secret.chars().count();
    if n <= 8 {
        return "*".repeat(n);
    }
    let head: String = secret.chars().take(4).collect();
    let tail: String = secret.chars().skip(n - 4).collect();
    format!("{head}…{tail}")
}

fn find_secrets(script: &str, js: &str) -> Vec<SecretFinding> {
    let mut out = Vec::new();
    let hit = |kind: &str, value: String| SecretFinding { script: script.to_owned(), kind: kind.to_owned(), preview: preview(&value) };
    out.extend(find_aws_keys(js).into_iter().map(|v| hit("AWS access key", v)));
    out.extend(find_google_keys(js).into_iter().map(|v| hit("Google API key", v)));
    out.extend(find_stripe_keys(js).into_iter().map(|v| hit("Stripe live key", v)));
    out.extend(find_github_tokens(js).into_iter().map(|v| hit("GitHub token", v)));
    out.extend(find_slack_tokens(js).into_iter().map(|v| hit("Slack token", v)));
    out.extend(find_pem_headers(js).into_iter().map(|v| hit("private key block", v)));
    out.extend(find_generic_secrets(js).into_iter().map(|v| hit("secret-shaped value", v)));
    out
}

fn header_checks(headers: &HeaderMap, https: bool) -> Vec<HeaderCheck> {
    let present = |name: &str| headers.get(name).is_some();
    let csp = headers.get("content-security-policy").and_then(|v| v.to_str().ok()).unwrap_or("");
    let frame_blocked = present("x-frame-options") || csp.to_ascii_lowercase().contains("frame-ancestors");
    vec![
        HeaderCheck { name: "Content-Security-Policy", present: present("content-security-policy"), applicable: true },
        HeaderCheck { name: "X-Content-Type-Options", present: present("x-content-type-options"), applicable: true },
        HeaderCheck { name: "Strict-Transport-Security", present: present("strict-transport-security"), applicable: https },
        HeaderCheck { name: "Referrer-Policy", present: present("referrer-policy"), applicable: true },
        HeaderCheck { name: "Permissions-Policy", present: present("permissions-policy"), applicable: true },
        HeaderCheck { name: "Clickjacking protection (X-Frame-Options or frame-ancestors)", present: frame_blocked, applicable: true },
    ]
}

/// Weak directives inside a Content-Security-Policy that IS set: `'unsafe-inline'` or
/// `'unsafe-eval'` in `script-src`/`default-src`, or a bare `*` source there. Those two directives
/// are the ones that gate script execution — the sharpest end of a CSP — so a `*` or an `unsafe-`
/// keyword in them is what turns a policy into window dressing.
///
/// Crude, not a real CSP parser: directives are split on `;` and sources on whitespace (which is
/// how the grammar actually separates them), the `script-src`/`default-src` precedence a browser
/// applies is not modelled — each directive is judged on its own — and no other directive is looked
/// at, so an `'unsafe-inline'` in `style-src` is deliberately left alone (it cannot run script).
/// `'unsafe-inline'` is NOT flagged when the same directive also carries a nonce- or hash-source,
/// because every browser that understands those ignores `'unsafe-inline'` there — flagging it would
/// fire on the healthy "nonce plus an `'unsafe-inline'` fallback for old browsers" pattern.
fn csp_weaknesses(csp: &str) -> Vec<CspWeakness> {
    let mut out = Vec::new();
    for directive in csp.split(';') {
        let lower = directive.to_ascii_lowercase();
        let mut parts = lower.split_whitespace();
        let label = match parts.next() {
            Some("script-src") => "script-src",
            Some("default-src") => "default-src",
            _ => continue,
        };
        let sources: Vec<&str> = parts.collect();
        let has_nonce_or_hash =
            sources.iter().any(|s| s.starts_with("'nonce-") || s.starts_with("'sha256-") || s.starts_with("'sha384-") || s.starts_with("'sha512-"));
        if sources.contains(&"'unsafe-inline'") && !has_nonce_or_hash {
            out.push(CspWeakness { directive: label, issue: "allows 'unsafe-inline'" });
        }
        if sources.contains(&"'unsafe-eval'") {
            out.push(CspWeakness { directive: label, issue: "allows 'unsafe-eval'" });
        }
        if sources.contains(&"*") {
            out.push(CspWeakness { directive: label, issue: "uses a bare * source" });
        }
    }
    out
}

/// 180 days in seconds — the lower bound below which an HSTS `max-age` is short enough to be worth
/// flagging (the preload list itself asks for a year; this is the more forgiving "at least browsers
/// won't forget in a week" bar).
const HSTS_MIN_SECONDS: u64 = 15_552_000;

/// The `max-age` value from an HSTS header, in seconds, or `None` if there is no readable digit run
/// after `max-age=`. A value with digits that overflow `u64` is read as "very large" rather than
/// unreadable, so a deliberately huge `max-age` is not mistaken for a missing one.
fn hsts_max_age(lower: &str) -> Option<u64> {
    let idx = lower.find("max-age=")?;
    let rest = lower[idx + "max-age=".len()..].trim_start_matches('"');
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    if digits.is_empty() {
        return None;
    }
    Some(digits.parse().unwrap_or(u64::MAX))
}

/// Weaknesses in a Strict-Transport-Security header that IS present. A short (or absent) `max-age`
/// means a browser stops forcing https again too soon; no `includeSubDomains` leaves every
/// subdomain reachable over plain http even once the apex is pinned.
///
/// Crude, not a full RFC 6797 parser: the value is lowercased, `max-age` is read as the first run
/// of digits after `max-age=` (ignoring the surrounding quoted-string form a browser also accepts),
/// and `includeSubDomains` is matched as a bare directive between `;` separators. A header malformed
/// in a way a browser would reject outright might be read more leniently here, but a header this
/// short is rarely malformed in a way that changes the verdict.
fn hsts_weaknesses(value: &str) -> Vec<HstsWeakness> {
    let lower = value.to_ascii_lowercase();
    let mut out = Vec::new();
    match hsts_max_age(&lower) {
        Some(secs) if secs < HSTS_MIN_SECONDS => {
            out.push(HstsWeakness { issue: "max-age is below 180 days, so a browser stops forcing https sooner than it should" });
        }
        None => {
            out.push(HstsWeakness { issue: "no readable max-age, so a browser pins https for no time at all" });
        }
        _ => {}
    }
    if !lower.split(';').any(|p| p.trim() == "includesubdomains") {
        out.push(HstsWeakness { issue: "no includeSubDomains, so subdomains stay reachable over plain http" });
    }
    out
}

/// Security headers that are present but carry a value a browser treats as no protection. Only
/// X-Content-Type-Options is judged this way: its one working value is `nosniff`, so anything else
/// is as good as the header being absent — but absent is a separate `header_checks` finding, so a
/// value this check fires on is genuinely "set, yet doing nothing".
fn weak_header_values(headers: &HeaderMap) -> Vec<WeakHeaderValue> {
    let mut out = Vec::new();
    if let Some(v) = headers.get("x-content-type-options").and_then(|v| v.to_str().ok()) {
        let v = v.trim();
        if !v.eq_ignore_ascii_case("nosniff") {
            out.push(WeakHeaderValue { header: "X-Content-Type-Options", value: v.to_owned(), expected: "nosniff" });
        }
    }
    out
}

/// External scripts and stylesheets loaded in a way a browser can't protect: without Subresource
/// Integrity, or over plain http on an https page. Same-origin resources are not flagged for SRI
/// — SRI guards against a *third party* changing what it serves, which only matters for a host you
/// do not control. Uses the same crude tag scan as the script check, with the same blind spots.
fn subresource_checks(html: &str, origin: &str, https: bool) -> Vec<Subresource> {
    let mut out = Vec::new();
    for tag in opening_tags(html, "script") {
        if let Some(src) = find_attr(tag, "src") {
            push_subresource(&mut out, src, "script", find_attr(tag, "integrity").is_some(), origin, https);
        }
    }
    for tag in opening_tags(html, "link") {
        let stylesheet = find_attr(tag, "rel").is_some_and(|r| r.to_ascii_lowercase().split_whitespace().any(|w| w == "stylesheet"));
        if stylesheet && let Some(href) = find_attr(tag, "href") {
            push_subresource(&mut out, href, "stylesheet", find_attr(tag, "integrity").is_some(), origin, https);
        }
    }
    out
}

fn push_subresource(out: &mut Vec<Subresource>, url: String, kind: &'static str, has_integrity: bool, origin: &str, https: bool) {
    if url.is_empty() || url.starts_with("data:") {
        return;
    }
    if https && url.starts_with("http://") {
        out.push(Subresource { url, kind, issue: "loaded over plain http on an https page (mixed content)" });
        return;
    }
    let cross_origin =
        (url.starts_with("http://") || url.starts_with("https://") || url.starts_with("//")) && resolve_same_origin(&url, origin, "/").is_none();
    if cross_origin && !has_integrity {
        out.push(Subresource { url, kind, issue: "no Subresource Integrity, so a change at the other host runs unchecked" });
    }
}

/// Cookies the home page sets without the attributes that keep them from being read by script or
/// sent cross-site. Only the `Set-Cookie` headers on `/` are seen; one set later, e.g. after a
/// sign-in, is not — so a clean result here is "nothing wrong with the cookies the front page
/// sets", not a guarantee about the whole site.
fn cookie_checks(headers: &HeaderMap, https: bool) -> Vec<CookieIssue> {
    let mut out = Vec::new();
    for v in headers.get_all("set-cookie") {
        let Ok(s) = v.to_str() else { continue };
        let name = s.split('=').next().unwrap_or("").trim().to_owned();
        if name.is_empty() {
            continue;
        }
        let attrs: Vec<String> = s.split(';').skip(1).map(|p| p.trim().to_ascii_lowercase()).collect();
        let has = |a: &str| attrs.iter().any(|p| p == a || p.starts_with(&format!("{a}=")));
        let mut missing = Vec::new();
        if https && !has("secure") {
            missing.push("Secure");
        }
        if !has("httponly") {
            missing.push("HttpOnly");
        }
        if !has("samesite") {
            missing.push("SameSite");
        }
        if !missing.is_empty() {
            out.push(CookieIssue { name, missing });
        }
    }
    out
}

/// Response headers that name the server software's version. A bare product name with no version
/// (`Server: cloudflare`) is left alone; a version number (`Server: nginx/1.25.3`) is the finding.
fn disclosure_checks(headers: &HeaderMap) -> Vec<Disclosure> {
    let mut out = Vec::new();
    for (label, key) in [("Server", "server"), ("X-Powered-By", "x-powered-by")] {
        if let Some(v) = headers.get(key).and_then(|v| v.to_str().ok())
            && v.chars().any(|c| c.is_ascii_digit())
        {
            out.push(Disclosure { header: label, value: v.to_owned() });
        }
    }
    out
}

/// Runs the whole scan against `target`, e.g. `https://example.com`.
pub async fn run(target: &str) -> Result<Report, String> {
    run_as(target, None).await
}

/// Like `run`, but every request carries `host` as its `Host` header instead of letting it
/// default to `target`'s own authority. For auditing one app behind a server that answers for
/// several on the same address and routes by `Host` — Courier's own static origin listener,
/// for instance — where `target` alone would not say which app to check.
pub async fn run_as(target: &str, host: Option<&str>) -> Result<Report, String> {
    let base = base_url(target)?;
    let client = AnyClient::for_target(&base)?;
    let origin = origin_of(&base).ok_or_else(|| format!("\"{base}\" has no host to scan"))?;

    // Concurrent, not one at a time: against a target that holds unfamiliar requests to be
    // fair to everyone else (exactly what a cost-aware gate like Wicketgate's own does for
    // traffic it has no history on yet), running ~20 bait-path checks in sequence can turn a
    // few seconds of real delay per request into minutes overall. Run independently of each
    // other, the wall-clock cost is whatever the slowest single one costs, not their sum.
    let (mut leaks, mut leaks_checked, mut leaks_skipped) = (Vec::new(), 0usize, 0usize);
    let bait_fetches = BAIT_PATHS.iter().map(|path| {
        let client = &client;
        let base = &base;
        async move { (*path, get(client, &format!("{base}{path}"), host).await) }
    });
    for (path, fetched) in join_all(bait_fetches).await {
        match fetched {
            Some(f) => {
                leaks_checked += 1;
                if (200..300).contains(&f.status) && !is_html(&f.headers) {
                    leaks.push(Leak { path, status: f.status });
                }
            }
            None => leaks_skipped += 1,
        }
    }

    let mut report = Report {
        target: base.clone(),
        root_reachable: false,
        root_error: None,
        leaks,
        leaks_checked,
        leaks_skipped,
        headers: Vec::new(),
        csp_weaknesses: Vec::new(),
        hsts_weaknesses: Vec::new(),
        weak_header_values: Vec::new(),
        cookies: Vec::new(),
        disclosures: Vec::new(),
        subresources: Vec::new(),
        scripts_found: 0,
        scripts_checked: 0,
        scripts_skipped: 0,
        exposed_maps: Vec::new(),
        secrets: Vec::new(),
    };

    let Some(root) = get(&client, &format!("{base}/"), host).await else {
        report.root_error = Some("no response (timed out, refused, or the address does not resolve)".to_owned());
        return Ok(report);
    };
    report.root_reachable = true;
    let https = base.starts_with("https://");
    report.headers = header_checks(&root.headers, https);
    if let Some(csp) = root.headers.get("content-security-policy").and_then(|v| v.to_str().ok()) {
        report.csp_weaknesses = csp_weaknesses(csp);
    }
    if https && let Some(hsts) = root.headers.get("strict-transport-security").and_then(|v| v.to_str().ok()) {
        report.hsts_weaknesses = hsts_weaknesses(hsts);
    }
    report.weak_header_values = weak_header_values(&root.headers);
    report.cookies = cookie_checks(&root.headers, https);
    report.disclosures = disclosure_checks(&root.headers);

    let html = String::from_utf8_lossy(&root.body).into_owned();
    report.subresources = subresource_checks(&html, &origin, https);

    // Secrets written straight into the page, not only into a separate .js file: an inline
    // <script> block, or a server-rendered JSON config. The same detectors — and the same honesty
    // about their limits — as the external-script scan below; this just reads the bodies the home
    // page already handed us, so it costs no extra request.
    for body in inline_scripts(&html) {
        report.secrets.extend(find_secrets("(inline script on /)", body));
    }

    let same_origin: Vec<String> = script_srcs(&html).iter().filter_map(|s| resolve_same_origin(s, &origin, "/")).collect();
    report.scripts_found = same_origin.len();

    // Independent per script, same reasoning as the bait paths above: fetched concurrently so
    // a gate holding each of them doesn't turn into a multiple of its per-request delay.
    let script_fetches = same_origin.into_iter().take(MAX_SCRIPTS).map(|script_path| {
        let client = &client;
        let base = &base;
        let origin = &origin;
        async move {
            let f = get(client, &format!("{base}{script_path}"), host).await?;
            let js = String::from_utf8_lossy(&f.body).into_owned();
            let map = exposed_map(client, base, origin, &script_path, &js, host).await.map(|map| ExposedMap { script: script_path.clone(), map });
            Some((map, find_secrets(&script_path, &js)))
        }
    });
    for result in join_all(script_fetches).await {
        match result {
            None => report.scripts_skipped += 1,
            Some((map, secrets)) => {
                report.scripts_checked += 1;
                report.exposed_maps.extend(map);
                report.secrets.extend(secrets);
            }
        }
    }

    Ok(report)
}

pub fn describe(r: &Report) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "\nWicketgate audit of {}", r.target);

    let _ = writeln!(o, "\nLeaked paths ({} of {} bait paths answered)", r.leaks_checked, r.leaks_checked + r.leaks_skipped);
    if r.leaks.is_empty() {
        let _ = writeln!(o, "  none found");
    } else {
        for l in &r.leaks {
            let _ = writeln!(o, "  {:<30} {}", l.path, l.status);
        }
    }
    if r.leaks_skipped > 0 {
        let _ = writeln!(o, "  {} path(s) did not answer and were skipped", r.leaks_skipped);
    }

    if !r.root_reachable {
        let _ = writeln!(o, "\nCould not fetch {}/: {}", r.target, r.root_error.as_deref().unwrap_or("no response"));
        let _ = writeln!(o, "Security headers, source maps and script secrets were not checked.");
        return o;
    }

    let _ = writeln!(o, "\nSecurity headers on /");
    for h in &r.headers {
        let status = if h.present {
            "present"
        } else if h.applicable {
            "missing"
        } else {
            "n/a (plain http)"
        };
        let _ = writeln!(o, "  {:<58} {status}", h.name);
    }

    let _ = writeln!(o, "\nHeader strength (CSP, HSTS and header values)");
    if r.csp_weaknesses.is_empty() && r.hsts_weaknesses.is_empty() && r.weak_header_values.is_empty() {
        let _ = writeln!(o, "  none found");
    } else {
        for w in &r.csp_weaknesses {
            let _ = writeln!(o, "  {:<26} {} {}", "Content-Security-Policy", w.directive, w.issue);
        }
        for w in &r.hsts_weaknesses {
            let _ = writeln!(o, "  {:<26} {}", "Strict-Transport-Security", w.issue);
        }
        for w in &r.weak_header_values {
            let _ = writeln!(o, "  {:<26} set to \"{}\" (expected {})", w.header, w.value, w.expected);
        }
    }

    let _ = writeln!(o, "\nCookies set on /");
    if r.cookies.is_empty() {
        let _ = writeln!(o, "  none found");
    } else {
        for c in &r.cookies {
            let _ = writeln!(o, "  {:<24} missing {}", c.name, c.missing.join(", "));
        }
    }

    let _ = writeln!(o, "\nServer software disclosed");
    if r.disclosures.is_empty() {
        let _ = writeln!(o, "  none found");
    } else {
        for d in &r.disclosures {
            let _ = writeln!(o, "  {:<16} {}", d.header, d.value);
        }
    }

    let _ = writeln!(o, "\nExternal scripts and styles");
    if r.subresources.is_empty() {
        let _ = writeln!(o, "  none found");
    } else {
        for s in &r.subresources {
            let _ = writeln!(o, "  {} ({}) — {}", s.url, s.kind, s.issue);
        }
    }

    let _ = writeln!(o, "\nSource maps ({} of {} same-origin scripts checked)", r.scripts_checked, r.scripts_found);
    if r.exposed_maps.is_empty() {
        let _ = writeln!(o, "  none found");
    } else {
        for m in &r.exposed_maps {
            let _ = writeln!(o, "  {} -> {}", m.script, m.map);
        }
    }
    if r.scripts_skipped > 0 {
        let _ = writeln!(o, "  {} script(s) did not answer and were skipped", r.scripts_skipped);
    }

    let _ = writeln!(o, "\nSecrets shipped to the browser (heuristic: can miss real secrets and flag things that are not)");
    if r.secrets.is_empty() {
        let _ = writeln!(o, "  none found");
    } else {
        for s in &r.secrets {
            let _ = writeln!(o, "  {:<24} {:<20} {}", s.script, s.kind, s.preview);
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener};

    use super::*;

    #[test]
    fn resolving_relative_references() {
        assert_eq!(resolve_rel("/", "app.js"), "/app.js");
        assert_eq!(resolve_rel("/assets/app.js", "app.js.map"), "/assets/app.js.map");
        assert_eq!(resolve_rel("/a/b/c.js", "../d.js"), "/a/d.js");
        assert_eq!(normalize("/a/./b/../c"), "/a/c");
    }

    #[test]
    fn same_origin_resolution_rejects_other_hosts() {
        let origin = "https://site.example";
        assert_eq!(resolve_same_origin("/app.js", origin, "/"), Some("/app.js".into()));
        assert_eq!(resolve_same_origin("app.js", origin, "/static/x.html"), Some("/static/app.js".into()));
        assert_eq!(resolve_same_origin("https://site.example/x.js", origin, "/"), Some("/x.js".into()));
        assert_eq!(resolve_same_origin("https://cdn.other/x.js", origin, "/"), None, "a different host is not scanned");
        assert_eq!(resolve_same_origin("//cdn.other/x.js", origin, "/"), None);
        assert_eq!(resolve_same_origin("data:text/javascript,1", origin, "/"), None);
    }

    #[test]
    fn script_tags_are_found_by_a_plain_scan() {
        let html = r#"<html><head><script src="/a.js"></script><script type="module" src='/b.js'></script>
            <div data-src="/not-a-script.js"></div></head></html>"#;
        assert_eq!(script_srcs(html), vec!["/a.js".to_owned(), "/b.js".to_owned()]);
    }

    #[test]
    fn inline_scripts_are_read_but_external_ones_are_left_to_the_fetch() {
        let html = r#"<html><head>
            <script src="/app.js"></script>
            <script>window.STRIPE_KEY = "sk_live_51Hh2Jk3LmnoPQRstuVWXyz1234ABCD";</script>
            <script>var config = { apiKey: "sdj29FjaLKq92Jd82ncQ0stU" };</script>
            <script>   </script>
        </head></html>"#;
        let bodies = inline_scripts(html);
        // The src= script is skipped (it is fetched and scanned on its own); the whitespace-only
        // script is skipped; the two real inline bodies are returned.
        assert_eq!(bodies.len(), 2, "{bodies:?}");
        assert!(bodies[0].contains("sk_live_"), "{bodies:?}");
        assert!(bodies[1].contains("apiKey"), "{bodies:?}");
        // And they feed the existing detectors unchanged: the Stripe signature and the generic
        // secret-shaped literal are both found, with their value previewed, not shown whole.
        let found: Vec<_> = bodies.iter().flat_map(|b| find_secrets("(inline)", b)).collect();
        assert!(found.iter().any(|s| s.kind == "Stripe live key"), "{found:?}");
        assert!(found.iter().any(|s| s.kind == "secret-shaped value"), "{found:?}");
    }

    #[test]
    fn source_map_comment_is_found_and_trimmed() {
        assert_eq!(source_map_name("var x=1;\n//# sourceMappingURL=app.js.map\n"), Some("app.js.map"));
        assert_eq!(source_map_name("var x=1;/*# sourceMappingURL=app.js.map */"), Some("app.js.map"));
        assert_eq!(source_map_name("var x=1;"), None);
    }

    #[test]
    fn aws_keys_fire_on_the_real_shape_only() {
        let hit = find_aws_keys(r#"const k = "AKIAIOSFODNN7EXAMPLE";"#);
        assert_eq!(hit, vec!["AKIAIOSFODNN7EXAMPLE".to_owned()]);
        assert!(find_aws_keys("akiaiosfodnn7example").is_empty(), "lowercase is not the real prefix");
        assert!(find_aws_keys("AKIAIOSFODNN7EXAMP").is_empty(), "too short");
        assert!(find_aws_keys("xAKIAIOSFODNN7EXAMPLEx").is_empty(), "glued to a longer token");
    }

    #[test]
    fn google_keys_fire_on_the_real_shape_only() {
        let key = "AIzaSyD4K8X2vQbN3cL9mF7hT1wY6eR5uI0oP2s";
        assert_eq!(find_google_keys(&format!("url += \"{key}\"")), vec![key.to_owned()]);
        assert!(find_google_keys("AIzaTooShort123").is_empty());
    }

    #[test]
    fn stripe_live_keys_fire_but_not_test_keys() {
        let key = "sk_live_51Hh2Jk3LmnoPQRstuVWXyz1234ABCD";
        assert_eq!(find_stripe_keys(&format!("stripeKey: '{key}'")), vec![key.to_owned()]);
        assert!(find_stripe_keys("sk_test_51Hh2Jk3LmnoPQRstuVWXyz1234ABCD").is_empty(), "a test key is not a live leak");
        assert!(find_stripe_keys("sk_live_tooshort").is_empty());
    }

    #[test]
    fn github_tokens_fire_on_the_real_shapes_only() {
        let classic = "ghp_1234567890abcdefghijklmnopqrstuvwxyz";
        assert_eq!(find_github_tokens(&format!("token={classic}")), vec![classic.to_owned()]);
        assert!(find_github_tokens("ghp_tooshort").is_empty());
        let fine_grained = format!("github_pat_{}", "a".repeat(82));
        assert_eq!(find_github_tokens(&format!("x={fine_grained}")), vec![fine_grained]);
    }

    #[test]
    fn slack_tokens_fire_on_the_real_shape_only() {
        let token = "xoxb-1234567890123-1234567890123-AbCdEfGhIjKlMnOpQrStUvWx";
        assert_eq!(find_slack_tokens(&format!("SLACK_TOKEN={token}")), vec![token.to_owned()]);
        assert!(find_slack_tokens("xoxb-tooshort").is_empty());
    }

    #[test]
    fn pem_headers_fire_on_a_private_key_only() {
        assert_eq!(find_pem_headers("x\n-----BEGIN RSA PRIVATE KEY-----\nMIIE\n"), vec!["-----BEGIN RSA PRIVATE KEY-----".to_owned()]);
        assert!(find_pem_headers("-----BEGIN CERTIFICATE-----\nMIIE\n-----END CERTIFICATE-----").is_empty(), "a certificate is not a private key");
    }

    #[test]
    fn generic_secrets_fire_on_token_shaped_literals_not_labels() {
        let hit = find_generic_secrets(r#"const apiKey = "sdj29FjaLKq92Jd82ncQ0stU";"#);
        assert_eq!(hit, vec!["sdj29FjaLKq92Jd82ncQ0stU".to_owned()]);
        assert!(find_generic_secrets(r#"const apiKeyPlaceholder = "Enter your API key";"#).is_empty(), "a human sentence is not a secret");
        assert!(find_generic_secrets(r#"const apiKeyLength = 20;"#).is_empty(), "not even a string");
        assert!(find_generic_secrets(r#"if (apiKey === "short") {}"#).is_empty(), "too short to be a real token");
    }

    #[test]
    fn preview_never_shows_the_whole_secret() {
        assert_eq!(preview("AKIAIOSFODNN7EXAMPLE"), "AKIA…MPLE");
        assert!(!preview("AKIAIOSFODNN7EXAMPLE").contains("IOSFODNN7EX"));
    }

    /// A minimal single-request-per-connection HTTP/1.1 server, in the style of `wicketgate`'s
    /// own black-box proxy tests, for exercising `run()` against real sockets.
    fn mock(routes: &'static [(&'static str, u16, &'static str, &'static str)]) -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                std::thread::spawn(move || {
                    let mut buf = [0u8; 8192];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let path = req.lines().next().and_then(|l| l.split_whitespace().nth(1)).unwrap_or("/");
                    let (status, ct, body) =
                        routes.iter().find(|(p, ..)| *p == path).map_or((404, "text/plain", "not found"), |(_, s, c, b)| (*s, *c, *b));
                    let reason = if status == 404 { "Not Found" } else { "OK" };
                    let _ = stream.write_all(
                        format!(
                            "HTTP/1.1 {status} {reason}\r\nContent-Type: {ct}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    );
                });
            }
        });
        addr
    }

    #[tokio::test]
    async fn a_clean_site_reports_nothing_found() {
        let addr = mock(&[("/", 200, "text/html", "<html></html>")]);
        let r = run(&format!("http://{addr}")).await.unwrap();
        assert!(r.root_reachable);
        assert!(r.leaks.is_empty());
        assert!(r.headers.iter().all(|h| !h.present));
        assert!(r.exposed_maps.is_empty() && r.secrets.is_empty());
        // Not `is_clean()`: a bare response with none of the security headers set is exactly
        // what "missing an applicable header" means, so it is correctly not a clean bill of
        // health — see `a_site_with_every_header_set_and_nothing_leaked_is_reported_clean`.
        assert!(!r.is_clean());
        assert_eq!(r.finding_count(), r.headers.iter().filter(|h| h.applicable).count());
        let text = describe(&r);
        // leaks, header strength, cookies, server disclosure, external scripts, source maps, secrets.
        assert_eq!(text.matches("none found").count(), 7, "{text}");
    }

    #[test]
    fn subresources_flag_external_without_sri_and_mixed_content() {
        let origin = "https://site.example";
        let html = r#"
            <script src="https://cdn.other/lib.js"></script>
            <script src="https://cdn.other/ok.js" integrity="sha384-x"></script>
            <script src="/local.js"></script>
            <link rel="stylesheet" href="https://cdn.other/style.css">
            <link rel="stylesheet" href="http://cdn.other/insecure.css">
            <link rel="icon" href="https://cdn.other/favicon.ico">
        "#;
        let found = subresource_checks(html, origin, true);
        let urls: Vec<&str> = found.iter().map(|s| s.url.as_str()).collect();
        assert!(urls.contains(&"https://cdn.other/lib.js"), "external script without SRI: {found:?}");
        assert!(urls.contains(&"https://cdn.other/style.css"), "external style without SRI: {found:?}");
        assert!(
            found.iter().any(|s| s.url == "http://cdn.other/insecure.css" && s.issue.contains("mixed content")),
            "http subresource on https is mixed content: {found:?}"
        );
        assert!(!urls.contains(&"https://cdn.other/ok.js"), "an SRI-protected resource is fine");
        assert!(!urls.contains(&"/local.js"), "a same-origin script is not an SRI finding");
        assert!(!urls.contains(&"https://cdn.other/favicon.ico"), "a non-stylesheet link is ignored");
    }

    #[test]
    fn cookie_checks_flag_missing_flags_only() {
        let mut headers = HeaderMap::new();
        headers.append("set-cookie", hyper::header::HeaderValue::from_static("sid=abc; Path=/"));
        headers.append("set-cookie", hyper::header::HeaderValue::from_static("ok=1; Secure; HttpOnly; SameSite=Lax"));
        let found = cookie_checks(&headers, true);
        assert_eq!(found.len(), 1, "only the bare cookie is a finding: {found:?}");
        assert_eq!(found[0].name, "sid");
        assert_eq!(found[0].missing, vec!["Secure", "HttpOnly", "SameSite"]);
        // Over plain http, a missing Secure flag is not held against the site.
        assert_eq!(cookie_checks(&headers, false)[0].missing, vec!["HttpOnly", "SameSite"]);
    }

    #[test]
    fn disclosures_flag_versions_not_bare_names() {
        let mut with_version = HeaderMap::new();
        with_version.append("server", hyper::header::HeaderValue::from_static("nginx/1.25.3"));
        with_version.append("x-powered-by", hyper::header::HeaderValue::from_static("PHP/8.2.1"));
        assert_eq!(disclosure_checks(&with_version).len(), 2, "both name a version");

        let mut bare = HeaderMap::new();
        bare.append("server", hyper::header::HeaderValue::from_static("cloudflare"));
        assert!(disclosure_checks(&bare).is_empty(), "a bare product name with no version is not a finding");
    }

    #[test]
    fn csp_quality_flags_weak_script_sources_only() {
        // A tight policy on the script-gating directives: nothing to report.
        assert!(csp_weaknesses("default-src 'self'; script-src 'self'; object-src 'none'").is_empty());

        // 'unsafe-inline' in script-src is the finding, named against that directive.
        let w = csp_weaknesses("script-src 'self' 'unsafe-inline'");
        assert_eq!(w.len(), 1, "{w:?}");
        assert_eq!(w[0].directive, "script-src");
        assert!(w[0].issue.contains("unsafe-inline"), "{:?}", w[0].issue);

        // 'unsafe-eval' in default-src, and a bare * source, are both flagged.
        assert!(csp_weaknesses("default-src 'self' 'unsafe-eval'").iter().any(|x| x.issue.contains("unsafe-eval")));
        assert!(csp_weaknesses("script-src *").iter().any(|x| x.issue.contains('*')));

        // Things that are NOT weaknesses: a host wildcard is not a bare *; 'unsafe-inline' is
        // inert (so not flagged) next to a nonce; and a directive we don't judge is left alone.
        assert!(csp_weaknesses("script-src https://*.example.com 'self'").is_empty(), "a host wildcard is not a bare *");
        assert!(csp_weaknesses("script-src 'self' 'nonce-r4nd0m' 'unsafe-inline'").is_empty(), "a nonce makes 'unsafe-inline' inert");
        assert!(csp_weaknesses("style-src 'unsafe-inline'").is_empty(), "style-src cannot run script, so it is not judged here");
    }

    #[test]
    fn hsts_quality_flags_short_max_age_and_missing_subdomains() {
        // A strong header: a long max-age with includeSubDomains.
        assert!(hsts_weaknesses("max-age=31536000; includeSubDomains").is_empty());
        // Exactly the 180-day threshold is still accepted.
        assert!(hsts_weaknesses("max-age=15552000; includeSubDomains").is_empty());

        // A short max-age is a finding; a missing includeSubDomains is a finding; a header with
        // both problems reports both.
        let short = hsts_weaknesses("max-age=3600; includeSubDomains");
        assert_eq!(short.len(), 1, "{short:?}");
        assert!(short[0].issue.contains("180 days"), "{:?}", short[0].issue);

        let no_subdomains = hsts_weaknesses("max-age=31536000");
        assert_eq!(no_subdomains.len(), 1, "{no_subdomains:?}");
        assert!(no_subdomains[0].issue.contains("includeSubDomains"), "{:?}", no_subdomains[0].issue);

        assert_eq!(hsts_weaknesses("max-age=100").len(), 2, "short and no includeSubDomains are two findings");
    }

    #[test]
    fn x_content_type_options_weak_value_is_flagged_but_nosniff_is_not() {
        let mut nosniff = HeaderMap::new();
        nosniff.append("x-content-type-options", hyper::header::HeaderValue::from_static("NoSniff"));
        assert!(weak_header_values(&nosniff).is_empty(), "nosniff (any case) is the correct value");

        let mut weak = HeaderMap::new();
        weak.append("x-content-type-options", hyper::header::HeaderValue::from_static("none"));
        let found = weak_header_values(&weak);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].header, "X-Content-Type-Options");
        assert_eq!(found[0].value, "none");
        assert_eq!(found[0].expected, "nosniff");

        // An absent header is not a value finding — its absence is a header_checks finding instead.
        assert!(weak_header_values(&HeaderMap::new()).is_empty());
    }

    #[test]
    fn permissions_policy_is_a_checked_header() {
        let mut present = HeaderMap::new();
        present.append("permissions-policy", hyper::header::HeaderValue::from_static("geolocation=()"));
        let pp = header_checks(&present, true).into_iter().find(|h| h.name == "Permissions-Policy").expect("checked");
        assert!(pp.present && pp.applicable);

        let pp = header_checks(&HeaderMap::new(), true).into_iter().find(|h| h.name == "Permissions-Policy").unwrap();
        assert!(!pp.present && pp.applicable, "a missing Permissions-Policy is an applicable finding");
    }

    #[tokio::test]
    async fn a_site_with_every_header_set_and_nothing_leaked_is_reported_clean() {
        let headers = "Content-Security-Policy: default-src 'self'\r\nX-Content-Type-Options: nosniff\r\nReferrer-Policy: no-referrer\r\nPermissions-Policy: geolocation=()\r\nX-Frame-Options: DENY\r\n";
        // `mock` only sets Content-Type per route, so this builds the response by hand instead,
        // to add the extra headers this test needs before the body.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let real_addr = listener.local_addr().unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buf = [0u8; 8192];
                let _ = stream.read(&mut buf);
                let body = "<html></html>";
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    )
                    .as_bytes(),
                );
            }
        });
        let r = run(&format!("http://{real_addr}")).await.unwrap();
        assert!(r.headers.iter().all(|h| h.present || !h.applicable), "{:?}", r.headers);
        assert!(r.is_clean(), "{r:?}");
        assert_eq!(r.finding_count(), 0);
    }

    #[tokio::test]
    async fn finds_a_real_leak_a_header_an_exposed_map_and_a_secret() {
        let addr = mock(&[
            ("/", 200, "text/html", "<html><script src=\"/app.js\"></script></html>"),
            ("/.env", 200, "application/octet-stream", "DB_PASSWORD=hunter2wicketgatetest"),
            ("/app.js", 200, "application/javascript", "const apiKey = \"sdj29FjaLKq92Jd82ncQ0stU\";\n//# sourceMappingURL=app.js.map"),
            ("/app.js.map", 200, "application/json", "{}"),
        ]);
        let r = run(&format!("http://{addr}")).await.unwrap();
        assert_eq!(r.leaks.len(), 1, "{:?}", r.leaks);
        assert_eq!((r.leaks[0].path, r.leaks[0].status), ("/.env", 200));
        assert_eq!(r.scripts_found, 1);
        assert_eq!(r.exposed_maps.len(), 1);
        assert_eq!(r.exposed_maps[0].map, "/app.js.map");
        assert_eq!(r.secrets.len(), 1);
        assert_eq!(r.secrets[0].kind, "secret-shaped value");
        assert!(!r.is_clean());
        assert!(r.finding_count() >= 3, "at least the leak, the map and the secret: {}", r.finding_count());
        let text = describe(&r);
        assert!(text.contains("/.env") && text.contains("app.js.map") && text.contains("…"), "{text}");
    }

    #[tokio::test]
    async fn an_inline_script_secret_is_found_without_a_second_fetch() {
        // The home page ships an AWS key inline, and references no external script at all, so the
        // only way to catch it is to read the page body itself.
        let addr = mock(&[(
            "/",
            200,
            "text/html",
            "<html><body><script>var cfg={region:\"us-east-1\",key:\"AKIAIOSFODNN7EXAMPLE\"}</script></body></html>",
        )]);
        let r = run(&format!("http://{addr}")).await.unwrap();
        assert_eq!(r.scripts_found, 0, "no external scripts to fetch: {:?}", r.secrets);
        assert_eq!(r.secrets.len(), 1, "{:?}", r.secrets);
        assert_eq!(r.secrets[0].kind, "AWS access key");
        assert!(r.secrets[0].script.contains("inline"), "{:?}", r.secrets[0]);
        assert!(!r.is_clean());
        let text = describe(&r);
        assert!(text.contains("AKIA…MPLE"), "{text}");
    }

    #[tokio::test]
    async fn a_404_bait_path_and_html_content_are_never_leaks() {
        let addr = mock(&[("/", 200, "text/html", "<html></html>"), ("/.env", 404, "text/plain", ""), ("/backup.sql", 200, "text/html", "hi")]);
        let r = run(&format!("http://{addr}")).await.unwrap();
        assert!(r.leaks.is_empty(), "{:?}", r.leaks);
        assert!(r.leaks_checked > 0);
    }

    #[tokio::test]
    async fn an_unreachable_site_is_reported_not_crashed() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let r = run(&format!("http://{addr}")).await.unwrap();
        assert!(!r.root_reachable);
        assert!(r.root_error.is_some());
        assert!(!r.is_clean(), "an unreachable site is not reported clean");
        let text = describe(&r);
        assert!(text.contains("Could not fetch"), "{text}");
    }

    #[test]
    fn the_target_must_name_a_scheme() {
        assert!(base_url("example.com").is_err());
        assert!(base_url("http://example.com/").is_ok());
    }
}
