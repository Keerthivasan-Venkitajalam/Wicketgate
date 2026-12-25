//! Binary entry point for wicketgate-web: bind a listener and serve the router from the library.
//! See the crate-level docs in `lib.rs` for what the service does and its safety properties.

#![forbid(unsafe_code)]

use wicketgate_web::{DEFAULT_ADDR, ENV_ADDR, app};

#[tokio::main]
async fn main() {
    let addr = std::env::var(ENV_ADDR).unwrap_or_else(|_| DEFAULT_ADDR.to_owned());

    let listener = match tokio::net::TcpListener::bind(&addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("wicketgate-web: could not bind {addr}: {e}");
            std::process::exit(1);
        }
    };
    let shown = listener.local_addr().map_or_else(|_| addr.clone(), |a| a.to_string());
    println!("wicketgate-web listening on http://{shown}");

    if let Err(e) = axum::serve(listener, app()).await {
        eprintln!("wicketgate-web: server error: {e}");
        std::process::exit(1);
    }
}
