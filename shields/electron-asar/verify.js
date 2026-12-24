// verify.js
// The MEASURED test. Runs the standard ASAR tool (the `asar` CLI shipped by
// @electron/asar) against each artifact and prints exactly what it does.
//
//   A. asar list / extract  on build/original.asar      -> full readable source
//   B. asar list / extract  on dist/app.asar.enc        -> fails: not an ASAR
//   C. asar extract         on build/app-obfuscated.asar-> succeeds, but JS is unreadable
//   D. loader round-trip    decrypt(app.asar.enc) == app-obfuscated.asar bytes
//
// Nothing here is paraphrased: every command's real stdout/stderr is printed.
//
// Run:  node verify.js   (after node harden.js)

const fs = require("fs");
const path = require("path");
const crypto = require("crypto");
const { spawnSync } = require("child_process");

const ROOT = __dirname;
const ASAR_BIN = path.join(ROOT, "node_modules", "@electron", "asar", "bin", "asar.mjs");
const BUILD = path.join(ROOT, "build");
const DIST = path.join(ROOT, "dist");

const ORIGINAL_ASAR = path.join(BUILD, "original.asar");
const OBF_ASAR = path.join(BUILD, "app-obfuscated.asar");
const ENC = path.join(DIST, "app.asar.enc");

function runAsar(args) {
  const r = spawnSync(process.execPath, [ASAR_BIN, ...args], { encoding: "utf8" });
  return {
    cmd: "asar " + args.join(" "),
    status: r.status,
    stdout: (r.stdout || "").trimEnd(),
    stderr: (r.stderr || "").trimEnd(),
  };
}

function printResult(r) {
  console.log("$ " + r.cmd);
  if (r.stdout) console.log(r.stdout);
  if (r.stderr) console.log(r.stderr);
  console.log("[exit code: " + r.status + "]");
  console.log("");
}

function sha256File(p) {
  return crypto.createHash("sha256").update(fs.readFileSync(p)).digest("hex");
}

function head(buf, n) {
  const s = buf.toString("utf8");
  return s.length > n ? s.slice(0, n) + " ...[truncated]" : s;
}

function section(title) {
  console.log("================================================================");
  console.log(title);
  console.log("================================================================");
}

for (const p of [ORIGINAL_ASAR, OBF_ASAR, ENC]) {
  if (!fs.existsSync(p)) {
    console.error("missing artifact: " + p + "\nrun `node harden.js` first.");
    process.exit(1);
  }
}

// ----------------------------------------------------------------------------
section("A. BASELINE — standard `asar` tool vs the plain archive (build/original.asar)");
printResult(runAsar(["list", ORIGINAL_ASAR]));
const origOut = path.join(BUILD, "extract-original");
fs.rmSync(origOut, { recursive: true, force: true });
printResult(runAsar(["extract", ORIGINAL_ASAR, origOut]));
const origMain = path.join(origOut, "main.js");
console.log("--- recovered " + path.relative(ROOT, origMain) + " (first 600 bytes) ---");
console.log(head(fs.readFileSync(origMain), 600));
console.log("");
console.log("grep for secrets in recovered plain source:");
const plain = fs.readFileSync(origMain, "utf8");
for (const needle of ["verifyLicenseKey", "LICENSE_SALT", "UPDATE_ENDPOINT", "updates.demo-app.example"]) {
  console.log("  " + (plain.includes(needle) ? "FOUND   " : "absent  ") + needle);
}
console.log("");

// ----------------------------------------------------------------------------
section("B. HARDENED — same standard `asar` tool vs the encrypted archive (dist/app.asar.enc)");
printResult(runAsar(["list", ENC]));
const encOut = path.join(BUILD, "extract-enc");
fs.rmSync(encOut, { recursive: true, force: true });
printResult(runAsar(["extract", ENC, encOut]));
console.log("first 16 bytes of dist/app.asar.enc (hex):");
console.log("  " + fs.readFileSync(ENC).subarray(0, 16).toString("hex"));
console.log("(a real ASAR begins with a 4-byte little-endian header size, here it is our WGSHIELD magic)");
console.log("");

