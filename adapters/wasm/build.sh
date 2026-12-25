#!/usr/bin/env bash
#
# Build the Wicketgate WASM engine for every JavaScript runtime.
#
# Prerequisites (one time):
#   rustup target add wasm32-unknown-unknown
#   cargo install wasm-pack            # or grab a prebuilt binary from
#                                      # https://github.com/rustwasm/wasm-pack/releases
#
# wasm-pack compiles this crate to wasm32, runs wasm-bindgen, and emits a ready-
# to-publish package (JS glue + .d.ts + .wasm + package.json) into an out dir.
set -euo pipefail
cd "$(dirname "$0")"

# The build gate that needs nothing but the Rust toolchain + wasm target.
# (wasm-pack does this too, but this line is what CI can always run.)
cargo build --target wasm32-unknown-unknown --release

# Node (CommonJS, require()). This is what `npm test` loads.
wasm-pack build --target nodejs --out-dir pkg

# Deno / Bun / browser (ESM, `import ... from "./pkg-web/wicketgate_wasm.js"`).
wasm-pack build --target web --out-dir pkg-web

# Bundlers (webpack / Vite / Rollup) that understand WASM imports.
wasm-pack build --target bundler --out-dir pkg-bundler

echo
echo "Built: pkg/ (nodejs), pkg-web/ (web/Deno/Bun), pkg-bundler/ (bundlers)."
