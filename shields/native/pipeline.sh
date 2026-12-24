#!/usr/bin/env bash
# Reproducible build + measure pipeline for the native-binary shield.
#
#   bash pipeline.sh
#
# Builds the baseline and the hardened binary, then re-runs the exact plaintext
# scan and the disassembly tells that back every claim in README.md. No network,
# no external `strings` binary: scan.py is the measuring tool and lives here.
#
# Needs: cargo + rustc (any 1.80+), python3, and objdump (for the disasm step;
# if objdump is missing the string-scan evidence still prints and the disasm
# step is skipped with a note).
set -euo pipefail
cd "$(dirname "$0")"

# Rust on PATH when invoked from a bare shell.
export PATH="$HOME/.cargo/bin:$PATH"

BASE=target/release/demo.exe
HARD=target-hardened/release/demo.exe
# On non-Windows the binary has no .exe suffix:
[ -f "$BASE" ] || BASE=target/release/demo
[ -f "$HARD" ] || HARD=target-hardened/release/demo

API="sk_live_wgate_7h3R34lK3yN3v3rSh1pTh1s_4b9c2d"
LIC="WKGT-2026-PRO-9F3C-ADA7"
VMSG="License valid - unlocking pro features."
IMSG="License INVALID - access denied."

echo "############################################################"
echo "# 1. BUILD"
echo "############################################################"
echo "## baseline (secrets in plain text, symbols kept)"
cargo build --release
echo "## hardened (string encryption + split compare, stripped)"
RUSTFLAGS="-C strip=symbols" cargo build --release --features harden --target-dir target-hardened
# refresh paths in case suffix differs
[ -f target/release/demo.exe ] && BASE=target/release/demo.exe || BASE=target/release/demo
[ -f target-hardened/release/demo.exe ] && HARD=target-hardened/release/demo.exe || HARD=target-hardened/release/demo

echo
echo "############################################################"
echo "# 2. BEHAVIOUR IS IDENTICAL (hardening changed no output)"
echo "############################################################"
for b in "$BASE" "$HARD"; do
  echo "-- $b wrong key --";   "$b" WRONG || true
  echo "-- $b correct key --"; "$b" "$LIC" || true
done

echo
echo "############################################################"
echo "# 3. PLAINTEXT SCAN  (scan.py == our strings substitute)"
echo "############################################################"
printf '%-14s | %8s | %8s\n' "secret" "baseline" "hardened"
printf '%-14s-+-%8s-+-%8s\n' "--------------" "--------" "--------"
python3 - "$BASE" "$HARD" "$API" "$LIC" "$VMSG" "$IMSG" <<'PY'
import sys
base, hard = open(sys.argv[1],"rb").read(), open(sys.argv[2],"rb").read()
labels=[("api key",sys.argv[3]),("license key",sys.argv[4]),
        ("valid msg",sys.argv[5]),("invalid msg",sys.argv[6])]
# also count the two readable fragments the compiler leaves of the license key
labels+=[("lic frag A","WKGT-2026-PRO-9F"),("lic frag B","9F3C-ADA7")]
for name,s in labels:
    b=base.count(s.encode()); h=hard.count(s.encode())
    print(f"{name:<14} | {b:>8} | {h:>8}")
PY
echo "(counts are raw byte occurrences in the whole file)"

echo
echo "############################################################"
echo "# 4. DISASSEMBLY: the license compare"
echo "############################################################"
if command -v objdump >/dev/null 2>&1; then
  echo "## BASELINE — a single length-==-23 (0x17) test decides the branch:"
  objdump -d "$BASE" 2>/dev/null | grep -E "cmpq +\\\$0x17" | head -3 || echo "  (pattern not found)"
  echo
  echo "## HARDENED — no such inline compare; decision runs through a byte-fold"
  echo "## loop with an opaque predicate (imul / and \$0x1 / xor / add / or):"
  objdump -d "$HARD" 2>/dev/null | grep -A6 -E "imul +%r9d,%eax" | head -7 || echo "  (pattern not found)"
else
  echo "objdump not found — skipping disassembly step (string-scan evidence above still holds)."
fi

echo
echo "############################################################"
echo "# 5. SIZES  (hardening does not shrink the file)"
echo "############################################################"
for b in "$BASE" "$HARD"; do printf "  %-34s %8d bytes\n" "$b" "$(wc -c < "$b")"; done
echo
echo "Done. See README.md for the interpretation and the honest limits."
