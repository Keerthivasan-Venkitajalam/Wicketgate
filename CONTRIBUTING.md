# Contributing

You need Rust 1.95 or later, plus `git` and `tar` on `PATH` for Courier's tests. Nothing else.

This repository is a Cargo workspace: the `wicketgate` gate, the `wicketgate-audit` library, and `courier`. The `shields/` directory is not part of the workspace — each shield builds on its own; see `shields/README.md`.

```sh
cargo test --workspace                        # a minute or so; one test runs a whole siege, one does a real git push
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
cargo run --release -p wicketgate -- demo     # watch it at http://127.0.0.1:9180
```

If you change how requests are decided, run the demo with several crowds and put the results in the pull request:

```sh
for i in 1 2 3 4 5; do wicketgate demo --seconds 40 --json --dashboard off --seed $i & done; wait
```

- One topic per pull request, with a test that fails without your change.
- Add a line to `CHANGELOG.md` for anything a user would notice.
- Sign your commits off (`git commit -s`), which certifies the [Developer Certificate of Origin](https://developercertificate.org/).
- Never commit real access logs. They contain people's addresses.

The dashboard is plain HTML, CSS and JavaScript in `dashboard/`, built into the program. It must work without anything from the internet.

Please report security problems [privately](SECURITY.md). This project follows the [Contributor Covenant](CODE_OF_CONDUCT.md).
