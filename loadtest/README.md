# loadtest

Runs the release binary under load and measures it from the outside. It starts `wicketgate` as its own
process in front of a simulated site, sends it crawlers and people over real TCP, reads the gate's
`/metrics`, and samples its memory. It does not link the engine.

- **The site** is shaped like a git forge. Assets are free, and commits (350 ms), blame (500 ms) and
  archives (1.5 s) are dear. It works on `--workers` requests at once and the rest queue. A page's cost
  is a timed wait, not real computation, so compare the two halves of a run, not the milliseconds.
- **The crawlers** send `--swarm` dear requests a second, each from a new address with an ordinary
  browser's name. One in `--patient-one-in` keeps cookies and waits its turn.
- **The people** (`--people`) read a few pages with pauses in between, load a stylesheet and a logo,
  follow the waiting page, and give up after `--patience-s`.

Addresses are sent in `X-Forwarded-For`, which the gate reads because it trusts loopback by default.

Each run has two halves with the same load: the gate observing, then protecting. A last part sends as
many requests as it can from new addresses and watches the gate's memory. `--no-memory` skips it.

```sh
cargo build --release
cargo run -p loadtest -- --help
cargo run -p loadtest
```

## Other versions of the gate

`--gate` starts another program instead of the release binary. [`gates/`](gates) has a small app for each
[adapter](../adapters). Build the adapter first. The Python ones need `uvicorn` or `waitress`.

```sh
cargo run -p loadtest -- --no-memory --gate "node loadtest/gates/node.mjs"
cargo run -p loadtest -- --no-memory --gate "node loadtest/gates/cloudflare.mjs"
cargo run -p loadtest -- --no-memory --gate "python loadtest/gates/asgi.py"
cargo run -p loadtest -- --no-memory --gate "python loadtest/gates/wsgi.py"
```

The program is told `ORIGIN`, `PORT`, `MODE` and `CAPACITY` in its environment, should answer
`/wicketgate-stats` with JSON, and stops when its input ends.

Results are in [`docs/benchmarks`](../docs/benchmarks/).
