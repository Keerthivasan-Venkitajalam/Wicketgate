// demo-app/src/renderer.js
// Renderer logic. Another readable-source file so the ASAR has more than one entry.
const SECRET_FEATURE_GREETING = "Welcome to Demo App Pro Edition";

async function onCheck() {
  const key = document.getElementById("key").value;
  const result = await window.demoApi.checkLicense(key);
  const out = document.getElementById("out");
  if (result.valid) {
    out.textContent = SECRET_FEATURE_GREETING + " — features: " + Object.keys(result.features).join(", ");
  } else {
    out.textContent = "Invalid license key.";
  }
}

document.addEventListener("DOMContentLoaded", () => {
  document.getElementById("check").addEventListener("click", onCheck);
});
