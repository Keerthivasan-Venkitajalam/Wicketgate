# wicketgate-core

The engine inside [Wicketgate](../): it learns what each kind of page costs a site, rations the
site's time in seconds, and keeps the order of the waiting line. The reverse proxy, the
[Cloudflare Worker](../adapters/cloudflare), the [WebAssembly package](../adapters/wasm) and the
[Node package](../adapters/node) all run this crate. The [Python package](../adapters/python) is
written separately and checked against it.

It opens no connection, reads no clock, starts no thread and makes no random number. Time and
randomness are passed in, so the same calls always give the same answers.

| Module | What it does |
|---|---|
| `cost` | Folds addresses into kinds of page and learns what each one costs |
| `gate` | The budget of time, and who may draw on it |
| `line` | At most so many requests at the site at once, and who goes next |
| `pass` | Signed cookies for visitors who waited or were let in |
| `open` | Paths that never wait |
| `page` | The waiting page |
| `engine` | Cost and budget together. The proxy is built on this |
| `door` | All of it, for hosts that do one thing at a time. The adapters are built on this |

`cargo doc -p wicketgate-core --open` has an example. [docs/design.md](../docs/design.md) explains
the rules.

What it does not have is in the proxy: checking bots against published addresses and signatures,
decoys, the cache, the attack patterns and the dashboard.

## Without std

`default-features = false, features = ["libm"]` builds without `std`. It needs `alloc`.

## How it is tested

- **Recordings.** [`vectors/`](vectors) holds decisions of version 0.1.0, from before the engine
  moved here, and of the engine as it is. Rust, WebAssembly and Python have to repeat them to the
  last bit.
- **Promises.** [`tests/promises.rs`](tests/promises.rs) throws random crowds at the engine and
  checks what it promises: it never hands out more time than the budget holds, strangers stay
  within their share, a returning reader is let in through any flood of strangers, whoever waits
  gets in, and equals go in the order they came. The same file pins down two limits of these promises.

```sh
cargo test -p wicketgate-core
PROPTEST_CASES=20000 cargo test --release -p wicketgate-core --test promises
```
