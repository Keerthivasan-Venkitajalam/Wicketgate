#!/usr/bin/env python3
"""
A tiny, honest `strings` substitute, built so the measurement tool is right here
in the repo and can be re-run by anyone.

It scans a file for runs of printable ASCII of at least --min bytes (the same
default, 4, that GNU `strings` uses) and either prints them all or, with
--grep SUBSTR, reports only whether a given secret appears in plain text and how
many times. No dependency on a `strings` binary, which Windows does not ship.

Usage:
    python scan.py <file> --grep "secret"      # count plaintext hits of one secret
    python scan.py <file> --min 6              # dump printable runs >= 6 bytes
"""
import argparse
import re
import sys


def printable_runs(data: bytes, min_len: int):
    # printable ASCII: space (0x20) .. tilde (0x7e), plus tab
    return re.findall(rb"[\x20-\x7e\t]{%d,}" % min_len, data)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("path")
    ap.add_argument("--min", type=int, default=4, help="minimum run length")
    ap.add_argument("--grep", default=None, help="report only this substring")
    args = ap.parse_args()

    with open(args.path, "rb") as fh:
        data = fh.read()

    runs = printable_runs(data, args.min)

    if args.grep is not None:
        needle = args.grep.encode()
        hits = [r for r in runs if needle in r]
        print(f"{args.path}")
        print(f"  looking for: {args.grep!r}")
        print(f"  plaintext matches: {len(hits)}")
        for h in hits:
            print(f"    > {h.decode(errors='replace')}")
        return 0 if hits else 1

    for r in runs:
        try:
            print(r.decode())
        except UnicodeDecodeError:
            print(r.decode(errors="replace"))
    return 0


if __name__ == "__main__":
    sys.exit(main())
