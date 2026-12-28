#!/usr/bin/env bash
# Records siege-0.1.0.jsonl and costs-0.1.0.jsonl with the engine of version 0.1.0, taken from
# git. Two things in it are changed first:
#
#  - the clock and the random numbers are the ones `record.rs` sets;
#  - pages are kept in order of name instead of in a hash map. The order of a hash map is
#    different in every run, and 0.1.0 let it settle ties, so it did not always agree with
#    itself. `AS_IT_WAS=1 record.sh` leaves this out, writes nothing, and counts how often.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(git -C "$here" rev-parse --show-toplevel)"
old="${1:-$(mktemp -d)}"
git -C "$repo" archive 2e782b3 | tar x -C "$old" --exclude=promo --exclude=site --exclude=docs
cp "$here/record.rs" "$old/src/record.rs"
sed -i 's/^mod replay;/#[cfg(test)]\nmod record;\nmod replay;/' "$old/src/main.rs"
sed -i -e 's/self\.started\.elapsed()\.as_secs_f64()/crate::record::NOW.get()/' \
  -e 's/SystemTime::now()\.duration_since(UNIX_EPOCH)\.map_or(0, |d| d\.as_secs())/crate::record::UNIX.get()/' \
  -e 's/^    getrandom::fill(&mut b)\.expect.*/    b = crate::record::ID.get().to_le_bytes();/' "$old/src/engine.rs"
if [ -z "${AS_IT_WAS:-}" ]; then
  sed -i 's/HashMap/BTreeMap/g' "$old/src/cost.rs"
  export RECORD_TO="$(cd "$here/.." && (pwd -W 2>/dev/null || pwd))"
fi
CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$repo/target}" \
  cargo test --manifest-path "$old/Cargo.toml" -p wicketgate --bin wicketgate -- --exact record::record --nocapture
