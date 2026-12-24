# Flutter / Dart AOT shield

Hardens a developer's own shipped Flutter build against *casual* reverse
engineering — recovering class and method names, and secrets, from the
compiled binary with a `strings` scan. It is the same category as Flutter's
own documented `--obfuscate` release flag; it is not an attack tool.

Scope here is the **compiled Dart AOT snapshot** (`app.so`), measured on a
**Windows desktop release build**, which is the realistic release target on
this machine. The technique is identical on Android/iOS AOT targets; only the
packaging around the snapshot differs.

## What it protects against

- A plain `strings`/grep scan of the shipped snapshot recovering your Dart
  **class and method names** (`LicenseValidator`, `verifyPremiumLicense`, …).
- The same scan recovering a **hardcoded string literal** (an API-key-shaped
  secret), *if* you add the string-encryption layer below.

## What it does NOT do

- **It is not encryption of your program.** Dart's `--obfuscate` only renames
  symbols. Per Flutter's own docs, it "does *not* encrypt resources nor does
  it protect against reverse engineering" beyond renaming.
- **`--obfuscate` alone does not hide string literals.** The hardcoded secret
  survives obfuscation in plain bytes — see the measured table below. Only the
  extra XOR layer removes it, and **XOR with an embedded key is obfuscation,
  not cryptography**: anyone who runs the app or reads the decode routine
  recovers the key. Storing secrets in a client app is a poor practice to
  begin with; the honest goal is only to defeat a plaintext scan.
- **It does not stop a debugger**, a memory dump, or anyone who obtains the
  `--split-debug-info` symbol map. That map de-obfuscates stack traces back to
  the original names, so `debug-info/` is `.gitignore`d here and must never be
  shipped.
- **Enum names are not obfuscated** by Dart (documented), and anything that
  relies on `runtimeType`/`Type.toString()` will see obfuscated results.

## Toolchain note (honest)

Flutter 3.44.2 on this machine is on channel `[user-branch]` / "unknown
source" — not a standard stable install (`flutter doctor` flags it). The
builds worked unmodified. One documented-behaviour divergence: the docs say a
Windows x64 obfuscated build emits a `.pdb`; `--split-debug-info` here instead
produced `app.windows-x64.symbols`. Builds used Visual Studio Build Tools 2022.

## Build commands

```powershell
# baseline (no hardening)
flutter build windows --release

# obfuscation only (symbols renamed; keep the symbol map private)
flutter build windows --release --obfuscate --split-debug-info=debug-info/obf

# obfuscation + string-encryption layer: swap in the encrypted source variant,
# then build with the same flags (see build_and_scan.ps1).
```

The whole pipeline — build all three, scan each — is reproducible with:

```powershell
pwsh -File .\build_and_scan.ps1
```

## Measured evidence

A `strings`-style scan (`scan.py`, no external tool required) of the compiled
AOT snapshot `app.so`. `raw-hits` = substring occurrences in the raw bytes;
cross-checked independently with mingw `strings`, same result. Real output:

```
== scan: baseline ==
file: artifacts/app.baseline.so
size: 3146640 bytes, printable-string runs: 22468
needle                           raw-hits  as-ascii-string
----------------------------------------------------------------
WKGT-SECRET-9f3c1a7b2d8e4056-DEMOKEY        1  1
LicenseValidator                            1  1
verifyPremiumLicense                        1  1
deriveExpectedToken                         1  1
embeddedApiKey                              0  0

== scan: obfuscated ==
file: artifacts/app.obfuscated.so
size: 2507664 bytes, printable-string runs: 17540
needle                           raw-hits  as-ascii-string
----------------------------------------------------------------
WKGT-SECRET-9f3c1a7b2d8e4056-DEMOKEY        1  1
LicenseValidator                            0  0
verifyPremiumLicense                        0  0
deriveExpectedToken                         0  0
embeddedApiKey                              0  0

== scan: obfuscated-encrypted ==
file: artifacts/app.obfuscated-encrypted.so
size: 2507664 bytes, printable-string runs: 17547
needle                           raw-hits  as-ascii-string
----------------------------------------------------------------
WKGT-SECRET-9f3c1a7b2d8e4056-DEMOKEY        0  0
LicenseValidator                            0  0
verifyPremiumLicense                        0  0
deriveExpectedToken                         0  0
embeddedApiKey                              0  0
```

Reading it:

| needle | baseline | obfuscated | obfuscated + encrypted |
|---|---|---|---|
| secret literal (`WKGT-SECRET-…`) | **present** | **still present** | **gone** |
| `LicenseValidator` (class) | present | gone | gone |
| `verifyPremiumLicense` (method) | present | gone | gone |
| `deriveExpectedToken` (method) | present | gone | gone |

- Obfuscation removes the **symbol names** but, as documented, **leaves the
  string literal in plain bytes**.
- The XOR string-encryption layer is what removes the **literal**.
- `embeddedApiKey` reads `0` even in the baseline: it is a `static const`, so
  the Dart front-end inlines it and the field identifier never becomes a
  symbol in the snapshot. Honest footnote, not an obfuscation win.

## Layout

```
shields/flutter/
  README.md               this file
  build_and_scan.ps1      reproducible pipeline (build x3, scan each)
  scan.py                 strings-style scanner (python -I scan.py <file>)
  demo_app/               minimal Flutter app with content worth protecting
    lib/main.dart         references the protected logic so it isn't tree-shaken
    lib/license_validator.dart   active variant (defaults to plain)
    lib/_variants/plain.dart     plaintext secret (baseline / obfuscation-only)
    lib/_variants/encrypted.dart XOR-obscured secret (string-encryption layer)
  artifacts/              scanned snapshots (gitignored, regenerable)
  debug-info/             symbol maps — SECRET, gitignored, never ship
```
