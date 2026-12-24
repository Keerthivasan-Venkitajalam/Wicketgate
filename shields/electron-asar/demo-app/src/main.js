// demo-app/src/main.js
// Main process of the demo Electron app. This is the kind of source a developer
// does NOT want handed back verbatim by `asar extract`. It contains a named
// business function, a hard-coded-looking endpoint and a license-check routine
// with a recognizable marker string, so the before/after contrast is obvious.

const { app, BrowserWindow, ipcMain } = require("electron");
const path = require("path");
const crypto = require("crypto");

const LICENSE_SALT = "wicketgate-demo-license-salt-7f3a";
const UPDATE_ENDPOINT = "https://updates.demo-app.example/v1/manifest.json";

function verifyLicenseKey(key) {
  // Deliberately simple: the point is that the ALGORITHM is readable in cleartext
  // source today, and should not be after hardening.
  const digest = crypto
    .createHash("sha256")
    .update(LICENSE_SALT + ":" + key)
    .digest("hex");
  return digest.startsWith("0000");
}

function computeProFeatureFlags(licenseValid) {
  return {
    exportPdf: licenseValid,
    cloudSync: licenseValid,
    prioritySupport: licenseValid,
    watermarkFree: licenseValid,
  };
}

function createWindow() {
  const win = new BrowserWindow({
    width: 900,
    height: 600,
    webPreferences: {
      preload: path.join(__dirname, "preload.js"),
      contextIsolation: true,
    },
  });
  win.loadFile(path.join(__dirname, "index.html"));
}

ipcMain.handle("license:check", (_event, key) => {
  const valid = verifyLicenseKey(key);
  return { valid, features: computeProFeatureFlags(valid), endpoint: UPDATE_ENDPOINT };
});

app.whenReady().then(() => {
  createWindow();
  app.on("activate", () => {
    if (BrowserWindow.getAllWindows().length === 0) createWindow();
  });
});

app.on("window-all-closed", () => {
  if (process.platform !== "darwin") app.quit();
});

module.exports = { verifyLicenseKey, computeProFeatureFlags };
