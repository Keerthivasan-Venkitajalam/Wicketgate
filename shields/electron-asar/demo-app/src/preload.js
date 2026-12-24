// demo-app/src/preload.js
// Bridges a tiny, named API into the renderer. Readable source today.
const { contextBridge, ipcRenderer } = require("electron");

contextBridge.exposeInMainWorld("demoApi", {
  checkLicense: (key) => ipcRenderer.invoke("license:check", key),
});
