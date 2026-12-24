# Android shield — DEX bytecode

Hardens a developer's own shipped app logic against casual reverse-engineering:
reading the decompiled source and the embedded strings. Scoped to **DEX
bytecode** — the format Android app code compiles to — not the full APK
container. Two techniques, each applied and then measured against the tools an
attacker would actually reach for.

This is the same category of work as R8/ProGuard (which ship with the Android
build tooling) or commercial obfuscators. It does not attack anything; it makes
your own binary harder to read.

Like the rest of this project: every claim below is the output of a command you
can re-run. `./build.sh` builds the before and after and prints all of it.

## What it protects against

- **Reading the embedded secret from the string pool.** An API-key-shaped
  constant in the source lands verbatim in the `.dex` string table, where
  `strings`, `dexdump`, `jadx` or `baksmali` hand it straight back. The shield
  stores it XOR-encrypted and decrypts it at first use, so the plaintext is not
  in the file.
- **Reading the logic by its names.** `LicenseManager.validateLicense()` tells a
  reader what to patch. R8 renames classes, methods and fields to `a`, `b`, `c`
  and strips the source filename, so the disassembly carries no such hints.

## What it does **not** protect against

- **A runtime hook.** The key is plaintext in memory the moment `key()` runs.
  Frida, a debugger on a rooted device, or `Xposed` can read it straight out of
  the decrypted field or hook `String.equals`. String encryption raises effort;
  it does not keep a secret from a determined dynamic attacker. If the secret
  must stay secret from the device owner, it cannot live in the app at all —
  put it behind a server.
- **Reversing the XOR by hand.** The decrypt loop and the mask (`0x5a`) are
  both visible in the bytecode (see the `c()` disassembly below), and so is the
  ciphertext. A reverse engineer who reads the method can reconstruct the key.
  This is obfuscation, not cryptography — there is no key you don't also ship.
- **Renamed ≠ gone.** R8 renames symbols; it does not remove the control flow.
  The structure of `validateLicense` is intact under its new name `d`, and a
  patient reader follows it. Renaming defeats grep and skimming, not analysis.
- **The APK container.** This shield is DEX-only. Resources, the manifest,
  native `.so` libraries and signing are out of scope here.

Honest bottom line: this stops a casual reader and a `grep` for `sk_live`. It
does not stop someone willing to run the app under a hook.

## Tools used

All already on this machine; nothing was downloaded or installed.

| Tool | Version | Role | Path under the Android SDK |
|---|---|---|---|
| `javac` | OpenJDK 17.0.13 | compile `.java` → `.class` | (JDK) |
| `d8` | build-tools 34.0.0 | `.class` → baseline `.dex` | `build-tools/34.0.0/d8.bat` |
| `R8` | 8.7.18 | rename + shrink → hardened `.dex` | `cmdline-tools/latest/lib/r8.jar` |
| `dexdump` | build-tools 34.0.0 | inspect classes / string pool | `build-tools/34.0.0/dexdump.exe` |
| `baksmali` | 3.0.3 | disassemble `.dex` → readable smali | `cmdline-tools/latest/lib/external/.../smali-baksmali` |

`apktool` and `jadx` were not present and were **not** needed: `baksmali` gives
a decompiler-grade, human-readable view of the bytecode, which is what the
measurement requires.

## Path taken, and why

**Raw `.dex`, not a full APK.** There is no Gradle / Android Gradle Plugin on
this machine and no network to fetch one, so a real signed APK build was not
achievable without fabricating scaffolding. Working directly on DEX bytecode
assembled with `d8`/R8 from `javac` output is a complete, valid demonstration
of DEX-level hardening — the APK is just a zip around this `classes.dex`. The
component is plain Java (no `android.*` imports) so both builds also run on a
JVM, which is how behaviour-equivalence is checked.

## The component

`src/baseline/com/example/licensing/LicenseManager.java` — a hardcoded
API-key-shaped secret, a `validateLicense()` check and an `activationToken()`
derivation. `src/hardened/...LicenseManager.java` is the same component with the
secret stored XOR-encrypted (mask `0x5a`), decrypted lazily and cached. The
encrypted array is regenerated mechanically by `gen_hardened.py` from the key,
so it stays reproducible and auditable.

- **String encryption** is a source-level transform (the hardened source).
- **Identifier renaming** is applied by **R8** on the bytecode (`proguard/rules.pro`).

### One measured caveat that shaped the config

With R8's whole-program **optimizer on**, R8 evaluates the XOR-decrypt loop at
compile time (array and mask are constants) and folds the plaintext secret
*back* into the string pool — undoing the encryption. Measured directly: with
optimization on, the raw scan still `FOUND` the secret in the hardened `.dex`.
So `rules.pro` sets `-dontoptimize`: renaming and shrinking stay on, the
optimizer does not re-fold the constant. A production string-encryption pass
would instead run on bytecode *after* optimization, or use a key R8 cannot
constant-fold. Documented rather than hidden.

