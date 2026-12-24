// loader.js
// Runtime reference loader. This is what the SHIPPED app does instead of pointing
// Electron at a plain app.asar: it reads dist/app.asar.enc, decrypts it in memory
// with the embedded key, and hands back the plaintext ASAR bytes.
//
// It exists to PROVE two things the README claims:
//   1. the encryption round-trips  (decrypt -> a byte-identical, valid ASAR), and
//   2. the legitimate app can therefore still run,
// without which "encrypt the archive" would just be "corrupt the archive".
//
// In a real product this logic lives in the native loader binary (see
// native-loader/loader.c), not in a .js file. The honest limit (README) stands:
// an attacker who can run the app can run this same decryption.
//
// Usage: node loader.js            -> writes build/decrypted.asar, prints sha256
//        const buf = require("./loader.js").decrypt();  -> plaintext ASAR Buffer

const fs = require("fs");
const path = require("path");
const crypto = require("crypto");
const { deriveKey, MAGIC } = require("./key.js");

const ENC = path.join(__dirname, "dist", "app.asar.enc");

function decrypt(encPath = ENC) {
  const container = fs.readFileSync(encPath);
  const magic = container.subarray(0, MAGIC.length);
  if (!magic.equals(MAGIC)) {
    throw new Error("not a WGSHIELD container (bad magic)");
  }
  let off = MAGIC.length;
  const iv = container.subarray(off, off + 12);
  off += 12;
  const tag = container.subarray(off, off + 16);
  off += 16;
  const ciphertext = container.subarray(off);

  const decipher = crypto.createDecipheriv("aes-256-gcm", deriveKey(), iv);
  decipher.setAuthTag(tag);
  return Buffer.concat([decipher.update(ciphertext), decipher.final()]);
}

module.exports = { decrypt };

if (require.main === module) {
  const buf = decrypt();
  const out = path.join(__dirname, "build", "decrypted.asar");
  fs.writeFileSync(out, buf);
  const hash = crypto.createHash("sha256").update(buf).digest("hex");
  console.log("decrypted %d bytes -> %s", buf.length, out);
  console.log("sha256(decrypted) = %s", hash);
}
