# Deploying wicketgate-web

`wicketgate-web` is a small [axum](https://github.com/tokio-rs/axum) HTTP service that wraps
`wicketgate-audit`. It serves a one-page "paste a URL → read-only security report" UI plus:

| Route           | What it does                                      |
| --------------- | ------------------------------------------------- |
| `GET /`         | The HTML form.                                    |
| `GET /scan?url=`| Runs a scan, returns the report as an HTML page.  |
| `GET /api/scan?url=` | Same scan, returns JSON.                     |
| `GET /healthz`  | Returns `ok` (plain text) — use for health checks.|

It binds `0.0.0.0:8099` by default. Override with the `WICKETGATE_WEB_ADDR` environment
variable (e.g. `WICKETGATE_WEB_ADDR=0.0.0.0:3000`).

---

## 1. Docker

The crate is a **workspace member** — it depends on the other crates in this repo — so the
Docker build context is the **repository root**, and the Dockerfile lives at
`wicketgate-web/Dockerfile`. Build and run from the repo root:

```sh
# from the repository root (the directory with the top-level Cargo.toml)
docker build -f wicketgate-web/Dockerfile -t wicketgate-web .
docker run --rm -p 8099:8099 wicketgate-web
```

Then open <http://localhost:8099>.

The image is multi-stage: it compiles with `rust:1.100-slim-trixie` and ships the single
binary on `gcr.io/distroless/cc-debian13:nonroot` — no shell, no package manager, runs as a
non-root user. To change the listen address at runtime:

```sh
docker run --rm -p 3000:3000 -e WICKETGATE_WEB_ADDR=0.0.0.0:3000 wicketgate-web
```

---

## 2. Fly.io

[Fly.io](https://fly.io) can build straight from the Dockerfile. From the repo root, create a
`fly.toml` (the build context defaults to the directory containing `fly.toml`, so keep it at the
repo root and point it at the Dockerfile):

```toml
# fly.toml — place at the repository root
app = "wicketgate-web"
primary_region = "iad"   # pick a region near you: fly platform regions

[build]
  dockerfile = "wicketgate-web/Dockerfile"

[http_service]
  internal_port = 8099
  force_https = true
  auto_stop_machines = true
  auto_start_machines = true
  min_machines_running = 0

  [[http_service.checks]]
    method = "get"
    path = "/healthz"
    interval = "15s"
    timeout = "2s"

[[vm]]
  size = "shared-cpu-1x"
  memory = "256mb"
```

Then:

```sh
fly launch --no-deploy   # or: fly apps create wicketgate-web
fly deploy
```

Fly injects `PORT` for some stacks, but this service reads `WICKETGATE_WEB_ADDR`, so the
`internal_port = 8099` above matches the image's default and no extra env var is needed. If you
change `internal_port`, also set `WICKETGATE_WEB_ADDR` to match:

```sh
fly secrets set WICKETGATE_WEB_ADDR=0.0.0.0:8080   # if internal_port = 8080
```

---

## 3. Railway / Render (and other Docker-based hosts)

Any platform that builds from a Dockerfile works the same way. Point it at this repository,
set the **Dockerfile path** to `wicketgate-web/Dockerfile` and the **build context / root
directory** to the repository root (not `wicketgate-web/`, because the build needs the sibling
crates). Most of these platforms expect the app to listen on a `PORT` they provide — this
service does not read `PORT`, so either set the platform's internal/exposed port to `8099`, or
set the env var `WICKETGATE_WEB_ADDR=0.0.0.0:<their port>` so the bind address matches what the
platform routes to. Use `GET /healthz` as the health check path.

---

## Operational note — read before exposing this publicly

Be honest about what this service is:

- **It makes outbound requests to whatever URL is submitted.** For each scan it fetches the
  target's home page, a short list of well-known "bait" paths, and up to 20 same-origin
  scripts. The requests are **read-only** (plain `GET`s) and it **never follows links off the
  submitted site**.
- **It stores nothing.** No database, no logs of scanned URLs, no external assets or tracking —
  each request is handled and forgotten.
- **Concurrency is capped at 8** simultaneous scans (extra callers queue rather than pile on),
  and **each scan is bounded by a 20-second timeout.**

⚠️ **A public instance is a scanner anyone can point at any site.** Because it issues outbound
requests on behalf of whoever submits a URL, an open deployment can be used to probe third-party
sites from your server's IP (an SSRF / open-proxy-style abuse vector), and the per-scan fan-out
means abusive traffic can be amplified. If you run it publicly, **put it behind
authentication and/or edge rate-limiting** (a reverse proxy, API gateway, Cloudflare Access, a
WAF rule, etc.), and only scan sites you operate or have permission to test. For anything beyond
a personal, trusted deployment, keep it private.
