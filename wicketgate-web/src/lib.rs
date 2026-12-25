//! wicketgate-web — the "paste your URL → security report" front door to Wicketgate's audit.
//!
//! A small HTTP service anyone can point a browser at without installing anything. It does one
//! thing: take a URL, call [`wicketgate_audit::run`] against it, and render the result as a clean,
//! shareable page (and as JSON for scripts). It adds no checks of its own — every finding comes
//! straight from the audit library the CLI and Courier already use.
//!
//! The scan is read-only: it fetches the home page, a short list of well-known bait paths, and up
//! to 20 same-origin scripts, and never follows a link off the site. It is meant for a site you
//! operate (or have permission to test), it stores nothing, and it ships no external assets or
//! tracking. Every value taken from the scanned site — and the URL itself — is HTML-escaped before
//! it reaches a page, because all of it is untrusted content.
//!
//! [`app`] builds the configured [`axum::Router`]; the binary in `main.rs` binds a listener and
//! serves it.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use axum::Json;
use axum::Router;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use serde_json::{Value, json};
use tokio::sync::Semaphore;

use wicketgate_audit::Report;

/// How long a single scan may run before we stop waiting and tell the caller. The audit library
/// already bounds each individual request; this is a backstop around the whole pass.
const SCAN_TIMEOUT: Duration = Duration::from_secs(20);
/// How many scans may run at once. Each scan opens outbound requests, so this keeps one busy
/// moment from fanning out into unbounded load; extra callers queue rather than pile on.
const MAX_CONCURRENT_SCANS: usize = 8;
/// Default bind address for the binary, overridable with [`ENV_ADDR`].
pub const DEFAULT_ADDR: &str = "0.0.0.0:8099";
/// Environment variable the binary reads to override [`DEFAULT_ADDR`].
pub const ENV_ADDR: &str = "WICKETGATE_WEB_ADDR";

#[derive(Clone)]
struct AppState {
    limiter: Arc<Semaphore>,
}

/// Build the fully configured router, with its own concurrency limiter. This is the whole service:
/// `main.rs` only binds a listener and hands it here, and tests drive it directly.
pub fn app() -> Router {
    router(AppState { limiter: Arc::new(Semaphore::new(MAX_CONCURRENT_SCANS)) })
}

fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(index))
        .route("/scan", get(scan_html))
        .route("/api/scan", get(scan_json))
        .route("/healthz", get(healthz))
        .with_state(state)
}

// ---------------------------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------------------------

async fn healthz() -> &'static str {
    "ok"
}

async fn index() -> Html<String> {
    Html(index_page())
}

/// The outcome of a scan request, before it is turned into HTML or JSON.
enum ScanOutcome {
    Report(Box<Report>),
    /// The URL was missing a scheme or otherwise not something we scan; the message explains why.
    BadUrl(String),
    /// The whole pass took longer than [`SCAN_TIMEOUT`].
    Timeout,
}

/// Validate the URL, then run the audit under a concurrency permit and a timeout.
async fn run_scan(state: &AppState, url: &str) -> ScanOutcome {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return ScanOutcome::BadUrl(format!("The URL must start with http:// or https:// — you entered: {url}"));
    }
    // Queue behind the permit rather than refuse: concurrency stays capped at MAX_CONCURRENT_SCANS,
    // and the permit is released when this function returns, timeout or not.
    let _permit = state.limiter.clone().acquire_owned().await.expect("the semaphore is never closed");
    match tokio::time::timeout(SCAN_TIMEOUT, wicketgate_audit::run(url)).await {
        Err(_) => ScanOutcome::Timeout,
        Ok(Err(e)) => ScanOutcome::BadUrl(e),
        Ok(Ok(report)) => ScanOutcome::Report(Box::new(report)),
    }
}

async fn scan_html(State(state): State<AppState>, Query(params): Query<HashMap<String, String>>) -> Response {
    let url = params.get("url").map(|s| s.trim()).filter(|s| !s.is_empty());
    let Some(url) = url else {
        return (StatusCode::BAD_REQUEST, Html(error_page("Enter a URL to scan, starting with http:// or https://."))).into_response();
    };
    match run_scan(&state, url).await {
        ScanOutcome::Report(report) => Html(report_page(&report)).into_response(),
        ScanOutcome::BadUrl(msg) => (StatusCode::BAD_REQUEST, Html(error_page(&msg))).into_response(),
        ScanOutcome::Timeout => (
            StatusCode::GATEWAY_TIMEOUT,
            Html(error_page(&format!("The scan of {url} took longer than {}s and was stopped.", SCAN_TIMEOUT.as_secs()))),
        )
            .into_response(),
    }
}

