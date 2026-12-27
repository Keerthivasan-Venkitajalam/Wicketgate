# wicketgate-cloudflare

**A Wicketgate gate at the edge — a Cloudflare Worker, written in Rust and
compiled to WebAssembly, that fronts your origin and makes expensive pages take
turns under crawler load.**

This adapter runs [`wicketgate-core`](../../wicketgate-core), compiled to
`wasm32-unknown-unknown`. That is a smaller gate than the one inside the native
Rust proxy: it counts requests in flight, where the proxy budgets seconds of
server time. The published benchmarks were measured on the proxy, not on this.

```
        client ──▶ Cloudflare Worker (this crate, WASM)
                        │  1. ask for a decision
                        ▼
                 Durable Object  ──  owns ONE wicketgate_core::Gate
                        │              (shared in-flight budget + route costs)
            Allow ◀─────┤─────▶ Gate (503)
              │                   │
   2. fetch ORIGIN,         relay the 503 waiting
      measure elapsed       page straight back
              │
   3. report elapsed back to the Durable Object (after the response,
      via ctx.wait_until, so it adds no client latency)
```

## Why a Durable Object — and the honest tradeoff

Wicketgate rations by a **shared budget**: it counts how many requests are in
flight and learns what each route costs, then — when the server is short of
capacity — lets cheap routes and already-browsing visitors through while a
brand-new stranger on an expensive route waits. That only works if the counting
happens in **one** place.

A Worker is the opposite of one place: it runs as many short-lived isolates,
spread across the globe, sharing nothing. So the budget lives in a single
**Durable Object** that owns one `Gate`. Every request asks that one object for a
decision.

- ✅ **This makes the rationing real.** The in-flight count and the learned
  per-route EWMA cost are genuinely shared across every edge isolate and every
  colo — not guessed per-isolate.
- ⚠️ **It costs a hop.** Each request takes a round trip to the Durable Object to
  get its decision (and Durable Object requests are billed). We keep the
  *second* interaction — reporting how long the origin took (`on_finish`) — off
  the client's critical path with `ctx.wait_until`, so only the one decision hop
  adds latency. A single global Durable Object is also a serialization point; see
  **Scaling / sharding** below.
- Without a Durable Object you could only get **approximate, per-isolate**
  rationing (each isolate counting its own slice of traffic) — which for a gate
  whose whole job is to protect a shared origin is close to useless. We chose
  correctness.

## What this adapter is — and is NOT

This is the **gate**, at the edge: cost-aware admission, the returning-visitor
cookie, open paths, and the no-JavaScript 503 waiting page. That is the whole of
`wicketgate-core`, faithfully.

It is **not** the full Wicketgate reverse proxy. The following live only in the
native Rust proxy (the root crate) and are **not** part of this Worker:

- verified-bot allow-listing / bot-list checks (`web-bot-auth`, signatures);
- decoys / tarpits for bad actors;
- the response cache;
- WAF-style rules and the richer configuration file;
- the audit library, Courier, and the shields/dashboard.

If you need those, run the native proxy. Use this adapter when you want the
*gate's* protection applied at Cloudflare's edge, in front of an origin.

## Behavior

Per request the gate decides, exactly as every Wicketgate adapter does:

1. **Open path** (e.g. `/robots.txt`, `/.well-known/`) → always allowed.
2. **Under budget** (fewer than `CAPACITY` in flight) → allowed.
3. **Over budget** → cheap routes keep flowing; a returning visitor with a valid
   signed cookie is favored; a brand-new stranger on an expensive (or
   not-yet-measured) route is **gated**: HTTP 503, a `Retry-After`, a
   `Set-Cookie`, and a tiny self-refreshing no-JS waiting page.

Per-route cost is an EWMA of measured origin latency, keyed by a folded route
shape (`GET /user/42` and `GET /user/99` collapse to `GET /user/#`). In
**observe** mode nothing is ever blocked — the gate only counts what it *would*
have gated.

## Configuration

All config is environment variables (`[vars]` in `wrangler.toml`), with the
cookie-signing key as a secret. Defaults match `wicketgate-core`.

| Variable        | Default                      | Meaning                                                        |
|-----------------|------------------------------|----------------------------------------------------------------|
| `ORIGIN`        | — (**required**)             | The origin to front, scheme + host, e.g. `https://app.example.com`. |
| `MODE`          | `observe` (code fallback)    | `protect` enforces; `observe` only counts. `wrangler.toml` ships `protect`. |
| `CAPACITY`      | `8`                          | Max in-flight before the gate starts favoring.                 |
| `PATIENCE_MS`   | `4000`                       | How long a gated stranger is asked to wait.                    |
| `EXPENSIVE_MS`  | `150`                        | EWMA at/above this (ms) ⇒ the route is "expensive".            |
| `COOKIE_TTL_MS` | `3600000`                    | Returning-visitor cookie lifetime.                             |
| `COOKIE_NAME`   | `wicket`                     | Cookie name.                                                   |
| `OPEN_PATHS`    | `/robots.txt,/.well-known/`  | Comma-separated never-gated paths (trailing `/` = prefix).     |
| `GATE_SHARD`    | `global`                     | Name of the single shared Durable Object instance.            |
| `STATS_PATH`    | *(unset ⇒ disabled)*         | If set, serves a JSON stats snapshot at this path.             |
| `WICKET_SECRET` | *(insecure fallback)*        | **Secret.** HMAC key for cookies. `wrangler secret put WICKET_SECRET`. |

If `WICKET_SECRET` is unset the Worker uses a public, **insecure** development key
and logs a loud warning — fine for a first `--dry-run`, never for production.

## Scaling / sharding

One global Durable Object means one global budget — correct, but also a single
instance every request routes through. If that becomes a bottleneck you can shard
by setting `GATE_SHARD` per region/colo (e.g. from `cf.colo`), which trades the
single global budget for **per-shard** budgets. That is a deliberate
correctness-vs-throughput choice; the default is a single honest global budget.

## Build & deploy

See [DEPLOY.md](./DEPLOY.md). In short:

```sh
rustup target add wasm32-unknown-unknown
npm i -g wrangler          # or: npm i -D wrangler  && npx wrangler ...
wrangler deploy --dry-run --outdir dist   # build via worker-build, no deploy
wrangler secret put WICKET_SECRET
wrangler deploy            # needs YOUR Cloudflare account
```

## License

MIT. Part of the [Wicketgate](https://github.com/Keerthivasan-Venkitajalam/Wicketgate)
project.
