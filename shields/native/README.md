# Native-binary shield

Hardens a compiled program against **casual** reverse-engineering: reading its
strings and skimming its disassembly. It is the native-binary entry the root
README's roadmap marked NOT YET BUILT. This is the measured evidence table that
the roadmap said would have to exist before the claim is made.

It is a developer protecting their own binary — the same category as VMProtect,
Themida or an LLVM obfuscation pass — not an attack tool. Everything here is one
small, zero-dependency Rust crate, standalone (not a member of the repo's
workspace), so it cannot collide with the rest of the tree.

## What it protects against, and what it does not

| | Casual `strings` scan | Casual disassembly skim | Debugger with a breakpoint | Full decompiler + patience |
|---|---|---|---|---|
| Hardcoded secret strings | **blocked** (encrypted) | **blocked** | recoverable after decrypt | recoverable |
| License-check branch | **not a plaintext key compare** | **no single `cmp`/`je` tell** | recoverable | recoverable |

Plainly: this stops someone who runs `strings` on your binary and reads the API
key straight out, and someone who opens it in a disassembler and spots the one
`cmp` against your license key's length. It does **not** stop someone who attaches
a debugger and sets a breakpoint *after* a string is decrypted in memory, nor a
patient reverse engineer with a decompiler. The encryption key is in the binary;
anyone who finds it can XOR the ciphertext back by hand. This raises the cost of
casual cracking, nothing more. Treat it the way the root README treats the gate:
a real, measured, bounded improvement — not a guarantee.

If a secret must be *impossible* to recover from a binary you ship, do not ship
it in the binary. Put it behind a server the user authenticates to.

## What it actually does

Three techniques, applied to a demo binary (`src/main.rs`) that holds the three
things an attacker wants — a hardcoded API-key-shaped secret, a license check
with a flippable valid/invalid branch, and a plain banner string:

1. **Compile-time string encryption** (`src/obf.rs`, the `obf!` macro). Each
   protected literal is XOR-encrypted in a `const` block, so only the ciphertext
   and the rolling key reach the binary's read-only data. The plaintext is
   rebuilt on the stack at the point of use. Hand-rolled, no dependency — the
   whole scheme is ~40 lines you can read.
2. **Split, opaque-predicate comparison** (`obf_eq` / `diff_step`). The baseline
   `input == EXPECTED` lowers to a length check plus a compare against the
   plaintext key. The hardened version folds the comparison byte-by-byte across
   two `#[inline(never)]` functions, salted with an opaque predicate
   (`(i*i + i) & 1`, always 0) and fenced with `black_box` so the optimizer
   cannot fold it back into a plain `memcmp`. Exact equality is preserved.
3. **Symbol stripping** (`-C strip=symbols`). Applied for completeness. **On this
   Windows/MSVC toolchain it made no measurable difference** — see the honesty
   note below. Kept in the pipeline because it is correct and does matter on
   ELF/other toolchains, but it earns no row in the evidence table here.

## How to run it

```sh
cd shields/native
bash pipeline.sh          # builds both binaries and re-runs every measurement
```

Or by hand:

```sh
# baseline: secrets in the clear, symbols kept
cargo build --release

# hardened: encrypted strings + split compare, stripped, into its own target dir
RUSTFLAGS="-C strip=symbols" cargo build --release --features harden --target-dir target-hardened

# measure (scan.py is a self-contained `strings` substitute; Windows ships none)
python scan.py target/release/demo.exe            --grep "sk_live_wgate_7h3R34lK3yN3v3rSh1pTh1s_4b9c2d"
python scan.py target-hardened/release/demo.exe   --grep "sk_live_wgate_7h3R34lK3yN3v3rSh1pTh1s_4b9c2d"
```

`scan.py` finds runs of printable ASCII (same default length, 4, as GNU
`strings`) and, with `--grep`, reports whether one secret survives in plain text.
Building the measuring tool here, instead of trusting a `strings` we don't ship,
is the honest version of the claim.

## The measured evidence

All output below is copied verbatim from `bash pipeline.sh` on
`rustc 1.100.1`, `x86_64-pc-windows-msvc`, `objdump` 2.x (MSYS2). Re-run it to
check.

### Both binaries behave identically

Hardening changed what the file leaks, not what the program does:

```
-- target-hardened/release/demo.exe wrong key --
Wicketgate native shield demo (hardened build)
api key ends with ...9c2d
License INVALID - access denied.
-- target-hardened/release/demo.exe correct key --
Wicketgate native shield demo (hardened build)
api key ends with ...9c2d
License valid - unlocking pro features.
```

