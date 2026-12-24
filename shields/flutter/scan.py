#!/usr/bin/env python3
"""strings-style scan of a compiled file for known needles.

No external `strings` tool is assumed (this is Windows). We extract runs of
printable ASCII (>= 4 chars), then report, for each needle, how many times it
occurs as a substring of the raw bytes. Run with -I so an untrusted cwd cannot
shadow stdlib imports.

Usage: python -I scan.py <file> [needle1 needle2 ...]
If no needles are given, a default set for the demo app is used.
"""
import re
import sys

DEFAULT_NEEDLES = [
    "WKGT-SECRET-9f3c1a7b2d8e4056-DEMOKEY",  # the embedded API-key-shaped secret
    "LicenseValidator",                       # class name
    "verifyPremiumLicense",                   # public method name
    "deriveExpectedToken",                    # private method name
    "embeddedApiKey",                         # field name
]


def main() -> int:
    if len(sys.argv) < 2:
        print("usage: python -I scan.py <file> [needles...]", file=sys.stderr)
        return 2
    path = sys.argv[1]
    needles = sys.argv[2:] or DEFAULT_NEEDLES
    with open(path, "rb") as fh:
        data = fh.read()
    printable = set(data)  # not used directly; keep for clarity
    runs = re.findall(rb"[\x20-\x7e]{4,}", data)
    joined = b"\n".join(runs)
    print(f"file: {path}")
    print(f"size: {len(data)} bytes, printable-string runs: {len(runs)}")
    print("needle                           raw-hits  as-ascii-string")
    print("-" * 64)
    for n in needles:
        nb = n.encode()
        raw = data.count(nb)
        as_str = joined.count(nb)
        print(f"{n:<32} {raw:>8}  {as_str}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