## Measured before / after

Run `./build.sh`. Real output follows.

### Behaviour is unchanged

Both builds, run on the JVM, print identically (so the hardening is sound):

```
validate(correct)=true
validate(wrong)=false
token=a9c5f6d8
```

### Raw string scan for the secret (`grep -a` on `classes.dex`)

```
--- baseline/classes.dex ---
FOUND plaintext secret:
sk_live_51H8xQ2eZvKYlo3kTnBq7fXdR
--- hardened/classes.dex ---
not found (good)
```

### Decompiled view — baseline (`baksmali disassemble`)

`com/example/licensing/LicenseManager.smali`, readable names, secret in clear:

```smali
.class public final Lcom/example/licensing/LicenseManager;
.source "LicenseManager.java"

.field private static final API_KEY:Ljava/lang/String; = "sk_live_51H8xQ2eZvKYlo3kTnBq7fXdR"
.field private final licensedTo:Ljava/lang/String;

.method static getApiKey()Ljava/lang/String;
    const-string v0, "sk_live_51H8xQ2eZvKYlo3kTnBq7fXdR"
    return-object v0
.end method
```

### Decompiled view — hardened

The class is now `b.smali` (was `LicenseManager`), `Main.smali` is the only
name left. Fields and methods are single letters; `.source` is stripped to
`"SourceFile"`; the secret is an obfuscated byte array:

```smali
.class public final Lb;
.source "SourceFile"

.field public static final b:[B
.field public static volatile c:Ljava/lang/String;
.field public final a:Ljava/lang/String;

.method static constructor <clinit>()V
    ...
    :array_a
    .array-data 1
        0x29t 0x31t 0x5t 0x36t 0x33t 0x2ct 0x3ft 0x5t 0x6ft 0x6bt
        0x12t 0x62t 0x22t 0xbt 0x68t 0x3ft 0x0t 0x2ct 0x11t 0x3t
        0x36t 0x35t 0x69t 0x31t 0xet 0x34t 0x18t 0x2bt 0x6dt 0x3ct
        0x2t 0x3et 0x8t
    .end array-data
.end method
```

The decrypt (`key()`, renamed to `c()`) survives as a runtime loop — the mask
`0x5a` is visible, which is the honest limit noted above:

```smali
.method public static c()Ljava/lang/String;
    sget-object v0, Lb;->c:Ljava/lang/String;   # cached?
    if-nez v0, :cond_25
    ...
    aget-byte v2, v2, v1
    xor-int/lit8 v2, v2, 0x5a                    # decrypt, byte by byte
    int-to-byte v2, v2
    ...
    new-instance v1, Ljava/lang/String;
    invoke-direct {v1, v0, v2}, Ljava/lang/String;-><init>([BLjava/nio/charset/Charset;)V
    ...
.end method
```

R8's mapping (`build/hardened/mapping.txt`) records the renames — keep it to
de-obfuscate your own stack traces, and never ship it:

```
com.example.licensing.LicenseManager -> b:
    java.lang.String licensedTo -> a
    byte[] K -> b
    java.lang.String apiKey -> c
    java.lang.String activationToken() -> a
    java.lang.String key() -> c
    boolean validateLicense(java.lang.String) -> d
```

### String-pool size (`dexdump -f`)

```
baseline string_ids_size : 44
hardened string_ids_size : 49
```

Note the count goes **up**, not down: string encryption adds the charset and
decrypt machinery. The win is not a smaller pool — it is that the *secret* is no
longer in it. Reported straight rather than cherry-picked.

## Reproduce

```sh
cd shields/android
./build.sh        # needs OpenJDK 17 + Android SDK build-tools & cmdline-tools
```

Override the SDK location with `ANDROID_SDK=/path/to/sdk ./build.sh`. The script
regenerates the encrypted array, compiles both variants, builds both `.dex`
files, runs both on the JVM to prove identical behaviour, then re-runs every
inspection above. Artifacts land in `build/`, captured output in
`build/evidence/`.

## Files

- `README.md` — this file.
- `build.sh` — reproducible build + measurement pipeline.
- `gen_hardened.py` — regenerates/verifies the encrypted-key array.
- `proguard/rules.pro` — R8 config (keep entry point, rename the rest).
- `src/baseline/com/example/licensing/LicenseManager.java` — the component, naive.
- `src/baseline/com/example/licensing/Main.java` — shared entry point / test driver.
- `src/hardened/com/example/licensing/LicenseManager.java` — string-encrypted variant.
- `.gitignore` — ignores the regenerable `build/` tree.
