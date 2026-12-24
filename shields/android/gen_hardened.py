#!/usr/bin/env python3
"""Regenerate the string-encrypted array inside the hardened LicenseManager.

Keeps the shield reproducible: the hardened source's byte array is derived
mechanically from the plaintext key and MASK, not hand-typed. Run with no args
to verify the committed array matches, or --write to regenerate the file.

    python gen_hardened.py            # verify only (exit 1 on mismatch)
    python gen_hardened.py --write    # rewrite the K = { ... } block
"""
import re
import sys
from pathlib import Path

KEY = "sk_live_51H8xQ2eZvKYlo3kTnBq7fXdR"
MASK = 0x5A
SRC = Path(__file__).parent / "src" / "hardened" / "com" / "example" / "licensing" / "LicenseManager.java"


def signed_bytes(key: str, mask: int):
    return [(((ord(c) ^ mask) + 128) % 256) - 128 for c in key]


def format_block(vals):
    # 17 values per line to match the committed layout.
    lines, i = [], 0
    while i < len(vals):
        chunk = vals[i:i + 17]
        lines.append("        " + ", ".join(str(v) for v in chunk))
        i += 17
    return "{\n" + ",\n".join(lines) + "\n    }"


def main():
    vals = signed_bytes(KEY, MASK)
    want = format_block(vals)
    text = SRC.read_text(encoding="utf-8")
    pat = re.compile(r"\{\s*\n.*?\n\s*\}", re.DOTALL)
    # locate the K = { ... } initializer specifically
    k_pat = re.compile(r"(private static final byte\[\] K = )\{.*?\};", re.DOTALL)
    new = k_pat.sub(lambda m: m.group(1) + want + ";", text, count=1)
    if "--write" in sys.argv:
        SRC.write_text(new, encoding="utf-8")
        print(f"wrote {len(vals)} bytes to {SRC}")
    else:
        if new != text:
            print("MISMATCH: committed array differs from generated one. Run --write.")
            sys.exit(1)
        print(f"OK: committed array matches ({len(vals)} bytes, mask=0x{MASK:02X}).")


if __name__ == "__main__":
    main()