async fn scan_json(State(state): State<AppState>, Query(params): Query<HashMap<String, String>>) -> Response {
    let url = params.get("url").map(|s| s.trim()).filter(|s| !s.is_empty());
    let Some(url) = url else {
        return (StatusCode::BAD_REQUEST, Json(json!({ "error": "missing required query parameter: url" }))).into_response();
    };
    match run_scan(&state, url).await {
        ScanOutcome::Report(report) => {
            // The report, plus two convenience fields at the top level so a caller gets the yes/no
            // and the count without re-deriving them from every category.
            let mut value = serde_json::to_value(&*report).expect("Report serializes cleanly");
            if let Value::Object(map) = &mut value {
                map.insert("clean".to_owned(), json!(report.is_clean()));
                map.insert("finding_count".to_owned(), json!(report.finding_count()));
            }
            Json(value).into_response()
        }
        ScanOutcome::BadUrl(msg) => (StatusCode::BAD_REQUEST, Json(json!({ "error": msg }))).into_response(),
        ScanOutcome::Timeout => {
            (StatusCode::GATEWAY_TIMEOUT, Json(json!({ "error": format!("scan timed out after {}s", SCAN_TIMEOUT.as_secs()) }))).into_response()
        }
    }
}

// ---------------------------------------------------------------------------------------------
// HTML rendering
// ---------------------------------------------------------------------------------------------

/// HTML-escape a string for use in element text or a double-quoted attribute. Everything from the
/// scanned site — and the URL the caller typed — is untrusted and goes through here before it is
/// ever interpolated into a page.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

const CSS: &str = "\
:root{color-scheme:light dark;--bg:#ffffff;--fg:#1a1d21;--muted:#5c636e;--card:#f5f6f8;\
--border:#e3e6ea;--accent:#2d6cdf;--ok:#1a7f46;--bad:#c23b3b;--code:#eef0f4}\
@media(prefers-color-scheme:dark){:root{--bg:#0f1116;--fg:#e6e8ec;--muted:#9aa1ab;--card:#171a20;\
--border:#2a2f38;--accent:#6ea0ff;--ok:#4ec98a;--bad:#ff7a7a;--code:#1e222a}}\
*{box-sizing:border-box}\
body{margin:0;background:var(--bg);color:var(--fg);\
font:16px/1.55 -apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif}\
.wrap{max-width:720px;margin:0 auto;padding:2.5rem 1.25rem 4rem}\
h1{font-size:1.9rem;margin:0 0 .5rem;letter-spacing:-.02em}\
h2{font-size:1.05rem;margin:0 0 .6rem}\
.accent{color:var(--accent)}\
.lead{color:var(--muted);font-size:1.05rem;margin:0 0 1.5rem}\
a{color:var(--accent)}\
code{background:var(--code);padding:.1rem .35rem;border-radius:4px;font-size:.9em;\
font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;word-break:break-all}\
.scan-form{display:flex;gap:.5rem;margin:0 0 1.25rem;flex-wrap:wrap}\
.url-input{flex:1 1 20rem;min-width:0;padding:.7rem .85rem;font-size:1rem;color:var(--fg);\
background:var(--bg);border:1px solid var(--border);border-radius:8px}\
.url-input:focus{outline:2px solid var(--accent);outline-offset:1px;border-color:var(--accent)}\
.btn{padding:.7rem 1.4rem;font-size:1rem;font-weight:600;color:#fff;background:var(--accent);\
border:0;border-radius:8px;cursor:pointer}\
.btn:hover{filter:brightness(1.08)}\
.note{color:var(--muted);font-size:.9rem}\
.foot{color:var(--muted);font-size:.85rem;margin-top:2rem;border-top:1px solid var(--border);padding-top:1rem}\
.target{word-break:break-all}\
.summary{font-size:1.1rem;font-weight:600;padding:.75rem 1rem;border-radius:8px;border:1px solid var(--border)}\
.summary.ok{color:var(--ok)}.summary.bad{color:var(--bad)}\
.ok{color:var(--ok)}.bad{color:var(--bad)}\
.card{background:var(--card);border:1px solid var(--border);border-radius:10px;padding:1rem 1.15rem;margin:1rem 0}\
.card ul{margin:.25rem 0 .75rem;padding-left:1.2rem}\
.card li{margin:.2rem 0}\
.fix{color:var(--muted);font-size:.9rem;margin:.25rem 0 0}\
.fix strong{color:var(--fg)}";

