# Reproducible pipeline: build BASELINE, build HARDENED (obfuscate only),
# build HARDENED+ENCRYPTED, and scan each compiled Dart AOT snapshot (app.so).
#
# Run from this directory:  pwsh -File .\build_and_scan.ps1
# Requires Flutter on PATH and a working `flutter build windows`.

$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
$app = Join-Path $root "demo_app"
$out = Join-Path $root "artifacts"
$sym = Join-Path $root "debug-info"   # keep this SECRET; it de-obfuscates stacks
New-Item -ItemType Directory -Force $out | Out-Null
New-Item -ItemType Directory -Force $sym | Out-Null

# app.so is the compiled Dart AOT snapshot inside a Windows release build.
$so = Join-Path $app "build\windows\x64\runner\Release\data\app.so"

function Build-Variant($variantFile, $label, $obfuscate) {
  Copy-Item (Join-Path $app "lib\_variants\$variantFile") (Join-Path $app "lib\license_validator.dart") -Force
  Push-Location $app
  flutter clean | Out-Null
  if ($obfuscate) {
    flutter build windows --release --obfuscate --split-debug-info="$sym\$label"
  } else {
    flutter build windows --release
  }
  Pop-Location
  Copy-Item $so (Join-Path $out "app.$label.so") -Force
  Write-Host "== scan: $label =="
  python -I (Join-Path $root "scan.py") (Join-Path $out "app.$label.so")
  Write-Host ""
}

Build-Variant "plain.dart"     "baseline"            $false
Build-Variant "plain.dart"     "obfuscated"          $true
Build-Variant "encrypted.dart" "obfuscated-encrypted" $true

# restore default active variant
Copy-Item (Join-Path $app "lib\_variants\plain.dart") (Join-Path $app "lib\license_validator.dart") -Force
Write-Host "done. snapshots in $out ; secret symbol maps in $sym (do not ship)"
