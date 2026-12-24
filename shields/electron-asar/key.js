// key.js
// Key derivation shared by the packer (harden.js) and the runtime loader (loader.js).
//
// In a real shipped app this secret does NOT live in a .js file — it lives inside
// the native loader binary (see native-loader/loader.c), compiled into the app
// executable, so it is not sitting next to the encrypted archive as plain text.
// Here it is a module only so the demo's packer and its reference loader agree on
// the same key. The honest limit is unchanged either way: see README.md ("What
// this does NOT protect against"). A key you can run is a key an attacker with a
// debugger can read.

const crypto = require("crypto");

// Embedded secret material. In production: baked into the native loader, ideally
// split / assembled at runtime rather than stored as one contiguous string.
const EMBEDDED_PASSPHRASE = "wicketgate-shield-electron-asar/demo-embedded-secret";
const KDF_SALT = Buffer.from("wg-asar-shield-kdf-salt-v1", "utf8");

function deriveKey() {
  // scrypt with fixed params so the packer and loader derive the identical 32-byte key.
  return crypto.scryptSync(EMBEDDED_PASSPHRASE, KDF_SALT, 32, {
    N: 1 << 14,
    r: 8,
    p: 1,
  });
}

// Container format for the encrypted archive. Deliberately NOT the ASAR format,
// so standard ASAR tooling cannot even parse it.
const MAGIC = Buffer.from("WGSHIELD1", "utf8"); // 9 bytes

module.exports = { deriveKey, MAGIC };
