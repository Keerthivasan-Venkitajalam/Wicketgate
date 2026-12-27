# Changelog

## Unreleased

- [A website](https://keerthivasan-venkitajalam.github.io/Wicketgate/) with recordings of the real program, a simulation that runs the gate's own code in the page, and charts drawn from the raw benchmark files
- A [film, a picture and the words that go with them](promo/), with everything needed to make them again
- Sixteen more crowds in the [benchmarks](docs/benchmarks/#sixteen-crowds)
- Corrected: the documentation said `wicketgate-core`, the Cloudflare Worker and the WebAssembly package run the proxy's own engine. They run a smaller gate that counts requests in flight, and the benchmarks were not measured on it

## 0.1.0 – 2026-12-27

First version.

- Reverse proxy that learns what each kind of page costs and gives out the site's time by cost first, trust second
- Observe and protect modes, waiting page without JavaScript, signed passes
- Bots checked by published address lists and Web Bot Auth signatures
- `replay` for nginx, Apache and Caddy logs; `demo` with a simulated siege
- Live dashboard, Prometheus metrics
- Decoys: bait at paths nobody honest asks for, never served until the real site has confirmed it has nothing there; a stolen value is caught wherever it is reused
- `wicketgate audit`: a one-shot scan for real leaks, missing security headers, exposed source maps and secrets shipped to the browser
- A response cache for pages your own site marks `Cache-Control: public`, with stale-while-revalidate
- A short, named-as-incomplete WAF: path traversal, a null byte, a Log4Shell payload (plain and the nested-substitution form), and a handful of SQL injection signatures — decoded up to three times and matched after normalising comments and whitespace, closing the double-encoding and comment-splitting bypasses that are the best-documented ones in practice
- `audit` also checks for GitHub and Slack tokens shipped to the browser
- The cache never answers, or is populated by, a `Range` request, and never caches a response the origin already compressed — both documented CDN correctness pitfalls
- A hidden link on the waiting page, reachable only by something that reads every link on a page without rendering it, leads to a page about `robots.txt` instead of the real site
- The dashboard shows cache hit rate and how much of its budget is used
- The repository is now a Cargo workspace. The audit scan behind `wicketgate audit` is extracted into a reusable `wicketgate-audit` library crate; the audit's bait-path and script checks now run concurrently, so a scan against a cost-aware gate no longer multiplies its per-request delay
- A settings file can now write `dashboard = "off"` to disable the dashboard, matching the `--dashboard off` flag (previously only the flag could; the file form failed to parse)
- [Courier](courier/) joins the workspace: a self-hosted `git push` deploy tool that fronts every app with Wicketgate and audits it with `wicketgate-audit` on each push
- [Shields](shields/): measured reverse-engineering hardening demonstrations for Electron (ASAR), native binaries, Android (DEX) and Flutter (Dart AOT) — each with its own before/after evidence against the real extraction tool
- `audit` now also checks external scripts and styles for Subresource Integrity and mixed content, cookie flags (`Secure`/`HttpOnly`/`SameSite`), server-version disclosure, a Permissions-Policy header, a non-`nosniff` X-Content-Type-Options value, and the strength of a present CSP (`unsafe-inline`/`unsafe-eval`/bare `*`) and HSTS (short `max-age`, missing `includeSubDomains`)
- [`wicketgate-web`](wicketgate-web/): a browser front door for the audit — paste a URL, get the report as a page or as JSON — with a timeout, a concurrency cap, and a [Dockerfile and deploy guide](wicketgate-web/DEPLOY.md)
- [`adapters/node`](adapters/node/) (`@wicketgate/node`): the cost-aware gate as one-line middleware for Express, Fastify, Koa and raw `node:http`, with zero runtime dependencies
- [`adapters/python`](adapters/python/): the same gate as pure-stdlib WSGI (Flask, Django) and ASGI (FastAPI, Starlette) middleware
- Each in-process adapter (Node, Python) is an honest, tested re-implementation of the gate's idea — not a binding to the Rust engine, and without its bot-list checks, decoys, cache or WAF
- [`wicketgate-core`](wicketgate-core/): a smaller gate (requests in flight, per-route cost learning, signed passes, waiting page) as a pure, dependency-light Rust crate (`hmac` + `sha2` only) that compiles to `wasm32-unknown-unknown`. It is not the engine inside the proxy, and the benchmarks were not measured on it
- [`adapters/cloudflare`](adapters/cloudflare/): a gate at the edge — a Rust Cloudflare Worker running `wicketgate-core` with the shared budget in a Durable Object; verified by a `wrangler` dry-run build (deploy needs your own Cloudflare account)
- [`adapters/wasm`](adapters/wasm/) (`@wicketgate/wasm`): `wicketgate-core` compiled to WebAssembly for Node, Deno, Bun and the browser, with a passing Node test suite against the wasm output
- [`loadtest`](loadtest/) runs the release binary under a simulated crawler swarm and measures it from outside; [results](docs/benchmarks/) for five scenarios, three runs each
- `audit` also scans inline `<script>` bodies for secrets
