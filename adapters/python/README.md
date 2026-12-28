# wicketgate for Python

Wicketgate inside a Python app, as middleware for WSGI (Flask, Django and others) or ASGI (FastAPI,
Starlette and others). It learns what each kind of page costs, and when the app is short of time it
lets people read on while crawlers wait.

It has the cost model, budget, waiting line, cookies and waiting page of the
[Wicketgate proxy](../../), written again in plain Python and checked against recordings of the
original: over 2,500 decisions have to match to the last bit. If you can put the proxy in front of
your app, do that instead. It also checks bots against published addresses, refuses requests that
look like attacks, sets out decoys, caches and has a dashboard. This package has none of these.

## Install

It is not on PyPI yet. Install it from here:

```sh
pip install "git+https://github.com/Keerthivasan-Venkitajalam/Wicketgate.git#subdirectory=adapters/python"
```

It needs nothing but Python. Written for 3.8 and later; tested with 3.12.

## Use

```python
# Flask
from wicketgate.wsgi import WicketGateWSGI
gate = app.wsgi_app = WicketGateWSGI(app.wsgi_app, capacity=2, secret=os.environ["WICKET_SECRET"])

# Django, in wsgi.py
application = gate = WicketGateWSGI(get_wsgi_application(), capacity=2, secret=...)

# FastAPI, Starlette and any other ASGI app
from wicketgate.asgi import WicketGateASGI
app = gate = WicketGateASGI(app, capacity=2, secret=os.environ["WICKET_SECRET"])
```

It starts by observing: nobody waits, and `gate.stats()` tells how many would have, and which pages
use the most time. When that looks right, pass `mode="protect"`.

## Options

| Option | Default | |
|---|---|---|
| `capacity` | `2` | Requests the app can work on at once. If a page keeps the CPU busy, that is about 1 for each process. If it waits for a database, it is what the database can take |
| `mode` | `"observe"` | `"protect"` makes requests wait |
| `secret` | random | Signs the cookies. Set it, or visitors start again after a restart |
| `target` | `0.7` | Share of the app's time that may be used |
| `strangers` | `0.4` | Most of that time strangers may use together |
| `open` | `()` | More paths that never wait, such as `/health` or `/feeds/**`. `robots.txt`, `/.well-known/` and git never do |
| `trust_proxy` | `False` | Read the visitor's address from `X-Forwarded-For`. Only behind a proxy that sets it |
| `lane` | | A function of the WSGI environ or ASGI scope. Return `"regular"` for people you know, such as signed-in users, or `"collector"` for a crawler you recognise |
| `collectors` | `"limit"` | `"block"` refuses requests in the `collector` lane |
| `collectors_share` | `0.1` | Their share otherwise |

## What visitors see

Nothing, while the app is quiet, and no cookie either. When it is busy, a page may take a moment
longer because it stands in line, and newcomers to dear pages get a page that asks them to wait some
seconds and then continues by itself. It needs no JavaScript. Scripts and other programs get a short
`429`. After that a signed cookie remembers that they have waited.

## Good to know

- **It is measured.** The [benchmarks](../../docs/benchmarks#the-adapters) put both kinds of
  middleware under the same simulated crowds as the proxy.
- **WSGI needs threads to spare.** A request that stands in line keeps its thread. Give the server
  many more threads than `capacity`, or the line fills it up and even light pages have to wait.
- **WSGI does not say when a visitor leaves**, so the app finishes pages nobody will see. In the
  benchmarks it was the only version that fell behind the proxy, in one of two scenarios. ASGI does say
  so, and whoever leaves the line is never handed to the app.
- **One process, one budget.** With several processes, each one counts for itself and only sees its
  own part of the load. Divide `capacity` between them, and give them the same `secret`.
- **It starts from nothing.** Costs are learned again after every restart.
- **Crawlers that say who they are count as strangers**, because their names can be faked and this
  package cannot check them. Use `lane` if you can.

## Develop

```sh
pip install -e . pytest
pytest
```
