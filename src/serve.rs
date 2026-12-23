//! Accepting connections, for the proxy and for the dashboard.

use std::convert::Infallible;
use std::future::Future;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode, header};
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto;
use hyper_util::server::graceful::GracefulShutdown;
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::engine::Engine;
use crate::proxy::{Out, Proxy, respond};

pub async fn listen<F, Fut>(listener: TcpListener, mut stop: watch::Receiver<bool>, handler: F)
where
    F: Fn(Request<Incoming>, SocketAddr) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = Result<Response<Out>, Infallible>> + Send + 'static,
{
    let mut builder = auto::Builder::new(TokioExecutor::new());
    // A client that never finishes its headers must not hold a connection for ever.
    builder.http1().timer(TokioTimer::new()).header_read_timeout(Duration::from_secs(20)).keep_alive(true);
    builder.http2().timer(TokioTimer::new()).max_concurrent_streams(128);
    let builder = Arc::new(builder);
    let graceful = GracefulShutdown::new();
    loop {
        let (stream, peer) = tokio::select! {
            r = listener.accept() => match r {
                Ok(c) => c,
                Err(_) => {
                    // Usually too many open files: give existing connections time to end.
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
            _ = stop.changed() => break,
        };
        let _ = stream.set_nodelay(true);
        let (handler, builder, watcher) = (handler.clone(), builder.clone(), graceful.watcher());
        tokio::spawn(async move {
            let service = service_fn(move |req| handler(req, peer));
            let conn = builder.serve_connection_with_upgrades(TokioIo::new(stream), service).into_owned();
            let _ = watcher.watch(conn).await;
        });
    }
    drop(listener);
    let _ = tokio::time::timeout(Duration::from_secs(15), graceful.shutdown()).await;
}

pub async fn proxy(listener: TcpListener, engine: Arc<Engine>, stop: watch::Receiver<bool>) {
    let proxy = Arc::new(Proxy::new(engine));
    listen(listener, stop, move |req, peer| proxy.clone().handle(req, peer)).await;
}

/// Everything the dashboard needs, inside the program: path, type, content.
const FILES: &[(&str, &str, &[u8])] = &[
    ("/", "text/html; charset=utf-8", include_bytes!("../dashboard/index.html")),
    ("/style.css", "text/css; charset=utf-8", include_bytes!("../dashboard/style.css")),
    ("/app.js", "text/javascript; charset=utf-8", include_bytes!("../dashboard/app.js")),
    ("/logos.js", "text/javascript; charset=utf-8", include_bytes!("../dashboard/logos.js")),
    ("/fonts/inter-400.woff2", "font/woff2", include_bytes!("../dashboard/fonts/inter-400.woff2")),
    ("/fonts/inter-600.woff2", "font/woff2", include_bytes!("../dashboard/fonts/inter-600.woff2")),
    ("/fonts/inter-tight-700.woff2", "font/woff2", include_bytes!("../dashboard/fonts/inter-tight-700.woff2")),
    ("/fonts/jetbrains-mono-400.woff2", "font/woff2", include_bytes!("../dashboard/fonts/jetbrains-mono-400.woff2")),
];

pub async fn dashboard(listener: TcpListener, engine: Arc<Engine>, stop: watch::Receiver<bool>) {
    listen(listener, stop, move |req, _| {
        let r = show(&req, &engine);
        async move { Ok(r) }
    })
    .await;
}

fn show(req: &Request<Incoming>, engine: &Engine) -> Response<Out> {
    const PLAIN: &str = "text/plain; charset=utf-8";
    // A page on the open web must not be able to read this through a host name it controls.
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or_default();
    if !is_local_name(host) {
        return respond(StatusCode::MISDIRECTED_REQUEST, PLAIN, "Open the dashboard by its IP address or as localhost.\n");
    }
    if req.method() != Method::GET {
        return respond(StatusCode::METHOD_NOT_ALLOWED, PLAIN, "Read only.\n");
    }
    let mut r = match req.uri().path() {
        "/api/state" => respond(StatusCode::OK, "application/json", engine.snapshot().to_string()),
        "/metrics" => respond(StatusCode::OK, "text/plain; version=0.0.4", engine.metrics()),
        path => match FILES.iter().find(|f| f.0 == path) {
            Some((_, kind, body)) => respond(StatusCode::OK, kind, *body),
            None => respond(StatusCode::NOT_FOUND, PLAIN, "Not found.\n"),
        },
    };
    let policy = "default-src 'none'; style-src 'self' 'unsafe-inline'; script-src 'self'; font-src 'self'; connect-src 'self'; base-uri 'none'; frame-ancestors 'none'";
    r.headers_mut().insert(header::CONTENT_SECURITY_POLICY, header::HeaderValue::from_static(policy));
    r
}

fn is_local_name(host: &str) -> bool {
    let name =
        host.parse::<SocketAddr>().map(|a| a.ip().to_string()).unwrap_or_else(|_| host.trim_start_matches('[').trim_end_matches(']').to_owned());
    name.parse::<std::net::IpAddr>().is_ok() || name.split(':').next() == Some("localhost")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_dashboard_answers_only_to_addresses_and_localhost() {
        for ok in ["127.0.0.1:9180", "localhost:9180", "localhost", "[::1]:9180", "10.0.0.5"] {
            assert!(is_local_name(ok), "{ok}");
        }
        for bad in ["evil.example", "localhost.evil.example:9180", "", "127.0.0.1.evil.example"] {
            assert!(!is_local_name(bad), "{bad}");
        }
    }
}
