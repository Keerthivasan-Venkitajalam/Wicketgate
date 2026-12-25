# Deploying the Wicketgate edge gate

This Worker is written in Rust and compiled to WebAssembly with
[`workers-rs`](https://github.com/cloudflare/workers-rs). Deploying it needs
**your own Cloudflare account** — this repo never ships credentials, and you
should never paste any into a tool.

## Prerequisites

- **Rust** with the wasm target:
  ```sh
  rustup target add wasm32-unknown-unknown
  ```
- **Node.js + npm** (for `wrangler`, Cloudflare's CLI).
- A **Cloudflare account** (for the real deploy only; not needed to build).

`worker-build` and `wasm-opt` are fetched automatically by the build command in
`wrangler.toml` — you do not have to install them by hand.

## 1. Build locally (no account needed)

The barebones check — proves the Worker + core compile to valid WebAssembly:

```sh
cd adapters/cloudflare
cargo build --target wasm32-unknown-unknown
```

The full edge bundle, via `worker-build`, **without deploying**:

```sh
cd adapters/cloudflare
npm i -D wrangler          # or rely on npx below
npx wrangler deploy --dry-run --outdir dist
```

`--dry-run` runs the whole build pipeline (`cargo install worker-build &&
worker-build --release`, then wrangler's bundler) and writes the output to
`dist/` **without uploading anything**. This is the safest way to confirm the
Worker is deployable.

## 2. Configure

Edit `wrangler.toml`:

- Set **`ORIGIN`** to the origin you want to front, e.g.
  `ORIGIN = "https://app.example.com"`.
- Pick **`MODE`**: start with `observe` to watch what *would* be gated, then flip
  to `protect` to enforce.
- Tune `CAPACITY` (a good first guess is your origin's core count) and
  `PATIENCE_MS`.

Set the cookie-signing secret (this is a **secret**, never a `[vars]` entry):

```sh
npx wrangler secret put WICKET_SECRET
# paste a long random string when prompted
```

> If `WICKET_SECRET` is unset, the Worker falls back to a public, **insecure**
> development key and logs a loud warning. Always set a real one before going
> live.

## 3. Deploy (needs your Cloudflare account)

```sh
npx wrangler login        # opens a browser to authorize YOUR account
npx wrangler deploy
```

The first deploy also provisions the `GateObject` Durable Object class declared in
the `[[migrations]]` block. `new_sqlite_classes` is used so the object is allowed
to run on the Workers **Free** plan as well as paid plans; the gate keeps its
state in memory and uses no storage, so the backend choice does not affect
behavior.

## What a deploy gives you

- A Worker in front of `ORIGIN` applying the **real** `wicketgate-core` gate:
  cost-aware admission, the returning-visitor cookie, open paths, and the no-JS
  503 waiting page.
- A **single shared budget** across the whole edge, held in one Durable Object.

## What it is NOT

This is the gate only — not the full Wicketgate reverse proxy. Verified-bot
checks, decoys, the cache, and WAF-style rules live in the native Rust proxy, not
here. See [README.md](./README.md#what-this-adapter-is--and-is-not).

## Operating notes

- **Latency / cost:** every request takes one hop to the Durable Object for its
  decision (Durable Object requests are billed). The `on_finish` report is sent
  after the response via `ctx.wait_until`, so it does not add client latency.
- **Observability:** set `STATS_PATH` (e.g. `/__wicketgate/stats`) to expose a
  JSON snapshot of the gate's counters and learned route costs. Leave it unset to
  keep it closed.
- **Scaling:** one global Durable Object is one global budget — and one
  serialization point. To scale, shard with `GATE_SHARD` per region/colo, trading
  the single global budget for per-shard budgets (see
  [README.md](./README.md#scaling--sharding)).
- **Logs:** `npx wrangler tail` streams the Worker's `console_error!` output,
  including the missing-secret warning and any origin-fetch failures.
