# Electron ASAR shield

A measured hardening pipeline for one packaging format: the Electron **ASAR**
archive. It makes `asar extract` / `asar list` — the standard way anyone opens a
shipped Electron app — stop handing back readable source.

This is the developer-side equivalent of a commercial JS obfuscator (Jscrambler,
`javascript-obfuscator`) plus archive encryption: you harden your *own* shipped
app against casual reverse-engineering. It is not an attack tool, and it does not
survive a motivated reverse engineer. See [What this does NOT protect against](#what-this-does-not-protect-against).

Scoped to ASAR only, on purpose. Other packaging formats (native binaries,
Android DEX/APK, Flutter AOT) each need their own engineering and their own
measured evidence; none of that is claimed here.

## What it protects against

The default Electron app ships its JavaScript in `resources/app.asar`. ASAR is
**not** encryption — it is an uncompressed concatenation with a JSON header.
`npm i -g @electron/asar && asar extract app.asar out/` returns every source
file verbatim. That is the exposure this shield closes, in two layers:

1. **JS hardening** (`javascript-obfuscator`): identifier mangling
   (`renameGlobals`), string-array extraction with **RC4 string encryption**,
   control-flow flattening, dead-code injection, object-key transformation.
   This is more than minification — minified code is still readable and keeps
   its strings; here identifiers and string literals are both gone from the text.
2. **Archive encryption**: the hardened files are packed into an ASAR, then the
   whole archive is encrypted with **AES-256-GCM** and wrapped in a non-ASAR
   container. The shipped file is `app.asar.enc`; there is no plain `app.asar`.
   `asar extract` on it does not fail gracefully — it does not recognize the
   format at all.

The app decrypts the archive in memory at launch using a key that, in a real
build, is embedded in the app's **native loader** (see
[`native-loader/loader.c`](native-loader/loader.c)); in this demo the runnable
reference loader is [`loader.js`](loader.js).

## What this does NOT protect against

Said plainly, in the house style of the main project:

- **It does not stop someone who can run your app.** The app must decrypt the
  archive to execute it, so the key is present at runtime. A debugger attached to
  the running process, or a dump of its memory, recovers the plaintext ASAR.
  **You can decrypt anything you can run.** This is a hard ceiling; no amount of
  obfuscation or encryption removes it.
- **It does not make the JS unrecoverable, only unreadable.** Obfuscation is
  reversible with effort — beautifiers, AST analysis, and deobfuscation tools
  (and now LLMs) undo much of it. It raises the cost of understanding the code;
  it does not hide the logic from a determined analyst.
- **Burying the key in native code raises effort, not the ceiling.** A native
  binary can be disassembled and the key extracted. The native loader is a
  speed bump, not a vault.
- **It is not DRM and not anti-tamper.** It does not detect modification, does
  not phone home, does not stop the app from being re-packaged.
- **It protects the ASAR only.** Anything outside the archive — native modules,
  assets, the Electron binary itself — is untouched.

What it *does* buy: the `asar extract` one-liner that any curious user can run in
ten seconds no longer works, and the strings/function names that make casual
source-grepping trivial are gone. That is the honest scope.

## Files

```
shields/electron-asar/
  README.md            this file
  package.json         dev deps: @electron/asar, javascript-obfuscator
  key.js               shared AES key derivation + container magic
  harden.js            the pipeline: obfuscate -> pack -> encrypt (also packs a plain baseline)
  loader.js            runnable reference loader: decrypts app.asar.enc back to a valid ASAR
  verify.js            the measured test: runs the real `asar` tool against each artifact
  native-loader/
    loader.c           illustrative C showing where the key lives in a shipped build (not compiled)
  demo-app/            minimal Electron app used as the hardening target (real, readable source)
    package.json
    src/{main.js,preload.js,renderer.js,index.html}
  build/               generated: original.asar, app-obfuscated.asar, extraction dirs
  dist/                generated: app.asar.enc  (the shipped artifact)
```

`build/` and `dist/` are generated — delete and re-create them with the commands
below.

## How to run it

```sh
cd shields/electron-asar
npm install        # @electron/asar, javascript-obfuscator
node harden.js     # build demo app -> harden -> encrypt
node verify.js     # attempt extraction against each artifact, print real output
```

Electron itself is **not** required — the pipeline only needs a real, valid ASAR,
which `@electron/asar` produces without Electron running. The demo app is
therefore never launched; semantic preservation of the obfuscation is instead
proven directly (section E below).

Byte sizes and SHA-256 hashes differ on every run: the AES IV is random and the
obfuscator randomizes its output. The *outcomes* (which greps find what, which
exit codes) are stable.

## Measured evidence

Verbatim output of `node verify.js` on this machine (Node v22.19.0, Windows,
`@electron/asar` 4.3.4, `javascript-obfuscator` 5.12.2). Nothing below is
paraphrased. Re-run `node verify.js` to reproduce.

### A. Baseline — the standard `asar` tool vs a plain archive

