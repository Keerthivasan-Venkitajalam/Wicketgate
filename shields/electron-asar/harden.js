// harden.js
// End-to-end hardening pipeline for the ASAR archive format.
//
//   demo-app/src  --(1 obfuscate JS)-->  build/staging
//                 --(2 pack to ASAR)-->  build/app-obfuscated.asar
//                 --(3 encrypt bytes)-->  dist/app.asar.enc   (NOT a valid ASAR)
//
// For the measured before/after test it also produces a plain baseline:
//   demo-app/src  --(pack as-is)-->      build/original.asar  (readable source)
//
// Run:  node harden.js
// Then: node verify.js   (attempts extraction against both and prints the result)

const fs = require("fs");
const path = require("path");
const crypto = require("crypto");
const asar = require("@electron/asar");
const JavaScriptObfuscator = require("javascript-obfuscator");
const { deriveKey, MAGIC } = require("./key.js");

const ROOT = __dirname;
const SRC = path.join(ROOT, "demo-app", "src");
const BUILD = path.join(ROOT, "build");
const DIST = path.join(ROOT, "dist");
const STAGING = path.join(BUILD, "staging");

const ORIGINAL_ASAR = path.join(BUILD, "original.asar");
const OBF_ASAR = path.join(BUILD, "app-obfuscated.asar");
const ENC_OUT = path.join(DIST, "app.asar.enc");

function rmrf(p) {
  if (fs.existsSync(p)) fs.rmSync(p, { recursive: true, force: true });
}

function copyTree(from, to) {
  fs.mkdirSync(to, { recursive: true });
  for (const entry of fs.readdirSync(from, { withFileTypes: true })) {
    const s = path.join(from, entry.name);
    const d = path.join(to, entry.name);
    if (entry.isDirectory()) copyTree(s, d);
    else fs.copyFileSync(s, d);
  }
}

// Real JS hardening: identifier mangling + string-array encryption + control-flow
// flattening + dead-code injection. This is more than minification: identifiers
// are renamed and string literals are removed from the source and decoded at
// runtime from an encrypted array.
const OBF_OPTIONS = {
  compact: true,
  controlFlowFlattening: true,
  controlFlowFlatteningThreshold: 1,
  deadCodeInjection: true,
  deadCodeInjectionThreshold: 0.4,
  identifierNamesGenerator: "hexadecimal",
  // Mangle module-internal top-level identifiers too (LICENSE_SALT, UPDATE_ENDPOINT,
  // local function names). transformObjectKeys additionally pulls the public export
  // key strings into the encrypted string array, so a text grep no longer finds them
  // either, while `require(...).verifyLicenseKey` still resolves at runtime (the key
  // is rebuilt from the string array). Semantic preservation of these options is
  // checked directly in verify.js, section E.
  renameGlobals: true,
  stringArray: true,
  stringArrayEncoding: ["rc4"],
  stringArrayThreshold: 1,
  splitStrings: true,
  splitStringsChunkLength: 6,
  transformObjectKeys: true,
  numbersToExpressions: true,
  simplify: true,
};

function obfuscateStagingJs(dir) {
  for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
    const p = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      obfuscateStagingJs(p);
    } else if (entry.name.endsWith(".js")) {
      const code = fs.readFileSync(p, "utf8");
      const out = JavaScriptObfuscator.obfuscate(code, OBF_OPTIONS).getObfuscatedCode();
      fs.writeFileSync(p, out, "utf8");
    }
  }
}

function sha256(buf) {
  return crypto.createHash("sha256").update(buf).digest("hex");
}

async function main() {
  console.log("[1/5] clean");
  rmrf(BUILD);
  rmrf(DIST);
  fs.mkdirSync(BUILD, { recursive: true });
  fs.mkdirSync(DIST, { recursive: true });

  console.log("[2/5] pack plain baseline  -> build/original.asar");
  await asar.createPackage(SRC, ORIGINAL_ASAR);

  console.log("[3/5] obfuscate JS         -> build/staging");
  copyTree(SRC, STAGING);
  obfuscateStagingJs(STAGING);

  console.log("[4/5] pack obfuscated      -> build/app-obfuscated.asar");
  await asar.createPackage(STAGING, OBF_ASAR);

  console.log("[5/5] encrypt archive      -> dist/app.asar.enc");
  const plainAsar = fs.readFileSync(OBF_ASAR);
  const key = deriveKey();
  const iv = crypto.randomBytes(12);
  const cipher = crypto.createCipheriv("aes-256-gcm", key, iv);
  const ciphertext = Buffer.concat([cipher.update(plainAsar), cipher.final()]);
  const tag = cipher.getAuthTag();
  // Container: MAGIC(9) | IV(12) | TAG(16) | CIPHERTEXT
  const container = Buffer.concat([MAGIC, iv, tag, ciphertext]);
  fs.writeFileSync(ENC_OUT, container);

  console.log("");
  console.log("done.");
  console.log("  original.asar      bytes=%d  sha256=%s", fs.statSync(ORIGINAL_ASAR).size, sha256(fs.readFileSync(ORIGINAL_ASAR)));
  console.log("  app-obfuscated.asar bytes=%d  sha256=%s", fs.statSync(OBF_ASAR).size, sha256(fs.readFileSync(OBF_ASAR)));
  console.log("  app.asar.enc       bytes=%d  sha256=%s", fs.statSync(ENC_OUT).size, sha256(container));
}

// Export options so verify.js can prove these exact settings preserve semantics.
module.exports = { OBF_OPTIONS };

if (require.main === module) {
  main().catch((e) => {
    console.error("harden failed:", e);
    process.exit(1);
  });
}
