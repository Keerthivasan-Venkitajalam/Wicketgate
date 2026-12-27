# wicketgate-core

**A small, pure-Rust Wicketgate gate that compiles to run anywhere.**

Wicketgate is a gate for small sites under crawler load: it learns what each page
costs and, when the server is short of capacity, makes the expensive pages take
turns while cheap pages and already-browsing visitors keep flowing. No CAPTCHA,
no client-side JavaScript, no account.

The full reverse proxy lives in the root crate and has a fuller engine of its
own, which budgets seconds of server time. This crate is **simpler**: it counts
requests in flight. The [benchmarks](../docs/benchmarks) were measured on the
proxy, not on this. It exists so a gate can run outside a Tokio server — most importantly on the **edge** (a Cloudflare Worker, a Durable
Object) and in **any JS runtime** (Node / Deno / Bun / the browser) through
WebAssembly.

## Pure by construction

`wicketgate-core` performs **no I/O of any kind**. That is what makes it portable
and what makes it compile to `wasm32-unknown-unknown`:

- **No network, no filesystem, no environment.**
- **No clock** — the caller passes the current time in as `now_ms: u64`.
- **No randomness** — the caller passes any cookie nonce in as `rand_nonce: u64`.
- **No threads, no `tokio`, no async.**

The only dependencies are [`hmac`] and [`sha2`] (RustCrypto), both of which build
cleanly for `wasm32-unknown-unknown` without `getrandom` or any OS shim. The
returning-visitor cookie's MAC is hex-encoded so no base64 dependency is needed.

```sh
cargo build -p wicketgate-core --target wasm32-unknown-unknown   # this is the point
```

## Single-threaded by design

[`Gate`] holds plain mutable state behind `&mut self` and takes **no locks**. Its
target hosts — a Worker isolate, a Durable Object, one JS event loop — are
single-threaded, so a mutex would be pure overhead. If you ever share a gate
across threads, wrap it yourself.

## What it does

Each request is **allowed** or **gated**:

1. **Open paths** (e.g. `/robots.txt`, `/.well-known/`) are never gated.
2. **Under budget** (fewer than `capacity` requests in flight) → allowed.
3. **Over budget** → cheap routes keep flowing; a returning visitor with a valid
   signed cookie is favored; a brand-new stranger on an expensive route is
   **gated** with HTTP 503, a `Retry-After`, a `Set-Cookie`, and a tiny no-JS
   self-refreshing waiting page.

Per-route cost is an **EWMA of measured latency**, keyed by a folded
`route_shape` (`GET /user/42/commit/9f3c…` and `GET /user/99/commit/77ab…`
collapse to `GET /user/#/commit/#`, folding numeric, long-hex, and UUID
segments). An unmeasured route is treated as expensive — when nothing is known,
protect the server. In **observe** mode nothing is ever blocked; the gate only
counts what it *would* have done.

This mirrors the proven TypeScript (`@wicketgate/node`) and Python (`wicketgate`)
adapters precisely. The Rust proxy does not use it.

## API sketch

```rust
use wicketgate_core::{Config, Decision, Gate, Mode};

let mut gate = Gate::new(Config {
    capacity: 8,
    mode: Mode::Protect,
    ..Config::default()
});

let secret = b"a-stable-production-secret";
let now_ms = /* host clock, ms */ 1_000;
let nonce  = /* host randomness   */ 42;

let (decision, admission) = gate.on_request(
    "GET", "/report/7",
    Some("wicket=v1.900.7.abcd…"), // raw Cookie header, or None
    now_ms, secret, nonce,
);

match decision {
    Decision::Allow => {
        let adm = admission.unwrap();
        // ...run the request, measure how long it took...
        gate.on_finish(adm, /* elapsed_ms */ 12.0);
    }
    Decision::Gate { status, retry_after_secs, set_cookie, body, content_type } => {
        // Send `status` (503) with Retry-After, the Set-Cookie, and `body`.
    }
}
```

Also exported: [`route_shape`], [`issue_cookie`] / [`verify_cookie`] (HMAC-SHA256,
constant-time verify, injected-time TTL), and [`waiting_page`].

## The bigger picture

```
                 ┌─────────────────────────┐
                 │      wicketgate-core      │  pure, no I/O, wasm-ready
                 │  (this crate: the brain)  │
                 └────────────┬──────────────┘
                              │ same decision, everywhere
              ┌───────────────┴┬────────────────────┐
              ▼                ▼                    ▼
        Edge adapter      JS/WASM bindings      future hosts
        (CF Worker /      (Node/Deno/Bun/       (any wasm runtime,
         Durable Object)   browser)              any `now_ms` clock)
```

The host supplies the three impure things the core refuses to invent — the clock
(`now_ms`), the randomness (`rand_nonce`), and the secret — and gets back a
decision that depends on nothing else.

## License

MIT. Part of the [Wicketgate](https://github.com/Keerthivasan-Venkitajalam/Wicketgate)
project.

[`hmac`]: https://crates.io/crates/hmac
[`sha2`]: https://crates.io/crates/sha2
