#!/usr/bin/env bash
# Puts the website together in site/dist: the pages, the gate's own code as WebAssembly, and
# the raw benchmark files the charts are drawn from. Needs Rust with the wasm32 target.
set -euo pipefail
cd "$(dirname "$0")"
rustup target add wasm32-unknown-unknown >/dev/null 2>&1 || true
(cd engine && cargo build --release --locked --target wasm32-unknown-unknown)
rm -rf dist
cp -r public dist
cp engine/target/wasm32-unknown-unknown/release/wicketgate_site_engine.wasm dist/engine.wasm
cp ../promo/linkedin/wicketgate.mp4 dist/media/film.mp4
cp ../promo/linkedin/wicketgate.vtt dist/media/film.vtt
mkdir dist/data
cp ../docs/benchmarks/*.json dist/data/
touch dist/.nojekyll
du -sh dist
