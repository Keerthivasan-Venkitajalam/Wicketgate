//! The reverse proxy: asks the engine, then passes the request on or answers it.

use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Instant;

use http_body_util::combinators::UnsyncBoxBody;
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::{Body, Bytes, Frame, Incoming, SizeHint};
use hyper::header::{self, HeaderMap, HeaderName, HeaderValue};
use hyper::{Method, Request, Response, StatusCode, Uri, Version};
use hyper_util::rt::TokioIo;

use crate::cache;
use crate::config::Mode;
use crate::config::Trusted;
use crate::decoy::{self, Kind as DecoyKind};
use crate::engine::{Answer, Decision, Engine, Visit};
use crate::gate::Verdict;
use crate::page;
use crate::pass::split_cookies;
use crate::slots::{Slot, Slots, hold};
use crate::upstream::{Lease, Upstream};

pub type Out = UnsyncBoxBody<Bytes, hyper::Error>;

const FORWARDED_FOR: HeaderName = HeaderName::from_static("x-forwarded-for");
const FORWARDED_PROTO: HeaderName = HeaderName::from_static("x-forwarded-proto");
const FORWARDED_HOST: HeaderName = HeaderName::from_static("x-forwarded-host");

type RefreshClient = hyper_util::client::legacy::Client<hyper_util::client::legacy::connect::HttpConnector, http_body_util::Empty<Bytes>>;

pub struct Proxy {
    engine: Arc<Engine>,
    trusted: Trusted,
    upstream: Arc<Upstream>,
    slots: Arc<Slots>,
    /// A separate connection to the site, used only to refresh a stale cache entry in the
    /// background: the main pool above takes real, streamed requests, not a synthetic one.
    refresh_client: RefreshClient,
}

impl Proxy {
    pub fn new(engine: Arc<Engine>) -> Self {
        let upstream: Uri = engine.config.upstream.parse().expect("checked at start");
        let authority = upstream.authority().expect("checked at start").to_string();
        let slots = Arc::new(Slots::new(engine.config.capacity));
        let refresh_client = hyper_util::client::legacy::Client::builder(hyper_util::rt::TokioExecutor::new())
            .build(hyper_util::client::legacy::connect::HttpConnector::new());
        Self { slots, trusted: Trusted::new(&engine.config.trusted_proxies), engine, upstream: Arc::new(Upstream::new(authority)), refresh_client }
    }