```
$ asar list  build\original.asar
\index.html
\main.js
\preload.js
\renderer.js
[exit code: 0]

$ asar extract build\original.asar build\extract-original
[exit code: 0]

--- recovered build\extract-original\main.js (first 600 bytes) ---
// demo-app/src/main.js
// Main process of the demo Electron app. This is the kind of source a developer
// does NOT want handed back verbatim by `asar extract`. ...

const { app, BrowserWindow, ipcMain } = require("electron");
const path = require("path");
const crypto = require("crypto");

const LICENSE_SALT = "wicketgate-demo-license-salt-7f3a";
const UPDATE_ENDPOINT = "https://updates.demo-app.example/v1/manifest.json ...[truncated]

grep for secrets in recovered plain source:
  FOUND   verifyLicenseKey
  FOUND   LICENSE_SALT
  FOUND   UPDATE_ENDPOINT
  FOUND   updates.demo-app.example
```

Full source, every secret, from a one-liner. This is the default Electron app.

### B. Hardened — the same tool vs `dist/app.asar.enc`

```
$ asar list  dist\app.asar.enc
RangeError [ERR_BUFFER_OUT_OF_BOUNDS]: Attempt to access memory outside buffer bounds
    at Buffer.readUInt32LE (node:internal/buffer:222:5)
    at Pickle.getPayloadSize (.../@electron/asar/lib/pickle.js:177:28)
    at readArchiveHeaderSync (.../@electron/asar/lib/disk.js:229:27)
    ...
  code: 'ERR_BUFFER_OUT_OF_BOUNDS'
[exit code: 1]

$ asar extract dist\app.asar.enc build\extract-enc
RangeError [ERR_BUFFER_OUT_OF_BOUNDS]: Attempt to access memory outside buffer bounds
    at Pickle.getPayloadSize (.../@electron/asar/lib/pickle.js:177:28)
    at extractAll (.../@electron/asar/lib/asar.js:233:24)
    ...
  code: 'ERR_BUFFER_OUT_OF_BOUNDS'
[exit code: 1]

first 16 bytes of dist/app.asar.enc (hex):
  5747534849454c4431...        (= "WGSHIELD1" + random IV bytes)
```

The tool does not list, does not extract, does not recognize the format. Exit 1.

### C. The obfuscation layer — extract the *pre-encryption* ASAR and read it

Even if the key leaked and the archive were decrypted back to a plain ASAR, the
JS inside is obfuscated:

```
$ asar extract build\app-obfuscated.asar build\extract-obfuscated
[exit code: 0]

--- recovered build\extract-obfuscated\main.js (first 600 bytes) ---
const _0x5bcd4d=_0x1711;function _0x43ff(){const _0x4ad9f2=['W5/dTSklnZe','hXHzWOjQW64',
'nmoGncRcJ2S','WR9sWQBcRKyD','WR0+r8kOW6a','e8oaWPqhWPRcLvK','W7xcHMxdRW','n8orfKm', ...

grep for the same secrets in the recovered obfuscated source:
  absent  verifyLicenseKey
  absent  LICENSE_SALT
  absent  UPDATE_ENDPOINT
  absent  updates.demo-app.example
```

Every marker that was FOUND in section A is **absent** here: identifiers mangled,
strings pulled into an RC4-encrypted array.

### D. Round-trip — the app's own loader still works

Encryption that could not be undone would just be corruption. The reference
loader decrypts `app.asar.enc` back to a **byte-identical** valid ASAR:

```
sha256(loader.decrypt(app.asar.enc)) = 51c57f1852ae6329f5e809fb9167b0b52ee8cfca6787746f206c986349de01ef
sha256(build/app-obfuscated.asar)    = 51c57f1852ae6329f5e809fb9167b0b52ee8cfca6787746f206c986349de01ef
match: YES — decryption reproduces the valid ASAR exactly
```

(These two hashes match each other within a run; both change run-to-run.)

### E. Semantic preservation — obfuscation does not change behavior

Electron is not installed, so the app is not executed. Instead the exact
`OBF_OPTIONS` from `harden.js` are applied to a self-contained module and its
output is compared before vs after:

```
  digest(""):                 plain=1324841773 obf=1324841773  ok
  digest("ABC-123"):          plain=2468824666 obf=2468824666  ok
  digest("zzz"):              plain=1906897645 obf=1906897645  ok
  digest("license-key-9f3a2"): plain=2443706864 obf=2443706864  ok
  export label:               plain="SemanticCheckPro" obf="SemanticCheckPro"  ok
  grep obfuscated for "SemanticCheckPro": absent (string encrypted)
  grep obfuscated for "digest":           absent (identifier mangled)
  result: behavior identical before and after obfuscation
```

## Container format

`app.asar.enc` layout, written by `harden.js` and read by `loader.js` /
`native-loader/loader.c`:

```
offset  bytes  field
0       9      magic  "WGSHIELD1"
9       12     AES-256-GCM IV (random per build)
21      16     GCM authentication tag
37      ...    ciphertext (the AES-256-GCM-encrypted ASAR bytes)
```

Key: `scrypt(N=2^14, r=8, p=1)` over an embedded passphrase + fixed salt →
32 bytes. In this demo the passphrase lives in `key.js` so the packer and the
reference loader agree; in a real build it lives in the native loader. The
derivation is the same either way, and so is the ceiling in
[What this does NOT protect against](#what-this-does-not-protect-against).

## Prior art

The approach — format-specific shields, each built and measured against the real
standard tooling rather than claimed — follows [`bla`](https://github.com/qybaihe/bla).
This directory is the ASAR shield; it carries its own evidence table above and
claims nothing it did not measure.
