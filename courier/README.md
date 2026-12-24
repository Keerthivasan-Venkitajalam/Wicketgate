<h1 align="center">Courier</h1>

<p align="center"><code>git push</code> to deploy, self-hosted.<br>Every app it runs is automatically fronted by <a href="https://github.com/Keerthivasan-Venkitajalam/Wicketgate">Wicketgate</a> — no reverse-proxy setup required.</p>

---

Courier is not trying to be Coolify, Dokku or CapRover. It does one thing those don't: every app it deploys gets its own [Wicketgate](https://github.com/Keerthivasan-Venkitajalam/Wicketgate) instance in front of it automatically — a cost-aware gate, decoys, a response cache and a WAF — with nothing for the app owner to configure.

v1 deploys static sites only. See [What's built](#whats-built) below for the honest scope.

Courier lives in the [Wicketgate](https://github.com/Keerthivasan-Venkitajalam/Wicketgate) repository, as one crate in its Cargo workspace — that is how it can call Wicketgate's own audit as a library and run the gate as a child process.

## Try it

```sh
cargo install --git https://github.com/Keerthivasan-Venkitajalam/Wicketgate courier
courier serve
```

Point Courier at a `wicketgate` binary with `--wicketgate <path>` (or have one on `PATH`); the same repository builds both.

In another terminal, create an app:

```sh
$ courier app:create blog --host blog.example
created blog, answering to blog.example

  git remote add courier http://blog:f3n2...@127.0.0.1:7420/blog.git
  git push courier main

once deployed, point your own TLS proxy for blog.example at 127.0.0.1:9100 (Wicketgate, not the app directly).
```

Then, from your site's own repository, run the two printed lines and push:

```sh
cd your-site
git remote add courier http://blog:f3n2...@127.0.0.1:7420/blog.git
git push courier main
```

Courier builds it (v1: lays the files out as-is) and brings up a Wicketgate instance in front of it. Point your own TLS-terminating reverse proxy for `blog.example` at the port Courier printed — Courier itself speaks plain HTTP only; it expects something in front of it to handle TLS, the way it expects `git` and `tar` to already be installed.

## How it fits together

```
the internet → your TLS proxy → Wicketgate (one per app) → Courier's origin listener → public/
                                                                      ↑
                                                              git push → courier serve
```

Every app's Wicketgate forwards the request's own `Host` header to a single shared origin listener Courier runs on `127.0.0.1`, which looks up the right app's files by that header. One shared listener, not one per app — see [`docs/design.md`](docs/design.md) for why that's a reasonable trust boundary on a single-owner box and not a multi-tenant one.

## What's built

- A real bare git repository per app, pushed to over actual smart-HTTP (`git http-backend` as CGI) — tested against the real `git` command line client, not a stand-in
- A random per-app push token (HTTP Basic Auth), hashed at rest, checked in constant time
- Static sites: `git archive | tar` lays the pushed tree out exactly as committed, atomically
- A `Dockerfile` or a bare `package.json` are detected and reported as not-yet-buildable, never silently ignored
- A Wicketgate instance per app, spawned and torn down with the app, resumed automatically if Courier itself restarts
- `courier app:create`, `app:list` and `app:remove` all work against an already-running daemon with no restart needed — including stopping a removed app's Wicketgate
- `git push` shows the deploy result directly, the way a Heroku-style `remote: -----> ...` line does, instead of succeeding silently while the build happens invisibly on the server
- Every deploy is security-audited automatically: Courier runs [`wicketgate-audit`](../wicketgate-audit/) — the same scan behind `wicketgate audit` — against the app's freshly-served files and shows `audit: clean` or a finding count right in your `git push` output. `courier app:audit <name>` re-runs it on demand (`--json` for the full report)

## Not built yet

- Building a `Dockerfile` or a Node/Python buildpack — detected, reported, not actually built
- SSH-based push (only HTTP Basic Auth with a printed token)
- TLS termination (point your own reverse proxy at the port Courier prints)
- Multiple apps behind the *same* public port with different hostnames at the TLS layer (SNI routing) — each app's Wicketgate gets its own port; routing those ports to the right domain is your TLS proxy's job
- A web dashboard of Courier's own (`GET /` and `/api/apps` return plain JSON; each app's own Wicketgate dashboard is disabled in v1's generated config)

## What Courier is not trying to be

A full self-hosted PaaS replacement for Coolify, Dokku, CapRover, or a managed platform like Vercel or Render. Those already do multi-language builds, databases, rollbacks, and far more. Courier's reason to exist is the Wicketgate-by-default part; if you need the rest, those projects are more mature at it.

## License

MIT, see [LICENSE](LICENSE).