    pub async fn handle(self: Arc<Self>, mut req: Request<Incoming>, peer: SocketAddr) -> Result<Response<Out>, Infallible> {
        let peer = peer.ip().to_canonical();
        let from_proxy = self.trusted.has(peer);
        let forwarded = all(req.headers(), &FORWARDED_FOR);
        if !from_proxy && !forwarded.is_empty() && is_private(peer) {
            self.engine
                .warn(format!("{peer} looks like a reverse proxy but is not in trusted_proxies, so every visitor seems to come from one address"));
        }
        let ip = self.trusted.visitor(peer, &forwarded);
        let https = from_proxy && req.headers().get(&FORWARDED_PROTO).is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"https"));

        // HTTP/2 carries the host in the address, HTTP/1 in a header.
        let host =
            req.uri().authority().map(|a| a.to_string()).or_else(|| req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).map(String::from));
        let Some(host) = host else { return Ok(text(StatusCode::BAD_REQUEST, "A Host header is required.\n")) };
        let hosts = &self.engine.config.hosts;
        if !hosts.is_empty()
            && !hosts.iter().any(|h| {
                h.eq_ignore_ascii_case(
                    host.rsplit_once(':').map_or(host.as_str(), |(h, port)| if port.bytes().all(|b| b.is_ascii_digit()) { h } else { host.as_str() }),
                )
            })
        {
            return Ok(text(StatusCode::MISDIRECTED_REQUEST, "This server does not host that site.\n"));
        }

        let (path, query) = (req.uri().path().to_owned(), req.uri().query().map(String::from));
        // Shareable: the one answer this gives could be the right answer for anyone asking the
        // same thing, so it is the only kind of request the cache ever looks up or populates.
        // Credentials make an answer personal; a Range makes it a slice, not the whole page.
        // Anything that fails this still goes through the gate as normal, where a stolen bait
        // value is checked for regardless.
        let shareable = req.method() == Method::GET
            && !req.headers().contains_key(header::AUTHORIZATION)
            && !req.headers().contains_key(header::COOKIE)
            && !req.headers().contains_key(header::RANGE);
        if shareable
            && let Some(cache) = self.engine.cache()
            && let Some(hit) = cache.get(&cache::key(&host, &path, query.as_deref()))
        {
            let (entry, stale) = match hit {
                cache::Lookup::Fresh(e) => (e, false),
                cache::Lookup::Stale(e) => (e, true),
            };
            if stale {
                self.clone().refresh_cache(host.clone(), path.clone(), query.clone());
            }
            return Ok(cached_response(entry));
        }
        let decision = self.engine.arrive(&Visit {
            ip,
            method: req.method().as_str(),
            host: &host,
            path: &path,
            query: query.as_deref(),
            headers: req.headers(),
            https,
        });
        // A bait path never reaches the real site: it already said, more than once, that it
        // has nothing there. This comes after `arrive`, so reusing a stolen bait value is
        // still caught even against another decoy.
        if let Some(kind) = decision.decoy {
            let reply = if kind == DecoyKind::Login && req.method() == Method::POST {
                decoy::post_login(req.into_body(), self.engine.baiter()).await
            } else {
                decoy::get(kind, self.engine.baiter())
            };
            return Ok(reply);
        }
        match decision.act {
            Verdict::Admit => {}
            Verdict::Wait(s) => {
                let trap = self.engine.config.decoys.then(|| self.engine.baiter().trap_path());
                return Ok(wait(&decision, s, trap));
            }
            Verdict::Refuse => return Ok(refuse(&decision)),
        }

        let mut job = Job {
            engine: self.engine.clone(),
            decision,
            path,
            query,
            arrived: Instant::now(),
            start: Instant::now(),
            slot: None,
            slots: self.slots.clone(),
            company: 0,
            answer: None,
        };
        // While observing, the site is left exactly as it was.
        let slot = if self.engine.mode() == Mode::Observe {
            self.slots.force()
        } else {
            self.slots.enter(job.decision.lane, job.decision.expected_ms).await
        };
        job.begin(slot);

        let upgrade = upgrade_type(req.headers());
        let client_side = upgrade.is_some().then(|| hyper::upgrade::on(&mut req));
        let target = req.uri().path_and_query().map_or("/", |p| p.as_str()).to_owned();
        let Ok(uri) = target.parse::<Uri>() else {
            return Ok(text(StatusCode::BAD_REQUEST, "That address is not valid.\n"));
        };
        *req.uri_mut() = uri;
        *req.version_mut() = Version::HTTP_11;
        let kept = if from_proxy && !forwarded.is_empty() { format!("{forwarded}, {peer}") } else { peer.to_string() };
        let headers = req.headers_mut();
        clean(headers, upgrade.as_ref());
        strip_cookie(headers);
        set(headers, header::HOST, &host);
        set(headers, FORWARDED_FOR, &kept);
        if !from_proxy || !headers.contains_key(&FORWARDED_PROTO) {
            headers.insert(FORWARDED_PROTO, HeaderValue::from_static("http"));
        }
        if !from_proxy || !headers.contains_key(&FORWARDED_HOST) {
            set(headers, FORWARDED_HOST, &host);
        }

        let sent = {
            let answer = self.upstream.send(req);
            tokio::pin!(answer);
            tokio::select! {
                r = &mut answer => r,
                () = tokio::time::sleep(hold(job.decision.expected_ms)) => {
                    job.slot = None;
                    answer.await
                }
            }
        };
        let (mut res, lease) = match sent {
            Ok(r) => r,
            Err(e) => {
                self.engine.warn(format!("the site at {} is not answering: {e}", self.engine.config.upstream));
                return Ok(html(StatusCode::BAD_GATEWAY, page::unreachable()));
            }
        };
        job.answered(res.status());

        if res.status() == StatusCode::SWITCHING_PROTOCOLS {
            lease.detach();
            if let Some(client_side) = client_side {
                let server_side = hyper::upgrade::on(&mut res);
                tokio::spawn(async move {
                    if let (Ok(a), Ok(b)) = (client_side.await, server_side.await) {
                        let _ = tokio::io::copy_bidirectional(&mut TokioIo::new(a), &mut TokioIo::new(b)).await;
                    }
                });
            }
            return Ok(res.map(|_| Full::new(Bytes::new()).map_err(|never| match never {}).boxed_unsync()));
        }
        clean(res.headers_mut(), None);
        // Only on pages, so images and downloads stay cacheable.
        if let Some(c) = job.decision.cookie.as_deref().filter(|_| is_html(res.headers()))
            && let Ok(v) = HeaderValue::from_str(c)
        {
            res.headers_mut().append(header::SET_COOKIE, v);
        }
        let status = res.status().as_u16();
        let eligible = shareable.then(|| self.engine.cache()).flatten().and_then(|cache| {
            let fresh_for = cache::freshness("GET", status, shareable, res.headers())?;
            let len = cache::fits(res.headers())?;
            Some((cache, fresh_for, len))
        });
        if let Some((cache, fresh_for, len)) = eligible {
            // Buffered rather than streamed: only reached for a response the origin marked
            // cacheable and bounded in size, so the rest of the site keeps streaming untouched.
            let headers = res.headers().clone();
            let key = cache::key(&host, &job.path, job.query.as_deref());
            match Limited::new(res.into_body(), len as usize).collect().await {
                Ok(collected) => {
                    let bytes = collected.to_bytes();
                    cache.put(key, cache::Entry::new(status, &headers, bytes.clone(), fresh_for));
                    if let Some(a) = &mut job.answer {
                        a.bytes = bytes.len() as u64;
                    }
                    self.upstream.done(lease);
                    let mut r = Response::new(Full::new(bytes).map_err(|never| match never {}).boxed_unsync());
                    *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
                    *r.headers_mut() = headers;
                    return Ok(r);
                }
                Err(_) => {
                    // The body did not match its own Content-Length: too rare to special-case
                    // further, and the connection is in an unknown state, so it is not reused.
                    self.engine.warn(format!("the site at {} sent a body that did not match its own length", self.engine.config.upstream));
                    return Ok(html(StatusCode::BAD_GATEWAY, page::unreachable()));
                }
            }
        }
        let upstream = self.upstream.clone();
        Ok(res.map(|inner| Metered { inner, bytes: 0, ended: false, lease: Some(lease), upstream, job }.boxed_unsync()))
    }

    /// Refreshes one stale cache entry in the background: a direct fetch to the real site,
    /// outside the gate entirely, the same way the decoy patrol checks a bait path.
    fn refresh_cache(self: Arc<Self>, host: String, path: String, query: Option<String>) {
        tokio::spawn(async move {
            let qs = query.as_deref().map(|q| format!("?{q}")).unwrap_or_default();
            let Ok(req) = Request::get(format!("{}{path}{qs}", self.engine.config.upstream))
                .header(header::HOST, &host)
                .body(http_body_util::Empty::<Bytes>::new())
            else {
                return;
            };
            let Ok(Ok(res)) = tokio::time::timeout(std::time::Duration::from_secs(10), self.refresh_client.request(req)).await else { return };
            let status = res.status().as_u16();
            let Some(cache) = self.engine.cache() else { return };
            let Some(fresh_for) = cache::freshness("GET", status, true, res.headers()) else { return };
            let Some(len) = cache::fits(res.headers()) else { return };
            let headers = res.headers().clone();
            let Ok(collected) = Limited::new(res.into_body(), len as usize).collect().await else { return };
            cache.put(cache::key(&host, &path, query.as_deref()), cache::Entry::new(status, &headers, collected.to_bytes(), fresh_for));
        });
    }
}

