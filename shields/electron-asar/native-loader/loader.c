/*
 * native-loader/loader.c  —  REFERENCE / ILLUSTRATIVE, not compiled by this demo.
 *
 * In a shipped product the decryption that loader.js performs lives HERE instead:
 * compiled into the app's native loader (a small launcher, or a patched Electron
 * main, or a Node native addon) so the key material is bytes inside an executable
 * rather than a string in a .js file sitting next to the encrypted archive.
 *
 * This file exists to make the design concrete and to be honest about what the
 * JS loader is standing in for. It is deliberately NOT wired into the pipeline:
 * no C toolchain is required to reproduce the measured results in README.md
 * (those come from harden.js + verify.js, pure Node). Compiling this would need
 * a crypto library (e.g. OpenSSL/libsodium) and the real embedded key bytes.
 *
 * The honest limit is identical whether the key sits in C or JS: a native binary
 * can be disassembled, the key recovered, and the archive decrypted. Burying the
 * key in native code raises effort; it does not change the ceiling. See
 * README.md -> "What this does NOT protect against".
 */

#include <stdint.h>
#include <stddef.h>

/*
 * Embedded key material. In a real build this is NOT one contiguous readable
 * array: split it, XOR it with a build-time constant, or assemble it from
 * several translation units so a simple `strings` / memory scan does not reveal
 * a 32-byte run. Shown here as a placeholder for clarity.
 */
static const uint8_t EMBEDDED_KEY_PART_A[16] = { /* ... */ 0 };
static const uint8_t EMBEDDED_KEY_PART_B[16] = { /* ... */ 0 };

/* Container layout written by harden.js: MAGIC(9) | IV(12) | TAG(16) | CIPHERTEXT */
#define WG_MAGIC      "WGSHIELD1"
#define WG_MAGIC_LEN  9
#define WG_IV_LEN     12
#define WG_TAG_LEN    16

/*
 * decrypt_asar: read `in` (the on-disk app.asar.enc), verify the GCM tag, and
 * write the plaintext ASAR into `out` (caller-owned, in memory). Returns 0 on
 * success. The plaintext is handed to Electron WITHOUT ever touching disk, so
 * there is no decrypted app.asar for a casual copy. (A debugger on the running
 * process can still read it from memory — that is the documented ceiling.)
 *
 * Body omitted: it is a standard AES-256-GCM open with the assembled key. The
 * runnable, measured equivalent is loader.js in the parent directory.
 */
int decrypt_asar(const uint8_t *in, size_t in_len, uint8_t *out, size_t *out_len);
