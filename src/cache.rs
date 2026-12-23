//! A small in-memory cache for responses the origin explicitly marks cacheable.
//!
//! Nothing is cached unless the origin says so with `Cache-Control: public, max-age=N` (or
//! `s-maxage`). A request carrying `Authorization` is never served from, or stored in, the
//! cache: handing one visitor's authenticated answer to another would be a real security bug,
//! not a performance one. A response naming anything other than `Accept-Encoding` in `Vary` is
//! left alone too: correctly keying on every value a site might vary by is more machinery than a
//! small cache is worth, and guessing wrong would mean showing someone the wrong page. A `Range`
//! request is never answered from, or allowed to populate, the cache either: this cache only
//! ever holds a whole representation, and serving a slice of one, or a whole one back to
//! something expecting a slice, is the kind of correctness bug real CDNs have shipped and later
//! had to fix. A response the origin itself already compressed is not cached, for the same
//! reason: a stored `Content-Encoding` would mean replaying one encoding to every later visitor
//! regardless of what that visitor's own request could actually read.
//!
//! An entry stays fresh for `max-age` seconds, then stale for a further grace period of the same
//! length: a stale hit is still answered at once, while a fresh copy is fetched in the
//! background so the next visitor gets it. Past that, it is gone, not served indefinitely stale.
//!
//! Only `GET` responses with a known `Content-Length` under a size cap are ever buffered to be
//! cached; everything else is left to stream exactly as it does without caching at all.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use hyper::HeaderMap;
use hyper::body::Bytes;
use hyper::header::{CACHE_CONTROL, CONTENT_ENCODING, CONTENT_LENGTH, HeaderName, HeaderValue, SET_COOKIE, VARY};

/// A response larger than this is never buffered to be cached.
pub const MAX_ENTRY_BYTES: u64 = 512 * 1024;
/// A cookie the origin set for one visitor is never replayed to another: never stored.
const NEVER_STORED: &[HeaderName] = &[SET_COOKIE];

#[derive(Clone)]
pub struct Entry {
    pub status: u16,
    pub headers: Vec<(HeaderName, HeaderValue)>,
    pub body: Bytes,
    stored_at: Instant,
    fresh_for: Duration,
    stale_for: Duration,
}

pub enum Lookup {
    /// Serve this, no origin work needed at all.
    Fresh(Entry),
    /// Serve this at once, but also refresh it in the background.
    Stale(Entry),
}

/// Whether, and for how long, a response may be cached. `None` covers every reason not to:
/// missing or zero `max-age`/`s-maxage`, `no-store`/`private`/`no-cache`, a `Vary` naming
/// anything but `Accept-Encoding`, a request that was not shareable, a non-`GET`/non-200, or a
/// response the origin already compressed itself.
///
/// That last one exists because this cache never varies its stored copy by the asker's own
/// `Accept-Encoding`: it either serves the one copy it has, or it doesn't cache the response at
/// all. A `Content-Encoding` on the stored copy would mean replaying, say, gzip bytes to a
/// visitor whose own request never said it could read gzip — [exactly what Cloudflare's own
/// cache fixed in 2026](https://developers.cloudflare.com/changelog/post/2026-11-24-range-requests-content-encoding/),
/// after it had been shipping a 206 whose bytes did not match what the client asked for.
pub fn freshness(method: &str, status: u16, shareable: bool, res: &HeaderMap) -> Option<Duration> {
    if method != "GET" || status != 200 || !shareable || res.get(CONTENT_ENCODING).is_some() {
        return None;
    }
    if let Some(v) = res.get(VARY).and_then(|v| v.to_str().ok())
        && v.split(',').any(|p| !p.trim().eq_ignore_ascii_case("accept-encoding"))
    {
        return None;
    }
    let cc = res.get(CACHE_CONTROL).and_then(|v| v.to_str().ok())?;
    let parts = cc.split(',').map(str::trim);
    if parts.clone().any(|p| p.eq_ignore_ascii_case("no-store") || p.eq_ignore_ascii_case("private") || p.eq_ignore_ascii_case("no-cache")) {
        return None;
    }
    let seconds = |want: &str| {
        parts.clone().find_map(|p| p.strip_prefix(want)).and_then(|rest| rest.strip_prefix('=')).and_then(|n| n.trim().parse::<u64>().ok())
    };
    let max_age = seconds("s-maxage").or_else(|| seconds("max-age"))?;
    (max_age > 0).then(|| Duration::from_secs(max_age))
}

/// Whether `len` is small enough, and known exactly enough, to buffer and cache.
pub fn fits(headers: &HeaderMap) -> Option<u64> {
    let len: u64 = headers.get(CONTENT_LENGTH)?.to_str().ok()?.parse().ok()?;
    (len <= MAX_ENTRY_BYTES).then_some(len)
}