/// One request on its way. Whatever happens to it, the engine hears about it exactly once.
struct Job {
    engine: Arc<Engine>,
    decision: Decision,
    path: String,
    query: Option<String>,
    arrived: Instant,
    start: Instant,
    slot: Option<Slot>,
    slots: Arc<Slots>,
    /// Requests the site was working on when this one reached it.
    company: u32,
    answer: Option<Answer>,
}

impl Job {
    fn begin(&mut self, slot: Slot) {
        self.start = Instant::now();
        self.company = slot.company;
        self.slot = Some(slot);
    }

    /// The site has answered, which ends its work even if the bytes still take a while.
    fn answered(&mut self, status: StatusCode) {
        let now = self.slots.working() + u32::from(self.slot.is_none());
        self.slot = None;
        self.engine.answered(&self.decision);
        self.answer = Some(Answer {
            status: status.as_u16(),
            work_ms: self.start.elapsed().as_secs_f64() * 1000.0,
            total_ms: self.arrived.elapsed().as_secs_f64() * 1000.0,
            bytes: 0,
            company: f64::from(self.company + now) / 2.0,
        });
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        self.engine.finish(&self.decision, &self.path, self.query.as_deref(), self.answer.take());
    }
}

/// Counts what passes through and reports when the last byte is gone.
struct Metered {
    inner: Incoming,
    bytes: u64,
    ended: bool,
    lease: Option<Lease>,
    upstream: Arc<Upstream>,
    job: Job,
}

