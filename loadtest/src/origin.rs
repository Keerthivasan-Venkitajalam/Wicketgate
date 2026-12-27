//! A stand-in for a small, real site under load: a git-forge-shaped cost model where a few kinds
//! of page are expensive, and a worker pool so the site can only work on so many at once. Excess
//! requests queue on the pool, exactly as a concurrency-limited backend does, which is what makes
//! the difference between "with the gate" and "without" show up as the people's page time.

use std::convert::Infallible;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::service::service_fn;
use hyper::{Request, Response, header};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto;
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};

/// Server-side work one kind of page takes, in milliseconds. The same shape the README's demo
/// uses: assets are free, the front page is cheap, and commit / blame / archive renders are the
/// expensive pages a crawler loves and a forge owner dreads.
pub fn cost_ms(path: &str) -> u64 {
    if path.starts_with("/assets/") {
        0
    } else if path.contains("/archive/") {
        1500
    } else if path.contains("/blame/") {
        500
    } else if path.contains("/commit/") {
        350
    } else if path == "/" {
        25
    } else {
        60
    }
}

/// How busy the site's workers were, in worker-milliseconds, so the caller can report utilisation.
pub type Busy = Arc<AtomicU64>;

/// Counts the time a worker is taken, also when the request is cancelled halfway through.
struct Work(Instant, Busy);

impl Drop for Work {
    fn drop(&mut self) {
        self.1.fetch_add(self.0.elapsed().as_millis() as u64, Ordering::Relaxed);
    }
}

/// Runs the origin until `stop` flips. `workers` is how many requests it can work on at once;
/// everything else queues for a worker, which is what a flood does to a real backend.
pub async fn serve(listener: TcpListener, workers: usize, busy: Busy, mut stop: watch::Receiver<bool>) {
    let cores = Arc::new(Semaphore::new(workers.max(1)));
    // A roughly realistic page body (~8 KB) so bytes-sent is not zero; assets are tiny.
    let page: Bytes = Bytes::from(vec![b' '; 8 * 1024]);
    let asset: Bytes = Bytes::from_static(b"/* asset */\n");
    let builder = Arc::new(auto::Builder::new(TokioExecutor::new()));
    loop {
        let (stream, _peer) = tokio::select! {
            r = listener.accept() => match r {
                Ok(c) => c,
                Err(_) => { tokio::time::sleep(Duration::from_millis(20)).await; continue; }
            },
            _ = stop.changed() => break,
        };
        let _ = stream.set_nodelay(true);
        let (cores, busy, page, asset, builder) = (cores.clone(), busy.clone(), page.clone(), asset.clone(), builder.clone());
        tokio::spawn(async move {
            let service = service_fn(move |req: Request<Incoming>| {
                let (cores, busy, page, asset) = (cores.clone(), busy.clone(), page.clone(), asset.clone());
                async move {
                    let path = req.uri().path();
                    let is_asset = path.starts_with("/assets/");
                    let ms = cost_ms(path);
                    if ms > 0 {
                        // Queue for a worker, then hold it for the page's service time. A request
                        // that cannot get a worker waits here, which is the backend's own backlog.
                        let _permit = cores.acquire().await.expect("semaphore open");
                        let _work = Work(Instant::now(), busy);
                        tokio::time::sleep(Duration::from_millis(ms)).await;
                    }
                    let body = if is_asset { asset.clone() } else { page.clone() };
                    let mut r = Response::new(Full::new(body));
                    let kind = if is_asset { "text/css; charset=utf-8" } else { "text/html; charset=utf-8" };
                    r.headers_mut().insert(header::CONTENT_TYPE, header::HeaderValue::from_static(kind));
                    Ok::<_, Infallible>(r)
                }
            });
            let _ = builder.serve_connection(TokioIo::new(stream), service).await;
        });
    }
}
