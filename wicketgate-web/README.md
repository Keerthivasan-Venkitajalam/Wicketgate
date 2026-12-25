<h1 align="center">Wicketgate Web Audit</h1>

<p align="center">Paste a URL, get a read-only security report — in the browser, nothing to install.<br>A thin HTTP front door over <a href="../wicketgate-audit/"><code>wicketgate-audit</code></a>, the same scan behind <code>wicketgate audit</code>.</p>

---

Wicketgate Web is the "paste your URL → security report" page. It runs one read-only pass against a URL you give it and renders the result as a clean, shareable page (and as JSON for scripts). It adds no checks of its own — every finding comes straight from [`wicketgate-audit`](../wicketgate-audit/), the library the Wicketgate CLI and [Courier](../courier/) already use.

It is its own tiny crate (its own Cargo workspace), so you can build and run just this without the rest of the repository.

## Run it

From this directory:

```sh
cargo run
```

It prints the address and listens on `0.0.0.0:8099` by default. Open <http://localhost:8099>, type a URL, and scan. Override the bind address with an environment variable:

```sh
WICKETGATE_WEB_ADDR=127.0.0.1:3000 cargo run
```

## Routes

| Route | What it does |
| --- | --- |
| `GET /` | The page: a heading, a one-line explanation, and a form that submits a URL to `/scan`. |
| `GET /scan?url=<url>` | Runs the audit and renders an HTML report — a pass/fail summary and every category (leaked paths, security headers, cookies, server disclosure, external scripts/styles, source maps, secrets) with a one-line "how to fix" each. A missing or non-`http(s)` URL returns a friendly error page with HTTP 400. |
| `GET /api/scan?url=<url>` | The same scan as `application/json`: the full `Report`, plus top-level `clean` (bool) and `finding_count` (number). A bad URL returns HTTP 400 with a small JSON `{"error": …}`. |
| `GET /healthz` | Returns `200 ok`. |

Example:

```sh
curl 'http://localhost:8099/api/scan?url=https://example.com' | jq '{clean, finding_count}'
```

## What the scan does, honestly

- It is **read-only**. It fetches the home page, a short list of well-known bait paths (like `/.env` or `/.git/config`), and up to 20 same-origin scripts. It never follows links off the site, and it changes nothing.
- It makes **outbound requests to the URL you give it**. Scan a site you operate, or have explicit permission to test — not someone else's.
- It **stores nothing**: no database, no logs of what you scanned, no analytics or external assets. Each report is built on the fly and discarded.
- Every value from the scanned site — and the URL itself — is **HTML-escaped** before it reaches a page.
- Each scan runs under a **20-second timeout**, and no more than **8 scans run at once** (extra callers queue). This caps the load one busy moment can create; it is not a guard against deliberate abuse, so put it behind your own auth or rate limiting before exposing it widely.
- It is a quick safety check, **not** a full penetration test. The secret-detection in particular is a heuristic: it can miss real secrets and flag things that are not. Treat every hit as "worth a look", never as proof.

## Build and test

```sh
cargo fmt
cargo build
cargo test
cargo clippy --all-targets -- -D warnings
```

Because this crate declares an empty `[workspace]` table, those commands affect only `wicketgate-web`.

## License

MIT, see the repository [LICENSE](../LICENSE).