/// The page frame: head with inline CSS, a centered column. `title` must already be escaped.
fn shell(title: &str, body: &str) -> String {
    format!(
        "<!doctype html>\n<html lang=\"en\">\n<head>\n<meta charset=\"utf-8\">\n\
<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
<meta name=\"robots\" content=\"noindex\">\n<title>{title}</title>\n<style>{CSS}</style>\n\
</head>\n<body>\n<main class=\"wrap\">\n{body}\n</main>\n</body>\n</html>\n"
    )
}

const FORM: &str = "<form class=\"scan-form\" action=\"/scan\" method=\"get\">\n\
<input class=\"url-input\" type=\"url\" name=\"url\" placeholder=\"https://your-site.example\" \
required autofocus spellcheck=\"false\" autocapitalize=\"off\" autocomplete=\"off\">\n\
<button class=\"btn\" type=\"submit\">Scan</button>\n</form>";

const NOTE: &str = "This runs one read-only pass against the URL you enter: it fetches the home page, \
a short list of well-known bait paths, and up to 20 same-origin scripts — nothing more, and it never \
follows links off the site. Scan a site you operate, or have permission to test. It is a quick safety \
check, not a full penetration test, and it stores nothing.";

fn index_page() -> String {
    let body = format!(
        "<h1>Wicketgate <span class=\"accent\">Web Audit</span></h1>\n\
<p class=\"lead\">Paste a URL for a read-only security report — leaked files, missing headers, \
exposed source maps, and secrets shipped to the browser.</p>\n\
{FORM}\n<p class=\"note\">{NOTE}</p>\n\
<p class=\"foot\">Read-only &middot; nothing is stored &middot; no external assets or tracking &middot; \
<a href=\"/healthz\">status</a></p>"
    );
    shell("Wicketgate Web Audit", &body)
}

fn error_page(message: &str) -> String {
    let body = format!(
        "<h1>Wicketgate <span class=\"accent\">Web Audit</span></h1>\n\
<p class=\"summary bad\">{}</p>\n{FORM}\n<p class=\"foot\"><a href=\"/\">&larr; Home</a></p>",
        escape(message)
    );
    shell("Wicketgate Web Audit — error", &body)
}

/// Render one category as a card: a clean message when there is nothing to report, otherwise the
/// findings and a one-line fix. `title`, `clean_msg` and `fix` are trusted constants; every string
/// in `findings` must already be escaped HTML.
fn category(out: &mut String, title: &str, findings: &[String], clean_msg: &str, fix: &str) {
    let _ = write!(out, "<section class=\"card\"><h2>{title}</h2>");
    if findings.is_empty() {
        let _ = write!(out, "<p class=\"ok\">{clean_msg}</p>");
    } else {
        let _ = out.write_str("<ul>");
        for f in findings {
            let _ = write!(out, "<li>{f}</li>");
        }
        let _ = write!(out, "</ul><p class=\"fix\"><strong>Fix:</strong> {fix}</p>");
    }
    let _ = out.write_str("</section>");
}

