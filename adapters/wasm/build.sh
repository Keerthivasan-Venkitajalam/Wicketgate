#!/usr/bin/env bash
# Compiles the engine and writes three packages: pkg/ (require, for Node), pkg-web/ (import, for
# Deno, Bun and browsers) and pkg-bundler/ (webpack, Vite, Rollup). `build.sh node` writes only
# the first. Needs Rust and wasm-bindgen; wasm-opt makes the result smaller if there is one.
set -euo pipefail
cd "$(dirname "$0")"

want=$(sed -n '/^name = "wasm-bindgen"$/{n;s/version = "\(.*\)"/\1/p;}' Cargo.lock)
bindgen=$(command -v wasm-bindgen || true)
# wasm-pack, if it was ever used here, has left one behind.
for kept in "$HOME"/.cache/.wasm-pack/wasm-bindgen-*/wasm-bindgen "$HOME"/AppData/Local/.wasm-pack/wasm-bindgen-*/wasm-bindgen.exe; do
  if [ -z "$bindgen" ] && [ -x "$kept" ]; then bindgen=$kept; fi
done
if [ -z "$bindgen" ] || [ "$("$bindgen" --version)" != "wasm-bindgen $want" ]; then
  echo "This needs wasm-bindgen $want: cargo install wasm-bindgen-cli --version $want" >&2
  exit 1
fi

rustup target add wasm32-unknown-unknown >/dev/null 2>&1 || true
cargo build --release --locked --target wasm32-unknown-unknown
built=target/wasm32-unknown-unknown/release/wicketgate_wasm.wasm

targets="nodejs:pkg web:pkg-web bundler:pkg-bundler"
if [ "${1:-}" = node ]; then targets="nodejs:pkg"; fi
for t in $targets; do
  out=${t#*:}
  rm -rf "$out"
  "$bindgen" "$built" --target "${t%%:*}" --out-dir "$out"
  if command -v wasm-opt >/dev/null; then
    wasm-opt -Os --enable-bulk-memory --enable-nontrapping-float-to-int "$out/wicketgate_wasm_bg.wasm" -o "$out/wicketgate_wasm_bg.wasm"
  fi
done
# Node would otherwise go by the package.json further up.
echo '{ "type": "commonjs" }' > pkg/package.json
ls -l pkg/*.wasm