impl Entry {
    pub fn new(status: u16, headers: &HeaderMap, body: Bytes, fresh_for: Duration) -> Self {
        let kept = headers.iter().filter(|(n, _)| !NEVER_STORED.contains(n)).map(|(n, v)| (n.clone(), v.clone())).collect();
        Self { status, headers: kept, body, stored_at: Instant::now(), fresh_for, stale_for: fresh_for }
    }

    fn look(&self) -> Lookup {
        if self.stored_at.elapsed() <= self.fresh_for { Lookup::Fresh(self.clone()) } else { Lookup::Stale(self.clone()) }
    }

    /// How long this has sat in the cache, for an `Age` header: a client doing its own
    /// freshness math on top of ours needs to know this is not fresh off the origin.
    pub fn age_s(&self) -> u64 {
        self.stored_at.elapsed().as_secs()
    }

    fn dead(&self) -> bool {
        self.stored_at.elapsed() > self.fresh_for + self.stale_for
    }

    fn size(&self) -> u64 {
        self.body.len() as u64 + self.headers.iter().map(|(n, v)| n.as_str().len() as u64 + v.len() as u64).sum::<u64>()
    }
}

#[derive(Default)]
pub struct Stats {
    pub hits: AtomicU64,
    pub stale_hits: AtomicU64,
    pub misses: AtomicU64,
    pub stored: AtomicU64,
}

pub struct Cache {
    budget_bytes: u64,
    used_bytes: Mutex<u64>,
    entries: Mutex<HashMap<String, Entry>>,
    /// Oldest first, so a full cache evicts the longest-held entry rather than a random one.
    order: Mutex<Vec<String>>,
    pub stats: Stats,
}

impl Cache {
    pub fn new(budget_bytes: u64) -> Self {
        Self { budget_bytes, used_bytes: Mutex::new(0), entries: Mutex::new(HashMap::new()), order: Mutex::new(Vec::new()), stats: Stats::default() }
    }

