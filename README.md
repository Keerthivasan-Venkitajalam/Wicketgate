<div align="center">

# Wicketgate

### Keeps a small site usable while crawlers hammer it

One Rust program that learns what each page costs your server and makes the expensive ones take turns — so people keep browsing while crawlers get the time that is left over. No CAPTCHA, no JavaScript, no account, no cloud.

[![version](https://img.shields.io/badge/version-0.1.0-blue?style=for-the-badge)](CHANGELOG.md)
[![license](https://img.shields.io/badge/license-MIT-green?style=for-the-badge)](LICENSE)
[![Rust](https://img.shields.io/badge/Rust-1.95%2B-CE422B?style=for-the-badge&logo=rust&logoColor=white)](https://www.rust-lang.org/)
[![Docker](https://img.shields.io/badge/Docker-distroless-2496ED?style=for-the-badge&logo=docker&logoColor=white)](Dockerfile)
[![CI](https://img.shields.io/github/actions/workflow/status/Keerthivasan-Venkitajalam/Wicketgate/ci.yml?branch=main&style=for-the-badge&label=CI)](https://github.com/Keerthivasan-Venkitajalam/Wicketgate/actions/workflows/ci.yml)
[![Ask DeepWiki](https://img.shields.io/badge/Ask-DeepWiki-1F6FEB?style=for-the-badge&logo=data:image/svg%2bxml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCIgZmlsbD0id2hpdGUiPjxwYXRoIGQ9Ik00IDRoMTF2MmgtMTF6TTQgOWgxNnYyaC0xNnpNNCAxNGgxNnYyaC0xNnpNNCAxOWgxMXYyaC0xMXoiLz48L3N2Zz4=&logoColor=white)](https://deepwiki.com/Keerthivasan-Venkitajalam/Wicketgate)

**[Website and live demo](https://keerthivasan-venkitajalam.github.io/Wicketgate/)** • [Try it](#try-it-in-a-minute) • [What's inside](#whats-in-this-repository) • [How it works](#how-it-works) • [Decoys](#decoys) • [Audit](#audit) • [Roadmap](#roadmap)

</div>

---

Wicketgate is a reverse proxy that **learns what each kind of page costs** your server. When the server runs short of time, the expensive pages take turns: visitors who are already browsing go first, strangers wait a few seconds on a plain HTML page, and cheap pages keep flowing for everybody.

It does not try to guess who is human.

<p align="center">
  <a href="https://keerthivasan-venkitajalam.github.io/Wicketgate/#film"><img src="promo/linkedin/preview.gif" alt="Watch the film. A line of paper queue tickets: one blue one for a person, and white ones for crawlers. A gate opens, pages become stacks of paper by what they cost, and the blue tickets go in first." width="400"></a><br>
  <sub><a href="https://keerthivasan-venkitajalam.github.io/Wicketgate/#film">Watch the film</a>, one minute, with sound.</sub>
</p>

<img src="site/public/media/race.gif" alt="Two browser windows side by side, clicking through the same site under the same crawlers. In 36 seconds one person reads 3 pages without Wicketgate, the other reads 18 with it." width="820">

<sub>The same 36 seconds, recorded from the real program in front of a simulated site and shown three times as fast.</sub>

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/dashboard-dark.png">
  <img src="docs/dashboard-light.png" alt="Wicketgate's dashboard: returning visitors pass through the gate while crawler requests wait outside" width="820">
</picture>

<sub>The dashboard: what each page costs, who is waiting, and why each request was let in or not. Returning visitors pass through while crawler requests take turns outside.</sub>

## What's in this repository

The gate is the centre of it, and most of this README is about the gate. Around it, this repository is a small self-hosted security platform — one Cargo workspace, plus a set of standalone demonstrations — where each piece feeds the next:

- **`wicketgate`** — the gate itself, the reverse proxy described below: cost-aware rate limiting, decoys, a response cache, a short-list WAF, and `wicketgate audit`.
- **[`wicketgate-audit`](wicketgate-audit/)** — the one-shot security scan behind `wicketgate audit` (leaked bait paths, missing security headers, exposed source maps, secrets shipped to the browser), pulled out as a library so other tools can run the exact same check rather than shell out to the CLI.
- **[`wicketgate-core`](wicketgate-core/)** — a smaller, simpler gate as a pure Rust crate that compiles to WebAssembly, for places the proxy can't run. It counts requests in flight, while the proxy budgets seconds of server time, and the [benchmarks](docs/benchmarks/) were not measured on it.
- **[`courier`](courier/)** — `git push` to deploy, self-hosted. Every app it deploys is automatically fronted by its own Wicketgate instance, and audited with `wicketgate-audit` the moment it goes live — the result shows up in your `git push` output.
- **[`wicketgate-web`](wicketgate-web/)** — a browser front door for the audit: a small HTTP service where anyone pastes a URL and gets the security report back as a page, plus a JSON API. The read-only scan, usable without installing anything; ships a [Dockerfile and deploy guide](wicketgate-web/DEPLOY.md).
- **[`adapters/`](adapters/)** — the gate carried beyond the Rust proxy. In-process middleware: [`@wicketgate/node`](adapters/node/) (Express, Fastify, Koa, raw `http`) and a pure-stdlib [Python package](adapters/python/) (WSGI for Flask/Django, ASGI for FastAPI/Starlette) — honest reimplementations of the idea in those languages. And two that run `wicketgate-core`: a [Cloudflare Worker](adapters/cloudflare/) that fronts your origin **at the edge**, keeping the shared budget in a Durable Object, and [`@wicketgate/wasm`](adapters/wasm/), `wicketgate-core` compiled to WebAssembly for Node, Deno, Bun and the browser. None of the four has been load-tested the way the proxy has.
- **[`shields`](shields/)** — format-specific hardening for code that ships to someone else's machine, where a reverse proxy can't reach: an Electron app, a native binary, an Android build, a Flutter build. Each is a measured demonstration with its own before/after evidence, not a feature of the gate.

Everything a user runs in anger — the gate, the audit, the deploy tool, the web audit — is real and tested. The Node and Python adapters are honest reimplementations of the gate's idea; the Cloudflare Worker and the WASM package run `wicketgate-core`, the smaller gate, and not the engine inside the proxy. The shields are honest demonstrations: casual-grade, measured against the real extraction tools, and clear about [the one ceiling they all share](shields/README.md#the-one-ceiling-all-four-share).

## Try it in a minute

```sh
cargo install --git https://github.com/Keerthivasan-Venkitajalam/Wicketgate
wicketgate demo
```

Or take a ready-made program for Linux, Windows or a Mac with Apple silicon from the [releases page](https://github.com/Keerthivasan-Venkitajalam/Wicketgate/releases), or the container image `ghcr.io/keerthivasan-venkitajalam/wicketgate:0.1.0`.

The demo runs on your computer only: a site that can work on two pages at once, a crawler that uses a new address for every request, and eight simulated people. Watch it at <http://127.0.0.1:9180>.

| [Sixteen different crowds](docs/benchmarks/#sixteen-crowds), 40 seconds each | Without | With |
|---|---:|---:|
| A typical page takes | 9.9–10.0 s | under 0.5 s in 13 of 16, up to 2.5 s in the others |
| One page in twenty is slower than | 10.0–10.3 s | 4.4–8.3 s |
| Pages eight people could open | 23–24 | 59–100 |
| Pages preceded by the waiting page | 0 % | 17–58 % |
| Crawler requests that got a page | 7–11 % | 16–21 % |
| How busy the site is | 99–100 % | 75–80 % |

This is a simulation, not a measurement of a real site. The first seconds are the worst, because nothing is known about the pages yet: in a 25-second run a typical page took 1.2 s. Crawlers get *more* pages too, because the server stops wasting time on pages nobody waits for any more.

## Under siege

[`loadtest`](loadtest/) runs the release binary in front of a simulated site and sends it simulated people and a crawler swarm over real TCP, with a new address on every crawler request.

![Median page time without the gate and with it, in three scenarios](docs/benchmarks/siege.svg)

With about six times more crawler work than the site can do, a typical page went from **11.1 s to 0.4 s** and people opened three times as many. At about forty times, they gave up on **63 %** of pages without the gate and **14 %** with it. The slowest pages barely improve: one in twenty still takes 10 to 12 seconds. After requests from 139,000 different addresses, the gate used 19 MB of memory.

These are the middle results of three runs on one laptop, except memory, which ran once. Everything is in **[docs/benchmarks](docs/benchmarks/)**.

## See what it would do to your traffic

Nothing to install in front of your site. Give it an access log:

```sh
wicketgate replay /var/log/nginx/access.log --capacity 4
```

It reads nginx, Apache and Caddy logs and reports which pages cost the most, how much work would have been saved, and how many browser-like visitors would have waited. Logs with request times (`$request_time`, `%D`, Caddy's `duration`) give a real answer; without them every page is assumed to cost the same, so only the counts mean something.

## Put it in front of a site

```sh
wicketgate run --to http://127.0.0.1:3000 --listen 127.0.0.1:8080
```

<img src="docs/waiting.png" alt="The waiting page: One moment, please. This site is busy, so visitors are taking turns. The page opens by itself in about 4 seconds." width="560">

*What a stranger sees while the site is busy. It continues by itself, without JavaScript.*

Point nginx or Caddy at port 8080 instead of 3000. Wicketgate starts in **observe** mode: everything passes, and the dashboard shows who *would* have waited. When you like what you see:

```sh
wicketgate run --to http://127.0.0.1:3000 --mode protect
```

`wicketgate init` writes a [commented settings file](wicketgate.example.toml). The [whole dashboard](docs/dashboard-full.png) shows what your pages cost, which bots are who they say they are, and why each request was let in or not. There is a [systemd unit](contrib/wicketgate.service), a [Compose file for Forgejo](contrib/compose.yml) and [notes for nginx and Caddy](docs/deploy.md).

The one setting worth thinking about is `capacity`: how many requests your site can work on at the same time. The number of CPU cores it may use is a good first guess.

## Why another one

Site owners describe the same thing again and again: the crawlers that hurt come from home connections, with a different address and a believable browser name each time.

- One small Forgejo mirror got [745,104 requests and 175 GB of traffic in 24 hours](https://blog.philipp.info/2026/08/residential-proxy-crawlers-on-a-public-forgejo-mirror/). Each address appeared once or twice, so a limit per address never triggered.
- git.kernel.org gets [about 6 million requests a day for random commits](https://people.kernel.org/monsieuricon/creepy-crawlies). Anubis, a proof-of-work check, stops 66 % of them; 33 % solve it and get through. Its administrator estimates that 2 % of all traffic is legitimate. Around 14 CPU cores do nothing but render commits.
- Another Forgejo owner found that crawlers now run real browsers, [keep the cookie and follow the refresh](https://arthurbrugiere.fr/blog/2026/11/forgejo-against-ai-crawlers-with-caddy/).
- [39 of 43 libraries, archives and museums](https://www.glamelab.org/products/are-ai-bots-knocking-cultural-heritage-offline/) in a survey saw traffic rise, and 27 of them blamed AI training bots.

- At Wikimedia, bots make about 35 % of page views and [at least 65 % of the most expensive traffic](https://diff.wikimedia.org/2025/04/01/how-crawlers-impact-the-operations-of-the-wikimedia-projects/).

So Wicketgate goes by cost. It finds the expensive pages by measuring them.

### Try something simpler first

Two of the owners above fixed it without anything like Wicketgate:

- The Forgejo mirror [put Anubis in front](https://blog.philipp.info/2026/08/residential-proxy-crawlers-on-a-public-forgejo-mirror/). Forgejo's CPU use fell by about 99 %.
- The other owner [asks for a login on the expensive pages](https://arthurbrugiere.fr/blog/2026/11/forgejo-against-ai-crawlers-with-caddy/), with a few lines of Caddy. CPU use went from 118 % to 0.3 %. Gitea has this built in as `REQUIRE_SIGNIN_VIEW = expensive`, which it still calls experimental.

If one of these fits your site, start there. Wicketgate is for sites where those pages have to stay open to people without an account or a puzzle, or where the crawlers solve the puzzle.

The second owner also considered a queue and decided against it, because people would end up behind hundreds of bots. Wicketgate lets returning visitors go first to avoid that. When *every* simulated crawler waited like a browser, people still opened 51 pages instead of 16. At the heaviest load it was 42 instead of none, and they gave up on 36 %.

| | Decides by | Visitors need | Crawler with a real browser |
|---|---|---|---|
| Limit per address | Requests per address | – | Passes: one request per address |
| Proof of work ([Anubis](https://github.com/TecharoHQ/anubis)) | Solving a puzzle | JavaScript, by default | Passes, at some cost in CPU time |
| Tar pit ([iocaine](https://iocaine.madhouse-project.org/)) | Rules you write | – | Depends on your rules |
| Login for expensive pages | Whether you have an account | An account | Stopped, unless it has one |
| **Wicketgate** | What the page costs, and whether there is time | Cookies, only while busy | Gets the time that is left over |

These combine well. A proof of work in front of Wicketgate lowers the number of requests; Wicketgate makes sure that those that pass cannot take the site down.

## How it works

1. **Learning cost.** `/ada/kernel/commit/9f3c…` and `/bob/notes/commit/77ab…` are the same kind of page. Wicketgate folds addresses into shapes such as `/*/*/commit/#` and measures how long each takes *when the site is not crowded*.
2. **A budget of time.** Two workers at 70 % give 1.4 seconds of work per second. Each request is charged what its shape costs. The dearer the page, the fuller the budget has to be, so heavy pages stop first.
3. **A short line.** Only `capacity` requests reach the site at once. Light pages and returning visitors go to the front. When a visitor leaves, their request is cancelled.
4. **Waiting instead of testing.** A stranger who has to wait gets a small HTML page that continues by itself. A signed cookie remembers how long they have waited, and the longer they wait the easier they get in, so nobody is overtaken forever.
5. **Bots that say who they are** are checked against the address lists that Google, Microsoft, Apple, OpenAI, Anthropic, Perplexity, DuckDuckGo, Mistral and Common Crawl publish, and by [Web Bot Auth](https://datatracker.ietf.org/wg/webbotauth/about/) signatures. A false Googlebot is refused. Search engines and assistants go before strangers; crawlers that collect training data share a small part of the budget, or none (`collectors = "block"`).

`robots.txt`, `/.well-known/`, git clone, fetch and push, and Git LFS never wait. More in [docs/design.md](docs/design.md).

## Decoys

Off by default (`decoys = true` turns it on). Once on, Wicketgate checks a short list of paths attackers actually probe for — `/.env`, `/.git/config`, `/wp-login.php`, `/.aws/credentials` and others — against your real site in the background. **Nothing is ever faked until the real site itself has answered 404 there.** A path your site answers for real is left alone and reported as a leak instead.

Once a path is confirmed safe, Wicketgate serves a small, freshly generated fake secret there instead of a plain 404. The value is different every time, so it can never end up on a blocklist as a fixed fingerprint, and the server never writes down which one it handed out. If that exact value is ever presented back — in an `Authorization` header, a cookie, anywhere, on any path, not only the decoy — whoever sent it is refused from then on. Nothing typed into a decoy login form is kept; only whether it matches bait we handed out.

This only holds when the gate is actually enforcing (`mode = "protect"`): while observing, decoys still serve (there is no risk in that) but a caught attacker is only logged, the same way the rest of Wicketgate never blocks before you ask it to.

**What the evidence says**, and what it does not: planted decoys measurably cut real break-ins in one study ([26 of 40 down to 5 of 40, and 20 of 40 to zero for a second attacker](https://arxiv.org/html/2611.07611)), while a harder one found static decoys alone still let [18 of 45 attacks through](https://arxiv.org/html/2607.26998v1). Anthropic found planted fake credentials would have stopped [93% of recorded AI agent sandbox escapes](https://www.anthropic.com/research/honeytokens) in a replay. None of this has been measured against ordinary scrapers, and decoys do nothing against a denial-of-service flood — that is what the rest of Wicketgate is for. More in [docs/decoys-plan.md](docs/decoys-plan.md).

## Audit

```sh
wicketgate audit --to https://your-site.example
```

A one-shot, read-only report: real leaks (the bait paths above, checked once, by hand, against a site you already run), missing security headers, source maps that hand back your original source, and secret-shaped strings — AWS keys, Google API keys, Stripe live keys, GitHub tokens, Slack tokens, private key blocks, and a generic "secret-ish name holding a token-shaped value" heuristic — sitting in the JavaScript you ship to every visitor's browser. Every finding is redacted to a `first4…last4` preview before it is ever printed. `--json` for a machine-readable report. It is a heuristic scan, not a real HTML or JavaScript parser, and says so where it matters: it can miss a secret built at runtime or a `<script>` tag inserted by other JavaScript, and it can flag a long random-looking test fixture that was never a secret at all.

## Cache

Off by nothing in particular — it only ever does something when your own site's responses already say `Cache-Control: public, max-age=N` (`cache_mb = 0` turns it off regardless). A request carrying `Authorization` or a cookie never reads from, or writes to, the cache, so one visitor's answer can never reach another by mistake. A fresh hit costs the origin nothing at all; a stale one is still answered at once while a direct fetch refreshes it in the background, the same pattern the decoy patrol already uses to check a bait path. More in [docs/design.md](docs/design.md#cache-cachers).

## WAF

A short, named-as-incomplete list of structural attack patterns — path traversal, a null byte, an unobfuscated Log4Shell payload, a handful of SQL injection tautologies and timing probes — refused before anything else even looks at the request, decoys included. `waf = false` turns it off. This is not OWASP CRS and does not try to be: a handful of patterns that are each almost certainly right, rather than hundreds that need their own tuning pass. More in [docs/design.md](docs/design.md#waf-wafrs).

## What it does not do

- **It does not stop crawlers from reading your site.** It limits how much of your server they can use. If you want them gone, use a login.
- **It does not save bandwidth by itself.** Large files that are cheap to produce pass.
- **A crawler that waits like a person is served like one,** within the time that is left.
- **Someone new can wait while the site is under load,** usually about four seconds and sometimes longer. Visitors without cookies wait more often.
- **Command-line tools that are not git** get `429` with `Retry-After` when there is no time. Add their paths to `open`.
- It is not protection against denial-of-service attacks that fill your network.
- It is new. I have tested the release binary with simulated crowds ([benchmarks](docs/benchmarks/)) and generated logs, not yet on a busy public site. Start in observe mode.

## Speed and size

On a Windows laptop, with an 8 KB page and 64 connections, it passes about 26,000 requests per second and adds about 1.7 ms to a typical one. With a single connection the added time is a fraction of a millisecond. It used 14 MB of memory in that test. The program is one file of about 8 MB with the dashboard inside.

## Privacy

Addresses are kept in memory only, shortened before they are shown, and never written to disk. While the site is quiet no cookie is set. The cookie holds a random number, a time and a signature. Nothing is sent anywhere: the only outgoing requests, apart from those to your site, fetch the public bot lists and signing keys once a day (`fetch_lists = false` turns off the lists, an empty `signed_agents` the keys). With `decoys = true`, Wicketgate also asks your own site directly, every so often, whether a handful of bait paths are still safe to fake — never a third party.

## Roadmap

What exists today: the gate, decoys, a cache, a short-list WAF, and `wicketgate audit`, a one-shot scan for real leaks, missing security headers, exposed source maps and secrets shipped in your own JavaScript. All of it runs as one program, with one dashboard.

Since then, two of the items that used to sit here as "later" have been built, and both followed the same rule this project holds itself to — nothing claimed without measured evidence:

- **[Courier](courier/)**, a self-hosted `git push` deploy tool, now lives in this workspace. It does not try to out-build [Coolify](https://coolify.io/), [Dokku](https://dokku.com/) or [CapRover](https://caprover.com/) at deploy mechanics; its one real differentiator is the thing those don't do — it fronts every app it deploys with Wicketgate automatically and runs `wicketgate-audit` against it on every push, with no reverse-proxy setup by the app owner. It is tested end to end against a real `git` client and a real Wicketgate process.
- **[Shields](shields/)** now exist for the four reverse-engineering targets that used to be listed here as deliberately unbuilt: a shipped Electron app ([ASAR](shields/electron-asar/)), a [native binary](shields/native/), an [Android build](shields/android/) (DEX bytecode) and a [Flutter build](shields/flutter/) (Dart AOT). Each is built for real and measured against the real extraction tool for its format — `asar extract`, a strings/disassembly scan, `baksmali`, a snapshot scan — with the before/after output in its own README, in the spirit of [`bla`](https://github.com/qybaihe/bla), which built and measured format-specific shields one at a time. They are honest about scope: each is a casual-grade demonstration, not a production feature of the gate, and all four share one ceiling — [you can decrypt anything you can run](shields/README.md#the-one-ceiling-all-four-share). That caveat is stated as plainly in each shield's README as the measured wins are.

- **The audit grew into a service, and the gate into something you can embed.** `wicketgate-audit` now also checks Subresource Integrity, mixed content, cookie flags, server-version disclosure, and CSP/HSTS strength; [`wicketgate-web`](wicketgate-web/) puts it behind a browser form and a JSON API, deployable from a [Dockerfile](wicketgate-web/DEPLOY.md); and the [`adapters/`](adapters/) carry the cost-aware gate into Node (Express, Fastify, Koa, raw `http`) and Python (WSGI and ASGI) as in-process middleware. Each adapter's README says plainly that it is an honest, tested re-implementation of the idea — not the measured Rust proxy, and without the bot-list checks, decoys, cache or WAF.
- **A smaller gate runs beyond the Rust proxy.** The edge adapter that used to sit in this list as unbuilt now exists: [`wicketgate-core`](wicketgate-core/) is a simpler version of the decision logic as a pure crate that compiles to WebAssembly, and on top of it a [Cloudflare Worker](adapters/cloudflare/) runs it **at the edge** (shared budget in a Durable Object) while [`@wicketgate/wasm`](adapters/wasm/) ships the same core to Node, Deno, Bun and the browser. Both are checked by compiling to `wasm32`, a passing `wrangler` dry-run build, and a Node test suite against the wasm. An earlier version of this page said they run the proxy's own engine. They don't: the proxy budgets seconds of server time, and `wicketgate-core` counts requests in flight.

Still genuinely not attempted: a WASM *hardening* shield (for shipped WebAssembly binaries — distinct from the core's own WASM build above), and wiring the shields into a single packaging command rather than four separate demonstrations. Those would each need their own measured evidence before this README says they work — the same bar the pieces above had to clear.

**What Wicketgate is not trying to be**: a free replacement for Cloudflare or Vercel in full. Their core value — a global network of data centers with anycast routing, which is how a terabit DDoS attack gets absorbed before it reaches you — is physical infrastructure, not software, and no amount of code run on your own server reproduces it. The pieces above are the self-hosted, single-server subset of that value that software actually can provide.

## Contributing

[CONTRIBUTING.md](CONTRIBUTING.md) explains how to build and test. Logs from real sites under load are the most useful thing you can bring: the output of `wicketgate replay` is enough and contains no addresses. Report security problems [privately](SECURITY.md).

MIT licence. [Third-party notices](THIRD_PARTY_NOTICES.md).