fn report_page(r: &Report) -> String {
    let mut body = String::new();

    let _ = write!(body, "<h1>Report</h1>\n<p class=\"target\">Target: <code>{}</code></p>", escape(&r.target));

    let count = r.finding_count();
    if r.is_clean() {
        let _ = body.write_str("<p class=\"summary ok\">&#10003; Clean — no findings on the checks that ran.</p>");
    } else {
        let plural = if count == 1 { "" } else { "s" };
        let _ = write!(body, "<p class=\"summary bad\">{count} finding{plural} to review.</p>");
    }

    // Leaked paths are checked whether or not the home page answers, so this section always applies.
    let leaks: Vec<String> = r.leaks.iter().map(|l| format!("<code>{}</code> &mdash; answered with HTTP {}", escape(l.path), l.status)).collect();
    category(
        &mut body,
        "Leaked paths",
        &leaks,
        "No bait paths answered with real content.",
        "These files should never be reachable. Remove them from what you deploy, or make your server return 404/403 for them.",
    );

    if !r.root_reachable {
        let _ = write!(
            body,
            "<section class=\"card\"><h2>Home page</h2>\
<p class=\"bad\">Could not reach {}: {}.</p>\
<p class=\"note\">The checks that read the home page (security headers, cookies, server disclosure, \
external scripts, source maps and secrets) were skipped.</p></section>",
            escape(&format!("{}/", r.target)),
            escape(r.root_error.as_deref().unwrap_or("no response"))
        );
        finish_report(&mut body, r);
        return shell(&format!("Audit — {}", escape(&r.target)), &body);
    }

    let headers: Vec<String> = r.headers.iter().filter(|h| h.applicable && !h.present).map(|h| format!("<code>{}</code>", escape(h.name))).collect();
    category(
        &mut body,
        "Security headers",
        &headers,
        "All recommended security headers that apply are present.",
        "Add these response headers at your web server, framework or CDN — a Content-Security-Policy and \
X-Content-Type-Options give the browser the most to work with.",
    );

    let cookies: Vec<String> =
        r.cookies.iter().map(|c| format!("<code>{}</code> &mdash; missing {}", escape(&c.name), escape(&c.missing.join(", ")))).collect();
    category(
        &mut body,
        "Cookies",
        &cookies,
        "No cookies set on the home page are missing protective attributes.",
        "Set the Secure, HttpOnly and SameSite attributes so cookies cannot be read by scripts or sent cross-site.",
    );

    let disclosures: Vec<String> = r.disclosures.iter().map(|d| format!("<code>{}</code>: {}", escape(d.header), escape(&d.value))).collect();
    category(
        &mut body,
        "Server disclosure",
        &disclosures,
        "No server or framework version banners found in the response headers.",
        "Strip the version number from the Server and X-Powered-By headers so they do not advertise exactly what to attack.",
    );

    let subresources: Vec<String> =
        r.subresources.iter().map(|s| format!("<code>{}</code> ({}) &mdash; {}", escape(&s.url), escape(s.kind), escape(s.issue))).collect();
    category(
        &mut body,
        "External scripts and styles",
        &subresources,
        "No unprotected third-party scripts or styles found.",
        "Add a Subresource Integrity (integrity=…) hash to third-party scripts and styles, and never load them over \
plain http on an https page.",
    );

    let maps: Vec<String> =
        r.exposed_maps.iter().map(|m| format!("<code>{}</code> &rarr; <code>{}</code>", escape(&m.script), escape(&m.map))).collect();
    category(
        &mut body,
        "Source maps",
        &maps,
        "No source maps were reachable.",
        "Do not deploy .map files to production, or block them at your server — they can hand back your original, unminified source.",
    );

    let secrets: Vec<String> = r
        .secrets
        .iter()
        .map(|s| format!("<code>{}</code> &mdash; {} (<code>{}</code>)", escape(&s.script), escape(&s.kind), escape(&s.preview)))
        .collect();
    category(
        &mut body,
        "Secrets shipped to the browser",
        &secrets,
        "No secret-shaped values found in the scripts checked.",
        "Rotate the exposed credential immediately and move it server-side; never ship API keys, tokens or private keys in \
browser JavaScript. This check is a heuristic — confirm each hit before acting.",
    );

    finish_report(&mut body, r);
    shell(&format!("Audit — {}", escape(&r.target)), &body)
}

/// The "what actually ran" line and the footer, shared by the reachable and unreachable paths.
fn finish_report(body: &mut String, r: &Report) {
    let _ = write!(
        body,
        "<p class=\"note\">Checked {} of {} bait paths and {} of {} same-origin scripts.</p>",
        r.leaks_checked,
        r.leaks_checked + r.leaks_skipped,
        r.scripts_checked,
        r.scripts_found
    );
    let _ = body.write_str("<p class=\"foot\"><a href=\"/\">&larr; Scan another URL</a> &middot; read-only &middot; nothing stored</p>");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_neutralizes_markup() {
        assert_eq!(escape("<script>\"x\"&'y'"), "&lt;script&gt;&quot;x&quot;&amp;&#39;y&#39;");
        assert_eq!(escape("plain text"), "plain text");
    }

    #[test]
    fn index_page_has_the_form() {
        let page = index_page();
        assert!(page.contains("<form"), "{page}");
        assert!(page.contains("action=\"/scan\""));
        assert!(page.contains("name=\"url\""));
    }

    #[test]
    fn error_page_escapes_the_message() {
        let page = error_page("bad <url> \"here\"");
        assert!(page.contains("bad &lt;url&gt; &quot;here&quot;"), "{page}");
        assert!(!page.contains("bad <url>"));
    }
}
