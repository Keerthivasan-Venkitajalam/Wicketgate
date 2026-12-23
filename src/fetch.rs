//! Keeps the published address lists and signing keys fresh.

use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Empty, Limited};
use hyper::body::Bytes;
use hyper::{Request, Uri};
use hyper_rustls::{HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;

use crate::bots::Directory;
use crate::engine::Engine;
use crate::signature::{WELL_KNOWN, origin_of};

const DAY: Duration = Duration::from_secs(24 * 3600);
const RETRY: Duration = Duration::from_secs(15 * 60);
const MAX_BYTES: usize = 4 * 1024 * 1024;
const AGENT: &str = concat!("wicketgate/", env!("CARGO_PKG_VERSION"));

type Https = Client<HttpsConnector<HttpConnector>, Empty<Bytes>>;

async fn get(client: &Https, url: &str) -> Result<Bytes, String> {
    let uri: Uri = url.parse().map_err(|_| "bad address".to_owned())?;
    let req = Request::get(uri).header("user-agent", AGENT).header("accept", "application/json").body(Empty::new()).map_err(|e| e.to_string())?;
    let work = async {
        // Redirects are not followed: a list that moved is a change worth noticing.
        let res = client.request(req).await.map_err(|e| e.to_string())?;
        if !res.status().is_success() {
            return Err(format!("HTTP {}", res.status().as_u16()));
        }
        Limited::new(res.into_body(), MAX_BYTES).collect().await.map(|b| b.to_bytes()).map_err(|e| e.to_string())
    };
    tokio::time::timeout(Duration::from_secs(20), work).await.map_err(|_| "timed out".to_owned())?
}

/// Fetches public lists only, so the simpler provider without post-quantum key exchange will do.
#[allow(deprecated)]
fn tls() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

pub async fn keep_fresh(engine: Arc<Engine>) {
    let https = HttpsConnectorBuilder::new()
        .with_provider_and_webpki_roots(tls())
        .expect("the built-in TLS settings are valid")
        .https_only()
        .enable_http1()
        .build();
    let client: Https = Client::builder(TokioExecutor::new()).build(https);
    loop {
        let mut failed = Vec::new();
        let (mut lists, mut ranges, mut keys) = (0, 0, 0);
        if engine.config.fetch_lists {
            for feed in Directory::feeds() {
                match get(&client, feed).await.and_then(|b| engine.load_ranges(feed, &b)) {
                    Ok(n) => {
                        lists += 1;
                        ranges += n;
                    }
                    Err(e) => failed.push(format!("{feed} ({e})")),
                }
            }
        }
        for agent in &engine.config.signed_agents {
            let Some(origin) = origin_of(agent) else { continue };
            match get(&client, &format!("{origin}{WELL_KNOWN}")).await.and_then(|b| engine.load_keys(&origin, &b)) {
                Ok(n) => keys += n,
                Err(e) => failed.push(format!("{origin} ({e})")),
            }
        }
        println!("bot lists: {ranges} address ranges from {lists} lists, {keys} signing keys");
        for f in &failed {
            eprintln!("bot lists: could not use {f}");
        }
        // Until a list arrives its bots count as unproven, never as impostors.
        tokio::time::sleep(if failed.is_empty() { DAY } else { RETRY }).await;
    }
}