impl Body for Metered {
    type Data = Bytes;
    type Error = hyper::Error;

    fn poll_frame(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, hyper::Error>>> {
        let me = self.get_mut();
        let polled = Pin::new(&mut me.inner).poll_frame(cx);
        match &polled {
            Poll::Ready(Some(Ok(f))) => me.bytes += f.data_ref().map_or(0, |d| d.len() as u64),
            Poll::Ready(None) => me.ended = true,
            _ => {}
        }
        polled
    }
    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }
    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl Drop for Metered {
    fn drop(&mut self) {
        if let Some(a) = &mut self.job.answer {
            a.bytes = self.bytes;
        }
        // Read to the end: the connection can serve someone else. Otherwise it closes here.
        if let Some(l) = self.lease.take().filter(|_| self.ended || self.inner.is_end_stream()) {
            self.upstream.done(l);
        }
    }
}

/// A cached answer, with its stored headers (a cookie the origin set for someone else was
/// already left out when it was stored) plus how long it has sat here.
fn cached_response(e: cache::Entry) -> Response<Out> {
    let age = e.age_s();
    let mut r = Response::new(Full::new(e.body).map_err(|never| match never {}).boxed_unsync());
    *r.status_mut() = StatusCode::from_u16(e.status).unwrap_or(StatusCode::OK);
    for (name, value) in e.headers {
        r.headers_mut().append(name, value);
    }
    r.headers_mut().insert(header::AGE, age.into());
    r
}

fn wait(d: &Decision, seconds: u32, trap: Option<&str>) -> Response<Out> {
    let mut r = if d.wants_page {
        html(StatusCode::SERVICE_UNAVAILABLE, page::waiting(seconds, trap))
    } else {
        text(StatusCode::TOO_MANY_REQUESTS, "This site is busy. Please try again in a moment.\n")
    };
    r.headers_mut().insert(header::RETRY_AFTER, seconds.into());
    if let Some(v) = d.cookie.as_deref().and_then(|c| HeaderValue::from_str(c).ok()) {
        r.headers_mut().insert(header::SET_COOKIE, v);
    }
    r
}

fn refuse(d: &Decision) -> Response<Out> {
    text(StatusCode::FORBIDDEN, &format!("Not allowed: {}.\nCrawlers may read /robots.txt.\n", d.why))
}

pub fn respond(status: StatusCode, kind: &'static str, body: impl Into<Bytes>) -> Response<Out> {
    let mut r = Response::new(Full::new(body.into()).map_err(|never| match never {}).boxed_unsync());
    *r.status_mut() = status;
    r.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    r
}

fn html(status: StatusCode, body: String) -> Response<Out> {
    respond(status, "text/html; charset=utf-8", body)
}

fn text(status: StatusCode, body: &str) -> Response<Out> {
    respond(status, "text/plain; charset=utf-8", body.to_owned())
}

fn set(h: &mut HeaderMap, name: HeaderName, value: &str) {
    if let Ok(v) = HeaderValue::from_str(value) {
        h.insert(name, v);
    }
}

fn all(h: &HeaderMap, name: &HeaderName) -> String {
    h.get_all(name).iter().filter_map(|v| v.to_str().ok()).collect::<Vec<_>>().join(", ")
}

fn is_html(h: &HeaderMap) -> bool {
    h.get(header::CONTENT_TYPE).is_some_and(|v| v.as_bytes().starts_with(b"text/html"))
}

fn is_private(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => a.is_private() || a.is_loopback() || a.is_link_local(),
        IpAddr::V6(a) => a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local(),
    }
}

