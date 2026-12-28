# Contributing

You need Rust 1.95 or later, plus `git` and `tar` on `PATH` for Courier's tests. Nothing else for the proxy.

The Cargo workspace holds the proxy, `wicketgate-core`, `wicketgate-audit`, `wicketgate-web`, `courier` and `loadtest`. `adapters/`, `site/engine` and `shields/` build on their own; see their READMEs.

```sh
cargo test --workspace                        # a minute or so; one test runs a whole siege, one does a real git push
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
cargo run --release -p wicketgate -- demo     # watch it at http://127.0.0.1:9180
```

If you change how requests are decided, the recordings in `wicketgate-core/vectors` stop matching. [Their README](wicketgate-core/vectors/README.md) says how to record them again, and the Python adapter needs the same change by hand. The adapters have their own tests:

```sh
cd adapters/wasm && bash build.sh node && npm test     # needs wasm-bindgen
cd adapters/node && npm install && npm run build && npm test
cd adapters/python && pip install -e . pytest && pytest
cd adapters/cloudflare && npm install && npm run build && npm test     # needs worker-build
```

Also run the demo with several crowds and put the results in the pull request:

```sh
for i in 1 2 3 4 5; do wicketgate demo --seconds 40 --json --dashboard off --seed $i & done; wait
```

- One topic per pull request, with a test that fails without your change.
- Add a line to `CHANGELOG.md` for anything a user would notice.
- Sign your commits off (`git commit -s`), which certifies the [Developer Certificate of Origin](https://developercertificate.org/).
- Never commit real access logs. They contain people's addresses.

The dashboard is plain HTML, CSS and JavaScript in `dashboard/`, built into the program. It must work without anything from the internet.

Please report security problems [privately](SECURITY.md). This project follows the [Contributor Covenant](CODE_OF_CONDUCT.md).
