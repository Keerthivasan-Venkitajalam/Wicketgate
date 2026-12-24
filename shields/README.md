# Shields

Format-specific hardening for code you ship to someone else's machine, where a
reverse proxy can't help you: a desktop app, a mobile build, a compiled binary.
Each shield here is a **measured demonstration**, not a production feature of the
`wicketgate` binary — it lives on its own, builds a real target, hardens it, and
then runs the real standard extraction tool against both the plain and the
hardened output and shows the difference in its own README.

The reason there is one directory per format, rather than one "obfuscator," is
the same reason the main project's README gives for not claiming this lightly:
each packaging format is a different problem with different tools, and the only
honest way to say "this works" is to measure it against the thing an attacker
would actually run. This follows [`bla`](https://github.com/qybaihe/bla), which
built and measured format-specific shields one at a time rather than claiming
blanket coverage.

| Shield | Target format | Techniques | Measured against |
|---|---|---|---|
| [electron-asar](electron-asar/) | Electron ASAR archive | JS obfuscation (RC4 string encryption, identifier mangling, control-flow flattening) + AES-256-GCM archive encryption | `@electron/asar` extract/list |
| [native](native/) | Compiled Rust/native binary | compile-time XOR string encryption, split opaque-predicate license compare, symbol strip | custom strings scan + `objdump` disassembly |
| [android](android/) | Android DEX bytecode | R8 identifier renaming + source-level string encryption | `baksmali` disassembly + raw `grep` |
| [flutter](flutter/) | Flutter / Dart AOT snapshot | `dart --obfuscate` symbol renaming + XOR string encryption | strings scan (cross-checked with `strings`) |

## The one ceiling all four share

**You can decrypt anything you can run.** Every shield here protects against
casual, one-command reverse-engineering — the curious user who runs `asar
extract`, `strings`, or a decompiler and reads your secrets in ten seconds. None
of them survives a motivated analyst with a debugger attached to the running
program, because the app itself must decrypt its own strings and archives to
work, and a breakpoint set just after that moment recovers the plaintext.

So these raise the *cost* of understanding and lifting your code; they do not
make it impossible. Each shield's own README says exactly what it does and does
not stop, with the real before/after output. None claims more than it measured.

Storing a genuine secret — a live API key, a signing key — inside client code
that ships to users is the wrong design regardless of how well it is obfuscated.
These shields are for raising the bar on *reverse-engineering your logic*, not
for making a shipped secret safe. It never is.

## Running them

Each directory is self-contained with its own reproducible build/measure script
(`harden.js` + `verify.js`, `pipeline.sh`, `build.sh`, `build_and_scan.ps1`) and
its own toolchain notes. None is part of the Cargo workspace; they do not build
with `cargo build` and are not needed to build or run Wicketgate itself.