### Plaintext scan: every secret that leaked is gone

Raw byte-occurrence count in the whole file:

```
secret         | baseline | hardened
---------------+----------+---------
api key        |        1 |        0
license key    |        0 |        0
valid msg      |        1 |        0
invalid msg    |        1 |        0
lic frag A     |        1 |        0
lic frag B     |        1 |        0
```

Read this honestly:

- **api key, valid msg, invalid msg** — one plaintext copy in the baseline, gone
  in the hardened build. This is the headline result.
- **license key** — the *full contiguous* 23-byte literal reports 0 even in the
  baseline, because the compiler stores it overlapped with a duplicate. That is
  not protection: the two readable halves `lic frag A` (`WKGT-2026-PRO-9F`) and
  `lic frag B` (`9F3C-ADA7`) are both present in the baseline, and anyone reading
  `strings` output reconstructs `WKGT-2026-PRO-9F3C-ADA7` by eye. Both fragments
  are gone in the hardened build.

For the baseline, the API key sits in the clear right next to the messages:

```
$ python scan.py target/release/demo.exe --grep "sk_live_wgate_7h3R34lK3yN3v3rSh1pTh1s_4b9c2d"
  plaintext matches: 1
    > License INVALID - access denied.License valid - unlocking pro features.Wicketgate native shield demo (baseline build)sk_live_wgate_7h3R34lK3yN3v3rSh1pTh1s_4b9c2d
```

The same scan on the hardened build returns `plaintext matches: 0`.

### Disassembly: the license branch loses its tell

Baseline — a single compare of the input length against `0x17` (23, the key's
length) decides the branch. A cracker greps for exactly this, then flips the
`sete`/`jne` next to it:

```
   14000109c:	48 83 7d d0 17       	cmpq   $0x17,-0x30(%rbp)
   1400010a1:	40 0f 94 c7          	sete   %dil
```

Hardened — there is no such inline compare. The decision runs through the
byte-fold loop, and `diff_step` disassembles to the opaque predicate itself
(`imul` for `i*i`, `and $0x1` that is always 0, then `xor`/`add`/`or`), with no
plaintext key anywhere in it:

```
   1400017e5:	41 0f af c1          	imul   %r9d,%eax
   1400017e9:	24 01                	and    $0x1,%al
   1400017eb:	44 30 c2             	xor    %r8b,%dl
   1400017ee:	00 d0                	add    %dl,%al
   1400017f0:	08 c8                	or     %cl,%al
   1400017f2:	c3                   	ret
```

### Size: hardening does not shrink the file

```
  target/release/demo.exe              138240 bytes
  target-hardened/release/demo.exe     140800 bytes
```

The hardened binary is **larger** (decryption code and panic metadata), even
after `strip`. Anyone who expects obfuscation to make a binary smaller is
measuring the wrong thing.

## Honesty note on `strip`

The pipeline passes `-C strip=symbols`, and it changed nothing measurable here.
MSVC release binaries carry **no COFF symbol table** to begin with (`objdump -t`
prints `no symbols` for both the baseline and the hardened `.exe`), and debug
information lives in a side-car `demo.pdb` that `strip` does not touch — both
`.pdb` files are byte-for-byte the same size. On an ELF target, stripping would
remove a real `.symtab`; on this toolchain it is a no-op, so it gets no credit in
the table above. Measuring it and reporting the null result is the point.

A second honest wrinkle: the hardened `.exe` gains two source-path fragments
(`main.rs`, `obf.rs`) that the baseline does not have, from panic sites inside
the decryption code (`String::from_utf8(...).expect(...)`). They leak no secret,
but they are there, and a `panic = "abort"` profile plus a non-panicking decode
path would remove them. Left as-is so the measurement reflects the simple,
obvious build.

## Files

```
shields/native/
├── Cargo.toml        standalone crate; empty [workspace] keeps it out of the root workspace
├── src/
│   ├── main.rs       demo target: same secrets, baseline vs. hardened behind a feature
│   └── obf.rs        obf! compile-time string encryption + split opaque-predicate compare
├── scan.py           self-contained `strings` substitute and single-secret grep
├── pipeline.sh       builds both binaries and re-runs every measurement above
├── .gitignore        ignores target/ and target-hardened/
└── README.md         this file
```

MIT, matching the root project.