fn upgrade_type(h: &HeaderMap) -> Option<HeaderValue> {
    let asked = all(h, &header::CONNECTION).split(',').any(|t| t.trim().eq_ignore_ascii_case("upgrade"));
    asked.then(|| h.get(header::UPGRADE).cloned()).flatten()
}

/// Removes headers that belong to one connection, not to the request.
fn clean(h: &mut HeaderMap, upgrade: Option<&HeaderValue>) {
    let named: Vec<HeaderName> = all(h, &header::CONNECTION).split(',').filter_map(|t| t.trim().parse().ok()).collect();
    for name in named {
        h.remove(name);
    }
    for name in [
        header::CONNECTION,
        header::PROXY_AUTHENTICATE,
        header::PROXY_AUTHORIZATION,
        header::TE,
        header::TRAILER,
        header::TRANSFER_ENCODING,
        header::UPGRADE,
        HeaderName::from_static("keep-alive"),
        HeaderName::from_static("proxy-connection"),
    ] {
        h.remove(name);
    }
    if let Some(u) = upgrade {
        h.insert(header::UPGRADE, u.clone());
        h.insert(header::CONNECTION, HeaderValue::from_static("upgrade"));
    }
}

fn strip_cookie(h: &mut HeaderMap) {
    let old: Vec<HeaderValue> = h.get_all(header::COOKIE).iter().cloned().collect();
    if !old.iter().any(|v| v.to_str().is_ok_and(|s| split_cookies(s).0.is_some())) {
        return;
    }
    h.remove(header::COOKIE);
    for v in old {
        match v.to_str().map(split_cookies) {
            Ok((_, rest)) if rest.is_empty() => {}
            Ok((_, rest)) => {
                if let Ok(v) = HeaderValue::from_str(&rest) {
                    h.append(header::COOKIE, v);
                }
            }
            Err(_) => {
                h.append(header::COOKIE, v);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(*k, HeaderValue::from_static(v));
        }
        h
    }

    #[test]
    fn connection_headers_do_not_travel() {
        let mut h = map(&[("connection", "close, X-Secret"), ("x-secret", "1"), ("keep-alive", "5"), ("te", "trailers"), ("accept", "*/*")]);
        clean(&mut h, None);
        assert_eq!(h, map(&[("accept", "*/*")]));
    }

    #[test]
    fn websocket_headers_do() {
        let mut h = map(&[("connection", "keep-alive, Upgrade"), ("upgrade", "websocket"), ("sec-websocket-key", "k")]);
        let u = upgrade_type(&h);
        clean(&mut h, u.as_ref());
        assert_eq!(h.get("upgrade").unwrap(), "websocket");
        assert_eq!(h.get("connection").unwrap(), "upgrade");
        assert_eq!(upgrade_type(&map(&[("upgrade", "h2c")])), None, "an Upgrade header alone asks for nothing");
    }

    #[test]
    fn the_site_never_sees_our_cookie() {
        let mut h = map(&[("cookie", "a=1; wicket=zzz"), ("cookie", "wicket=yyy")]);
        strip_cookie(&mut h);
        assert_eq!(h, map(&[("cookie", "a=1")]));
        let mut untouched = map(&[("cookie", "a=1;b=2")]);
        strip_cookie(&mut untouched);
        assert_eq!(untouched, map(&[("cookie", "a=1;b=2")]));
    }
}
