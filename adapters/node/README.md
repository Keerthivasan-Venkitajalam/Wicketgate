<div align="center">

# @wicketgate/node

### Cost-aware rate limiting for Node apps, in one line of middleware

A lightweight JavaScript sibling of the [Wicketgate](../../) reverse proxy. When your app is short of capacity, cheap requests and already-browsing visitors go first while brand-new strangers get a brief, no-JavaScript wait — no CAPTCHA, no client-side JS, no account.

[![npm](https://img.shields.io/badge/npm-%40wicketgate%2Fnode-CB3837?style=for-the-badge&logo=npm&logoColor=white)](https://www.npmjs.com/package/@wicketgate/node)
[![license](https://img.shields.io/badge/license-MIT-green?style=for-the-badge)](LICENSE)
[![TypeScript](https://img.shields.io/badge/TypeScript-strict-3178C6?style=for-the-badge&logo=typescript&logoColor=white)](tsconfig.json)
[![deps](https://img.shields.io/badge/runtime_deps-0-blue?style=for-the-badge)](package.json)

</div>

---

## Honest scope — read this first

**This package is not a binding to the Rust engine.** The full, measured
Wicketgate is the [Rust reverse proxy](../../) in this repository: it sits in
front of your site as a separate process, learns what every route costs from
real response times, verifies published bot address lists and Web Bot Auth
signatures, serves decoys, caches, and more.

`@wicketgate/node` is a **compatible, lighter re-implementation of the same
core idea** for Node apps that cannot put a separate proxy in front of them. It
runs *inside* your process as Express/Connect middleware. It carries over the
parts that make sense in-process:

- a concurrency budget (`capacity`),
- per-route cost learned from measured latency (an EWMA), or your own classifier,
- cheap routes and open paths that always flow,
- a signed, no-JavaScript returning-visitor cookie,
- a `503` + `Retry-After` + self-refreshing waiting page for new strangers under load.

It deliberately does **not** reproduce the proxy's bot-list verification, Web
Bot Auth, decoys, cache, or WAF — use the Rust proxy when you can run one. There
are **no fabricated benchmarks here**: the numbers in the main README are from
the Rust engine's simulations, not from this package.

## Install

```sh
npm install @wicketgate/node
```

Zero runtime dependencies. Ships ESM + TypeScript types. Node 18+.

## Use it in one line

```ts
import express from 'express';
import { wicketgate } from '@wicketgate/node';

const app = express();

app.use(
  wicketgate({
    capacity: 8,                     // requests your app handles at once
    mode: 'protect',                 // start with 'observe' (the default)
    secret: process.env.WICKET_SECRET, // signs the returning-visitor cookie
  }),
);

app.get('/', (_req, res) => res.send('hello'));
app.listen(3000);
```

It also works with bare `node:http` and Connect — the middleware is
`(req, res, next)` and reads/writes only the standard request/response surface.

## Other servers: Fastify, Koa, raw `node:http`

The same gate ships thin adapters for the other common Node servers. Each wraps
the identical core — one concurrency budget, one learned cost table, the same
signed returning-visitor cookie and waiting page — so you pick the import that
matches your server and nothing else changes. These adapters add **no runtime
dependency** on Fastify or Koa; they are duck-typed to just the request/reply
surface they touch, so the package stays zero-dependency.

### Fastify

A plugin that enforces the gate in an `onRequest` hook (before routing):

```ts
import Fastify from 'fastify';
import { fastifyWicketgate } from '@wicketgate/node/fastify';

const app = Fastify();
await app.register(fastifyWicketgate, {
  mode: 'protect',
  capacity: 8,
  secret: process.env.WICKET_SECRET,
});

app.get('/', async () => 'hello');
// app.wicketgate.stats() -> a live snapshot of what the gate has seen
await app.listen({ port: 3000 });
```

### Koa

Middleware you `app.use()` before your routes:

```ts
import Koa from 'koa';
import { koaWicketgate } from '@wicketgate/node/koa';

const app = new Koa();
const gate = koaWicketgate({
  mode: 'protect',
  capacity: 8,
  secret: process.env.WICKET_SECRET,
});
app.use(gate);
// gate.stats() -> a live snapshot of what the gate has seen

app.listen(3000);
```

### Raw `node:http`

`guard(handler, options)` wraps a plain `(req, res)` request listener:

```ts
import { createServer } from 'node:http';
import { guard } from '@wicketgate/node/http';

const app = guard(
  (req, res) => {
    res.setHeader('Content-Type', 'text/plain');
    res.end('hello');
  },
  { mode: 'protect', capacity: 8, secret: process.env.WICKET_SECRET },
);

createServer(app).listen(3000);
// app.stats() -> a live snapshot of what the gate has seen
```

All four entry points — `@wicketgate/node` (Express/Connect), `/fastify`,
`/koa` and `/http` — share one implementation; the options, `stats()` and the
`observe` → `protect` adoption path below are the same for each.

### Start in observe mode

Like the proxy, the safe way to adopt it is to watch first. In `observe` mode
(the default) **nothing is ever blocked**; the gate only records what it *would*
have done:

```ts
const gate = wicketgate({ capacity: 8 }); // mode defaults to 'observe'
app.use(gate);

// later, e.g. on an admin route:
app.get('/_wicket', (_req, res) => res.json(gate.stats()));
```

`gate.stats()` returns how many requests were admitted, how many *would* have
waited (`wouldGate`), what each route costs, and more. When the numbers look
right, switch to `mode: 'protect'`.

## What a waiting stranger sees

When the app is over budget, a brand-new stranger to an expensive route gets an
HTTP `503` with a `Retry-After` header and a small HTML page that continues by
itself — no JavaScript, no puzzle:

```html
<meta http-equiv="refresh" content="4">
<h1>One moment, please</h1>
<p>This site is busy, so visitors are taking turns.
   This page will continue by itself in about 4 seconds…</p>
```

A signed `wicket` cookie is set at the same time, so the visitor's next request
is favored over other newcomers while the load lasts. Already-browsing visitors,
cheap routes, and open paths never see this page.

## How the decision is made

For each request, in `protect` mode:

1. **Open paths** (`robots.txt`, `/.well-known/`, health checks, …) always pass.
2. If fewer than `capacity` requests are **in flight**, everyone passes.
3. Over budget, the gate favors in this order:
   - **cheap** routes keep flowing for everybody,
   - **returning visitors** (a valid signed cookie) are let in,
   - everyone else — brand-new strangers to expensive routes — gets the waiting page.

Cost is learned per *route shape*: `/user/42/commit/9f3c…` and
`/user/99/commit/77ab…` fold to `GET /user/#/commit/#` and share one measured
EWMA latency. A route whose average is at or above `expensiveMs` is "expensive";
a route not yet measured is treated as `unknownCost` (expensive by default —
when nothing is known, protect the server). Supply your own `cost(req)` to skip
the measurement entirely.

## Options

| Option | Default | Meaning |
|---|---|---|
| `capacity` | `8` | Max requests in flight before the gate starts favoring. A good first guess is the number of CPU cores. |
| `mode` | `'observe'` | `'observe'` blocks nothing and only records; `'protect'` enforces the gate. |
| `secret` | *(random, ephemeral)* | Key that signs the returning-visitor cookie. Set a stable value in production or cookies reset on restart. |
| `patienceMs` | `4000` | How long a waiting stranger is asked to wait. Drives `Retry-After` and the page's refresh. |
| `cost` | *(measured)* | `(req) => 'cheap' \| 'expensive'`. Overrides the automatic per-route latency measurement. |
| `expensiveMs` | `150` | Automatic classifier: a measured route at or above this many ms is "expensive". |
| `unknownCost` | `'expensive'` | Cost assumed for a route not yet measured. |
| `ewmaAlpha` | `0.3` | Smoothing factor for the per-route latency average. |
| `openPaths` | `['/robots.txt', '/.well-known/']` | Never gated. Strings match exactly, or by prefix if they end in `/`; `RegExp` entries are tested against the path. |
| `cookieTtlMs` | `3600000` | How long a returning-visitor cookie stays valid. |
| `cookieSecure` | `false` | Add `Secure` to the cookie. Turn on behind HTTPS. |
| `cookieName` | `'wicket'` | Name of the returning-visitor cookie. |
| `silent` | `false` | Suppress the one-time warning printed when no `secret` is given. |

### `gate.stats()`

```ts
{
  mode, capacity, inflight,
  admitted, gated, wouldGate,
  byReason: { open, underBudget, cheap, returning },
  routes: { 'GET /user/#/commit/#': { ewmaMs, samples, cost } },
}
```

`gate.reset()` clears all counters and learned costs (handy in tests).

## The cookie

The `wicket` cookie is `HttpOnly`, `SameSite=Lax`, and holds only a version tag,
the issue time, a random nonce, and an HMAC-SHA256 signature over those —
computed with `node:crypto`. It carries no personal data. The signature is
checked in constant time; a forged or altered cookie, or one signed with a
different secret, is simply treated as a new stranger. No cookie is set while the
app is under capacity.

## What it does not do

- It does **not** verify published bot address lists or Web Bot Auth signatures,
  serve decoys, cache responses, or run a WAF. That is the [Rust proxy](../../).
- It does **not** stop crawlers from reading your site — it limits how much of
  your app they can use at once.
- It is a single-process limiter: each Node process keeps its own in-flight
  count and learned costs. Behind several processes, run the Rust proxy in front
  instead, or treat this as a per-process backstop.
- It cannot absorb a network-filling denial-of-service flood. Nothing you run on
  your own server can.

## Develop

```sh
npm install
npm run build   # tsc -> dist/ (ESM + .d.ts)
npm test        # node:test via tsx, no network
```

The tests drive the middleware with in-process request/response doubles so
concurrency is explicit and deterministic — they assert on behavior and counts,
never on wall-clock times.

## License

MIT — see [LICENSE](LICENSE). Part of the [Wicketgate](../../) project.
