//! End-to-end tests for the wicketgate-web router. Each one drives the real [`axum::Router`] from
//! the library through `tower::ServiceExt::oneshot`, so there is no network bind to the service
//! itself. The JSON test stands up a tiny local mock HTTP server (plain `std::net::TcpListener`,
//! in the style of wicketgate-audit's own test server) and scans it, so the audit runs end to end
//! against a real socket. Everything is deterministic and local.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use tower::ServiceExt; // for `oneshot`

use wicketgate_web::app;

/// A minimal single-request-per-connection HTTP/1.1 mock: serves `body` as text/html on "/" and a
/// 404 on every other path. One thread per connection, so the audit's concurrent bait-path and
/// script fetches all get answered.
fn mock_site(body: &'static str) -> SocketAddr {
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
                let (status, reason, payload) = if path == "/" { (200, "OK", body) } else { (404, "Not Found", "not found") };
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{payload}",
                        payload.len()
                    )
                    .as_bytes(),
                );
            });
        }
    });
    addr
}

async fn body_text(resp: Response) -> String {
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX).await.unwrap();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn get(uri: &str) -> Request<Body> {
    Request::builder().uri(uri).body(Body::empty()).unwrap()
}

#[tokio::test]
async fn index_serves_the_form() {
    let resp = app().oneshot(get("/")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let text = body_text(resp).await;
    assert!(text.contains("<form"), "{text}");
    assert!(text.contains("action=\"/scan\""), "{text}");
    assert!(text.contains("name=\"url\""), "{text}");
}

#[tokio::test]
async fn healthz_is_ok() {
    let resp = app().oneshot(get("/healthz")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(body_text(resp).await, "ok");
}

#[tokio::test]
async fn api_scan_returns_a_json_report() {
    let addr = mock_site("<html><body>hello</body></html>");
    let resp = app().oneshot(get(&format!("/api/scan?url=http://{addr}"))).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);

    let ct = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_owned();
    assert!(ct.contains("application/json"), "content-type was {ct}");

    let text = body_text(resp).await;
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(v["root_reachable"], serde_json::json!(true), "{text}");
    assert!(v["target"].as_str().unwrap().contains(&addr.to_string()), "{text}");
    assert!(v["clean"].is_boolean(), "{text}");
    assert!(v["finding_count"].is_number(), "{text}");
    // A bare page sets none of the security headers, so it is not clean and has at least one finding.
    assert_eq!(v["clean"], serde_json::json!(false), "{text}");
    assert!(v["finding_count"].as_u64().unwrap() >= 1, "{text}");
}

#[tokio::test]
async fn api_scan_rejects_a_bad_scheme_with_400_json() {
    let resp = app().oneshot(get("/api/scan?url=ftp://example.com")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let v: serde_json::Value = serde_json::from_str(&body_text(resp).await).unwrap();
    assert!(v["error"].is_string(), "a bad url returns a small JSON error");
}

#[tokio::test]
async fn api_scan_requires_a_url() {
    let resp = app().oneshot(get("/api/scan")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let v: serde_json::Value = serde_json::from_str(&body_text(resp).await).unwrap();
    assert!(v["error"].is_string());
}

#[tokio::test]
async fn scan_html_rejects_a_bad_url_with_a_page() {
    let resp = app().oneshot(get("/scan?url=not-a-url")).await.unwrap();
    assert_eq!(resp.status(), StatusCode::BAD_REQUEST);
    let text = body_text(resp).await;
    assert!(text.contains("http://"), "the error page explains the scheme requirement: {text}");
    assert!(text.contains("<form"), "the error page lets you try again: {text}");
}

#[tokio::test]
async fn scan_html_renders_a_report_page() {
    let addr = mock_site("<html><body>hello</body></html>");
    let resp = app().oneshot(get(&format!("/scan?url=http://{addr}"))).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    let text = body_text(resp).await;
    assert!(text.contains("Report"), "{text}");
    assert!(text.contains("Security headers"), "{text}");
    assert!(text.contains(&addr.to_string()), "the escaped target is shown: {text}");
}
