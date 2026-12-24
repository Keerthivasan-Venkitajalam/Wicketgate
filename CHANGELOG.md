# Changelog

## 0.1.0 – unreleased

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