    pub fn get(&self, key: &str) -> Option<Lookup> {
        let mut entries = self.entries.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(entry) = entries.get(key) else {
            self.stats.misses.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        if entry.dead() {
            let size = entry.size();
            entries.remove(key);
            *self.used_bytes.lock().unwrap_or_else(std::sync::PoisonError::into_inner) -= size;
            self.stats.misses.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let look = entry.look();
        match look {
            Lookup::Fresh(_) => self.stats.hits.fetch_add(1, Ordering::Relaxed),
            Lookup::Stale(_) => self.stats.stale_hits.fetch_add(1, Ordering::Relaxed),
        };
        Some(look)
    }

    pub fn put(&self, key: String, entry: Entry) {
        let size = entry.size();
        if size > self.budget_bytes {
            return;
        }
        let mut entries = self.entries.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut used = self.used_bytes.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let mut order = self.order.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(old) = entries.insert(key.clone(), entry) {
            *used -= old.size();
            order.retain(|k| *k != key);
        }
        *used += size;
        order.push(key.clone());
        while *used > self.budget_bytes
            && !order.is_empty()
            && let Some(oldest) = order.first().cloned()
        {
            order.remove(0);
            if let Some(gone) = entries.remove(&oldest) {
                *used -= gone.size();
            }
        }
        self.stats.stored.fetch_add(1, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> serde_json::Value {
        let used = *self.used_bytes.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let n = self.entries.lock().unwrap_or_else(std::sync::PoisonError::into_inner).len();
        serde_json::json!({
            "entries": n,
            "used_bytes": used,
            "budget_bytes": self.budget_bytes,
            "hits": self.stats.hits.load(Ordering::Relaxed),
            "stale_hits": self.stats.stale_hits.load(Ordering::Relaxed),
            "misses": self.stats.misses.load(Ordering::Relaxed),
        })
    }
}

/// The part of a request that decides which cached answer it gets: the method does not need to
/// be in it, since only `GET` is ever cached.
pub fn key(host: &str, path: &str, query: Option<&str>) -> String {
    match query {
        Some(q) => format!("{host}{path}?{q}"),
        None => format!("{host}{path}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(HeaderName::from_static(k), HeaderValue::from_static(v));
        }
        h
    }

    #[test]
    fn only_a_public_max_age_answer_is_cacheable() {
        assert_eq!(freshness("GET", 200, true, &headers(&[("cache-control", "public, max-age=60")])), Some(Duration::from_secs(60)));
        assert_eq!(freshness("GET", 200, true, &headers(&[("cache-control", "s-maxage=30")])), Some(Duration::from_secs(30)));
        assert_eq!(freshness("GET", 200, true, &headers(&[])), None, "no Cache-Control at all");
        assert_eq!(freshness("GET", 200, true, &headers(&[("cache-control", "public")])), None, "no max-age");
        assert_eq!(freshness("GET", 200, true, &headers(&[("cache-control", "max-age=0")])), None, "zero is not cacheable");
        assert_eq!(freshness("GET", 200, true, &headers(&[("cache-control", "private, max-age=60")])), None);
        assert_eq!(freshness("GET", 200, true, &headers(&[("cache-control", "no-store, max-age=60")])), None);
        assert_eq!(freshness("POST", 200, true, &headers(&[("cache-control", "public, max-age=60")])), None, "only GET");
        assert_eq!(freshness("GET", 404, true, &headers(&[("cache-control", "public, max-age=60")])), None, "only 200 in v1");
    }

    #[test]
    fn credentials_are_never_cached_or_served_from_cache() {
        let cacheable = headers(&[("cache-control", "public, max-age=60")]);
        assert_eq!(freshness("GET", 200, false, &cacheable), None, "a request carrying Authorization, Cookie or Range is not shareable");
    }

    #[test]
    fn a_response_the_origin_already_compressed_is_not_cached() {
        assert_eq!(freshness("GET", 200, true, &headers(&[("cache-control", "public, max-age=60"), ("content-encoding", "gzip")])), None);
    }

    #[test]
    fn a_vary_beyond_accept_encoding_is_not_cached() {
        assert_eq!(
            freshness("GET", 200, true, &headers(&[("cache-control", "public, max-age=60"), ("vary", "Accept-Encoding")])),
            Some(Duration::from_secs(60)),
            "the one Vary a small cache can honour by always decompressing first"
        );
        assert_eq!(freshness("GET", 200, true, &headers(&[("cache-control", "public, max-age=60"), ("vary", "Cookie")])), None);
    }

    #[test]
    fn size_must_be_known_and_bounded() {
        assert_eq!(fits(&headers(&[("content-length", "1000")])), Some(1000));
        assert_eq!(fits(&headers(&[("content-length", "99999999")])), None, "too large to buffer");
        assert_eq!(fits(&headers(&[])), None, "chunked or unknown length is never cached");
    }

    #[test]
    fn a_cookie_the_origin_set_is_never_replayed() {
        let res = headers(&[("set-cookie", "session=secret"), ("content-type", "text/html")]);
        let e = Entry::new(200, &res, Bytes::from_static(b"hi"), Duration::from_secs(60));
        assert!(!e.headers.iter().any(|(n, _)| n == SET_COOKIE), "{:?}", e.headers);
        assert!(e.headers.iter().any(|(n, _)| n == "content-type"));
    }

    #[test]
    fn fresh_then_stale_then_gone() {
        let c = Cache::new(1_000_000);
        let short = Entry {
            fresh_for: Duration::from_millis(1),
            stale_for: Duration::from_millis(50),
            ..Entry::new(200, &HeaderMap::new(), Bytes::new(), Duration::ZERO)
        };
        c.put("k".into(), short);
        std::thread::sleep(Duration::from_millis(10));
        assert!(matches!(c.get("k"), Some(Lookup::Stale(_))));
        std::thread::sleep(Duration::from_millis(60));
        assert!(c.get("k").is_none(), "well past stale, so gone rather than served forever");
    }

    #[test]
    fn a_full_cache_drops_the_oldest_first() {
        let c = Cache::new(25);
        let e = |body: &'static [u8]| Entry::new(200, &HeaderMap::new(), Bytes::from_static(body), Duration::from_secs(60));
        c.put("a".into(), e(b"0123456789"));
        c.put("b".into(), e(b"0123456789"));
        c.put("c".into(), e(b"0123456789"));
        assert!(c.get("a").is_none(), "oldest evicted to make room");
        assert!(c.get("c").is_some());
    }

    #[test]
    fn an_entry_too_big_for_the_whole_budget_is_not_stored() {
        let c = Cache::new(5);
        c.put("a".into(), Entry::new(200, &HeaderMap::new(), Bytes::from_static(b"0123456789"), Duration::from_secs(60)));
        assert!(c.get("a").is_none());
    }

    #[test]
    fn keys_tell_hosts_and_queries_apart() {
        assert_ne!(key("a.example", "/x", None), key("b.example", "/x", None));
        assert_ne!(key("a.example", "/x", Some("q=1")), key("a.example", "/x", Some("q=2")));
        assert_eq!(key("a.example", "/x", None), key("a.example", "/x", None));
    }
}