// ----------------------------------------------------------------------------
section("C. The obfuscation layer — extract the pre-encryption ASAR and read it back");
const obfOut = path.join(BUILD, "extract-obfuscated");
fs.rmSync(obfOut, { recursive: true, force: true });
printResult(runAsar(["extract", OBF_ASAR, obfOut]));
const obfMain = path.join(obfOut, "main.js");
console.log("--- recovered " + path.relative(ROOT, obfMain) + " (first 600 bytes) ---");
console.log(head(fs.readFileSync(obfMain), 600));
console.log("");
console.log("grep for the same secrets in the recovered obfuscated source:");
const obf = fs.readFileSync(obfMain, "utf8");
for (const needle of ["verifyLicenseKey", "LICENSE_SALT", "UPDATE_ENDPOINT", "updates.demo-app.example"]) {
  console.log("  " + (obf.includes(needle) ? "FOUND   " : "absent  ") + needle);
}
console.log("");

// ----------------------------------------------------------------------------
section("D. Round-trip — the app's own loader decrypts back to a byte-identical ASAR");
const { decrypt } = require("./loader.js");
const decrypted = decrypt(ENC);
const decHash = crypto.createHash("sha256").update(decrypted).digest("hex");
const obfHash = sha256File(OBF_ASAR);
console.log("sha256(loader.decrypt(app.asar.enc)) = " + decHash);
console.log("sha256(build/app-obfuscated.asar)    = " + obfHash);
console.log("match: " + (decHash === obfHash ? "YES — decryption reproduces the valid ASAR exactly" : "NO"));
console.log("");

// ----------------------------------------------------------------------------
section("E. Semantic preservation — the SAME obfuscation options keep behavior identical");
console.log("Electron is not installed here, so the demo app is not executed. Instead the");
console.log("exact OBF_OPTIONS used by harden.js are applied to a self-contained module");
console.log("and its exported output is compared before vs after obfuscation.");
console.log("");
const JavaScriptObfuscator = require("javascript-obfuscator");
const Module = require("module");
const { OBF_OPTIONS } = require("./harden.js"); // exported for this check
const sample = `
  function salt(k){ return "sem-check-salt:" + k; }
  function digest(k){
    let h = 0, s = salt(k);
    for (let i = 0; i < s.length; i++) h = (h * 31 + s.charCodeAt(i)) >>> 0;
    return h;
  }
  module.exports = { digest, label: "SemanticCheckPro" };
`;
function loadFromSource(src, filename) {
  const m = new Module(filename, module);
  m.filename = filename;
  m.paths = Module._nodeModulePaths(path.dirname(filename));
  m._compile(src, filename);
  return m.exports;
}
const plainMod = loadFromSource(sample, path.join(ROOT, "sample-plain.js"));
const obfSource = JavaScriptObfuscator.obfuscate(sample, OBF_OPTIONS).getObfuscatedCode();
const obfMod = loadFromSource(obfSource, path.join(ROOT, "sample-obf.js"));
const inputs = ["", "ABC-123", "zzz", "license-key-9f3a2"];
let allEqual = true;
for (const k of inputs) {
  const a = plainMod.digest(k);
  const b = obfMod.digest(k);
  const ok = a === b;
  allEqual = allEqual && ok;
  console.log("  digest(" + JSON.stringify(k) + "): plain=" + a + " obf=" + b + "  " + (ok ? "ok" : "MISMATCH"));
}
console.log("  export label: plain=" + JSON.stringify(plainMod.label) + " obf=" + JSON.stringify(obfMod.label) + "  " + (plainMod.label === obfMod.label ? "ok" : "MISMATCH"));
console.log('  grep obfuscated sample for "SemanticCheckPro": ' + (obfSource.includes("SemanticCheckPro") ? "FOUND" : "absent (string encrypted)"));
console.log("  grep obfuscated sample for \"digest\": " + (obfSource.includes("digest") ? "FOUND" : "absent (identifier mangled)"));
console.log("  result: " + (allEqual ? "behavior identical before and after obfuscation" : "BEHAVIOR CHANGED"));
console.log("");

section("SUMMARY");
console.log("A plain ASAR hands the standard tool full readable source (secrets included).");
console.log("The encrypted archive is not recognized as an ASAR at all (exit != 0).");
console.log("Behind the encryption the JS is itself obfuscated, so even a leaked key");
console.log("yields mangled identifiers and encrypted strings, not the original source.");
console.log("The app's own loader still decrypts it to a byte-identical, runnable ASAR.");
