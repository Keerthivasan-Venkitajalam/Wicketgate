<div align="center">

# wicketgate (Python)

### Cost-aware rate limiting for Python apps, in a few lines of middleware

A lightweight Python sibling of the [Wicketgate](../../) reverse proxy. When your
app is short of capacity, cheap requests and already-browsing visitors go first
while brand-new strangers get a brief, no-JavaScript wait — no CAPTCHA, no
client-side JS, no account. Ships WSGI **and** ASGI middleware, so Flask/Django
and FastAPI/Starlette apps add the gate in a few lines.

[![license](https://img.shields.io/badge/license-MIT-green?style=for-the-badge)](LICENSE)
[![python](https://img.shields.io/badge/python-3.8%2B-3776AB?style=for-the-badge&logo=python&logoColor=white)](pyproject.toml)
[![deps](https://img.shields.io/badge/runtime_deps-0-blue?style=for-the-badge)](pyproject.toml)

</div>

---

## Honest scope — read this first

**This package is not a binding to the Rust engine.** The full, measured
Wicketgate is the [Rust reverse proxy](../../) in this repository: it sits in
front of your site as a separate process, learns what every route costs from
real response times, verifies published bot address lists and Web Bot Auth
signatures, serves decoys, caches, and more.

`wicketgate` (this Python package) is a **compatible, lighter re-implementation
of the same core idea** for Python apps that cannot put a separate proxy in
front of them. It runs *inside* your process as WSGI/ASGI middleware. It carries
over the parts that make sense in-process:

- a concurrency budget (`capacity`),
- per-route cost learned from measured latency (an EWMA), or your own classifier,
- cheap routes and open paths that always flow,
- a signed, no-JavaScript returning-visitor cookie,
- a `503` + `Retry-After` + self-refreshing waiting page for new strangers under load.

It deliberately does **not** reproduce the proxy's bot-list verification, Web
Bot Auth, decoys, cache, or WAF — use the Rust proxy when you can run one. There
are **no fabricated benchmarks here**: the numbers in the main README are from
the Rust engine's simulations, not from this package. It is a pure-Python,
standard-library-only implementation of the concept.

## Install

```sh
pip install wicketgate
```

> **Not yet published to PyPI.** For now, install from source:
>
> ```sh
> pip install "git+https://github.com/Keerthivasan-Venkitajalam/Wicketgate.git#subdirectory=adapters/python"
> # or, from a local clone:
> pip install ./adapters/python
> ```

Zero runtime dependencies — only the Python standard library (`hmac`,
`hashlib`, `time`, `threading`, `secrets`, `base64`). Python 3.8+.

## Flask (WSGI) in a few lines

```python
import os
from flask import Flask
from wicketgate.wsgi import WicketGateWSGI

app = Flask(__name__)

@app.get("/")
def index():
    return "hello"

# Wrap the WSGI app. Start in the default "observe" mode, then switch to "protect".
app.wsgi_app = WicketGateWSGI(
    app.wsgi_app,
    capacity=8,                        # requests your app handles at once
    mode="protect",                    # start with the default "observe"
    secret=os.environ["WICKET_SECRET"],  # signs the returning-visitor cookie
)
```

Any WSGI app works the same way — Django (`application = WicketGateWSGI(get_wsgi_application(), ...)`),
bottle, Pyramid, or a bare `wsgiref` app.

## FastAPI / Starlette (ASGI) in a few lines

```python
import os
from fastapi import FastAPI
from wicketgate.asgi import WicketGateASGI

app = FastAPI()

@app.get("/")
def index():
    return {"ok": True}

app.add_middleware(
    WicketGateASGI,
    capacity=8,
    mode="protect",
    secret=os.environ["WICKET_SECRET"],
)
```

`add_middleware` passes the options straight through to the gate. You can also
wrap any ASGI app directly: `app = WicketGateASGI(app, capacity=8, ...)`.

### Start in observe mode

Like the proxy, the safe way to adopt it is to watch first. In `observe` mode
(the default) **nothing is ever blocked**; the gate only records what it *would*
have done. Inspect it through `.gate.stats()` on the middleware:

```python
gate = WicketGateWSGI(app.wsgi_app, capacity=8)  # mode defaults to "observe"
app.wsgi_app = gate

# later, e.g. on an admin route:
import json
print(json.dumps(gate.stats(), indent=2))
```

`stats()` returns how many requests were admitted, how many *would* have waited
(`would_gate`), what each route costs, and more. When the numbers look right,
switch to `mode="protect"`.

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
EWMA latency. A route whose average is at or above `expensive_ms` is "expensive";
a route not yet measured is treated as `unknown_cost` (expensive by default —
when nothing is known, protect the server). Supply your own `cost(method, path)`
to skip the measurement entirely.

## Options

Both `WicketGateWSGI(app, **options)` and `WicketGateASGI(app, **options)` take
the same keyword options:

| Option | Default | Meaning |
|---|---|---|
| `capacity` | `8` | Max requests in flight before the gate starts favoring. A good first guess is the number of CPU cores. |
| `mode` | `"observe"` | `"observe"` blocks nothing and only records; `"protect"` enforces the gate. |
| `secret` | *(random, ephemeral)* | Key (`str` or `bytes`) that signs the returning-visitor cookie. Set a stable value in production or cookies reset on restart. |
| `patience_s` | `4` | How long, in **seconds**, a waiting stranger is asked to wait. Drives `Retry-After` and the page's refresh. |
| `cost` | *(measured)* | `(method, path) -> "cheap" \| "expensive"`. Overrides the automatic per-route latency measurement. |
| `expensive_ms` | `150` | Automatic classifier: a measured route at or above this many **ms** is "expensive". |
| `unknown_cost` | `"expensive"` | Cost assumed for a route not yet measured. |
| `ewma_alpha` | `0.3` | Smoothing factor for the per-route latency average, in (0, 1]. |
| `open_paths` | `["/robots.txt", "/.well-known/"]` | Never gated. Strings match exactly, or by prefix if they end in `/`; compiled `re.Pattern` entries are searched against the path. |
| `cookie_ttl_s` | `3600` | How long a returning-visitor cookie stays valid, in seconds. |
| `cookie_secure` | `False` | Add `Secure` to the cookie. Turn on behind HTTPS. |
| `cookie_name` | `"wicket"` | Name of the returning-visitor cookie. |
| `silent` | `False` | Suppress the one-time warning issued when no `secret` is given. |

### `gate.stats()`

```python
{
  "mode": ..., "capacity": ..., "inflight": ...,
  "admitted": ..., "gated": ..., "would_gate": ...,
  "by_reason": {"open": .., "under_budget": .., "cheap": .., "returning": ..},
  "routes": {"GET /user/#/commit/#": {"ewma_ms": .., "samples": .., "cost": ..}},
}
```

`gate.reset()` clears all counters and learned costs (handy in tests).

## The cookie

The `wicket` cookie is `HttpOnly`, `SameSite=Lax`, and holds only a version tag,
the issue time, a random nonce, and an HMAC-SHA256 signature over those —
computed with the standard-library `hmac`/`hashlib`. It carries no personal data.
The signature is checked in constant time (`hmac.compare_digest`); a forged or
altered cookie, or one signed with a different secret, is simply treated as a new
stranger. No cookie is set while the app is under capacity.

## What it does not do

- It does **not** verify published bot address lists or Web Bot Auth signatures,
  serve decoys, cache responses, or run a WAF. That is the [Rust proxy](../../).
- It does **not** stop crawlers from reading your site — it limits how much of
  your app they can use at once.
- It is a single-process limiter: each Python process keeps its own in-flight
  count and learned costs. Behind several workers/processes, run the Rust proxy
  in front instead, or treat this as a per-process backstop.
- It cannot absorb a network-filling denial-of-service flood. Nothing you run on
  your own server can.

## Develop

```sh
cd adapters/python
python -m venv .venv
.venv/Scripts/python -m pip install -e ".[dev]"   # Windows; use .venv/bin on POSIX
.venv/Scripts/python -m pytest -q
```

The tests drive the middleware with in-process request/response doubles so
concurrency is explicit and deterministic — they assert on behavior and counts,
never on wall-clock times (cookie TTL is tested with an injected clock).

## License

MIT — see [LICENSE](LICENSE). Part of the [Wicketgate](../../) project.
