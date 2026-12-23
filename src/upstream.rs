//! Connections to the site.
//!
//! A request whose visitor has left must stop costing anything, so its connection is
//! closed at once and the site can notice. Pools that keep connections alive until the
//! answer arrives let a flood of abandoned requests work on long after everyone has gone.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use hyper::body::Incoming;
use hyper::client::conn::http1::{SendRequest, handshake};
use hyper::{Request, Response};
use hyper_util::rt::TokioIo;
use tokio::net::TcpStream;
use tokio::task::AbortHandle;

const IDLE: usize = 64;
/// Shorter than the keep-alive of common servers, so an idle connection is rarely stale.
const IDLE_FOR: Duration = Duration::from_secs(4);

struct Idle {
    sender: SendRequest<Incoming>,
    task: AbortHandle,
    since: Instant,
}

pub struct Upstream {
    authority: String,
    idle: Mutex<Vec<Idle>>,
}

/// Held while a request is under way. Dropping it early closes the connection.
pub struct Lease {
    idle: Option<Idle>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        if let Some(i) = self.idle.take() {
            i.task.abort();
        }
    }
}

impl Upstream {
    pub fn new(authority: String) -> Self {
        Self { authority, idle: Mutex::new(Vec::new()) }
    }

    pub async fn send(&self, mut req: Request<Incoming>) -> Result<(Response<Incoming>, Lease), String> {
        // An idle connection may have been closed a moment ago. The request comes back unsent then.
        while let Some(i) = self.take() {
            let mut lease = Lease { idle: Some(i) };
            let Some(i) = lease.idle.as_mut() else { break };
            if i.sender.ready().await.is_err() {
                continue;
            }
            match i.sender.try_send_request(req).await {
                Ok(res) => return Ok((res, lease)),
                Err(mut e) => match e.take_message() {
                    Some(unsent) => req = unsent,
                    None => return Err(e.into_error().to_string()),
                },
            }
        }
        let connect = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect(self.authority.as_str()));
        let stream = connect.await.map_err(|_| "connecting took too long".to_owned())?.map_err(|e| e.to_string())?;
        let _ = stream.set_nodelay(true);
        let (sender, conn) = handshake(TokioIo::new(stream)).await.map_err(|e| e.to_string())?;
        let task = tokio::spawn(async move {
            let _ = conn.with_upgrades().await;
        })
        .abort_handle();
        let mut lease = Lease { idle: Some(Idle { sender, task, since: Instant::now() }) };
        let Some(i) = lease.idle.as_mut() else { return Err("no connection".into()) };
        let res = i.sender.send_request(req).await.map_err(|e| e.to_string())?;
        Ok((res, lease))
    }

    fn take(&self) -> Option<Idle> {
        let mut idle = self.idle.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        idle.retain(|i| {
            let fresh = i.since.elapsed() < IDLE_FOR && !i.sender.is_closed();
            if !fresh {
                i.task.abort();
            }
            fresh
        });
        idle.pop()
    }

    /// Gives a connection back once its answer has been read to the end.
    pub fn done(&self, mut lease: Lease) {
        let Some(mut i) = lease.idle.take() else { return };
        i.since = Instant::now();
        let mut idle = self.idle.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if idle.len() < IDLE && !i.sender.is_closed() {
            idle.push(i);
        } else {
            i.task.abort();
        }
    }
}

impl Lease {
    /// Lets the connection live on by itself, for WebSockets.
    pub fn detach(mut self) {
        self.idle.take();
    }
}
