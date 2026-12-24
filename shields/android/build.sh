#!/usr/bin/env bash
# Reproducible build + measurement for the Android DEX shield.
#
# Produces two .dex artifacts from the same component:
#   build/baseline/classes.dex   - plaintext secret, readable names
#   build/hardened/classes.dex   - string-encrypted secret, R8-renamed names
# then runs both on a JVM (proving identical behaviour) and inspects both
# .dex files with dexdump + a raw string scan (the before/after evidence).
#
# Requires: OpenJDK 17, Android SDK build-tools + cmdline-tools. Override the
# SDK location with ANDROID_SDK if yours differs.
set -euo pipefail
cd "$(dirname "$0")"

SDK="${ANDROID_SDK:-C:/Users/keert/AppData/Local/Android/Sdk}"
BT="$SDK/build-tools/34.0.0"
ANDROID_JAR="$SDK/platforms/android-34/android.jar"
R8_JAR="$SDK/cmdline-tools/latest/lib/r8.jar"
DEXDUMP="$BT/dexdump.exe"
D8="$BT/d8.bat"

# baksmali (DEX disassembler) + its runtime dependencies, all shipped in the SDK.
EXT="$SDK/cmdline-tools/latest/lib/external"
BAKSMALI_CP="$EXT/com/android/tools/smali/smali-baksmali/3.0.3/smali-baksmali-3.0.3.jar;$EXT/com/android/tools/smali/smali-dexlib2/3.0.3/smali-dexlib2-3.0.3.jar;$EXT/com/android/tools/smali/smali-util/3.0.3/smali-util-3.0.3.jar;$EXT/com/google/guava/guava/32.0.1-jre/guava-32.0.1-jre.jar;$EXT/com/beust/jcommander/1.78/jcommander-1.78.jar"
baksmali() { java -cp "$BAKSMALI_CP" com.android.tools.smali.baksmali.Main "$@"; }

OUT=build
rm -rf "$OUT"
mkdir -p "$OUT/baseline" "$OUT/hardened" "$OUT/evidence"

echo "== 0. regenerate + verify string-encryption array =="
python gen_hardened.py

echo "== 1. compile sources (javac $(javac -version 2>&1)) =="
# Baseline: its own LicenseManager + Main.
javac -d "$OUT/baseline/classes" $(find src/baseline -name '*.java')
# Hardened: the hardened LicenseManager plus the SAME shared Main entry point.
javac -d "$OUT/hardened/classes" \
    src/hardened/com/example/licensing/LicenseManager.java \
    src/baseline/com/example/licensing/Main.java

echo "== 2. jar the class files (R8 program input) =="
( cd "$OUT/baseline/classes" && jar cf ../program.jar . )
( cd "$OUT/hardened/classes" && jar cf ../program.jar . )

echo "== 3. BASELINE -> dex (d8, no hardening) =="
"$D8" --release --lib "$ANDROID_JAR" --output "$OUT/baseline" \
    $(find "$OUT/baseline/classes" -name '*.class')

echo "== 4. HARDENED -> dex (R8: rename + shrink, over encrypted source) =="
java -cp "$R8_JAR" com.android.tools.r8.R8 \
    --release \
    --lib "$ANDROID_JAR" \
    --pg-conf proguard/rules.pro \
    --pg-map-output "$OUT/hardened/mapping.txt" \
    --output "$OUT/hardened" \
    "$OUT/hardened/program.jar"

echo "== 5. behaviour check: run both on the JVM =="
java -cp "$OUT/baseline/classes" com.example.licensing.Main | tee "$OUT/evidence/run-baseline.txt"
java -cp "$OUT/hardened/classes" com.example.licensing.Main | tee "$OUT/evidence/run-hardened.txt"
if diff -q "$OUT/evidence/run-baseline.txt" "$OUT/evidence/run-hardened.txt" >/dev/null; then
    echo "BEHAVIOUR: identical"
else
    echo "BEHAVIOUR: DIFFERENT (hardening changed output!)"; exit 1
fi

echo "== 6. inspect BASELINE dex =="
"$DEXDUMP" "$OUT/baseline/classes.dex" > "$OUT/evidence/dexdump-baseline.txt"
echo "== 7. inspect HARDENED dex =="
"$DEXDUMP" "$OUT/hardened/classes.dex" > "$OUT/evidence/dexdump-hardened.txt"

SECRET='sk_live_51H8xQ2eZvKYlo3kTnBq7fXdR'
echo "== 8. raw string scan for the plaintext secret =="
{
  echo "--- baseline/classes.dex ---"
  if grep -a -c "$SECRET" "$OUT/baseline/classes.dex" >/dev/null; then
      echo "FOUND plaintext secret:"; grep -a -o "$SECRET" "$OUT/baseline/classes.dex" | head -1
  else echo "not found"; fi
  echo "--- hardened/classes.dex ---"
  if grep -a -c "$SECRET" "$OUT/hardened/classes.dex" >/dev/null; then
      echo "FOUND plaintext secret (hardening FAILED):"; grep -a -o "$SECRET" "$OUT/hardened/classes.dex" | head -1
  else echo "not found (good)"; fi
} | tee "$OUT/evidence/secret-scan.txt"

echo "== 9. disassemble both dex to smali (decompiler-grade view) =="
rm -rf "$OUT/evidence/smali-baseline" "$OUT/evidence/smali-hardened"
baksmali disassemble "$OUT/baseline/classes.dex" -o "$OUT/evidence/smali-baseline"
baksmali disassemble "$OUT/hardened/classes.dex" -o "$OUT/evidence/smali-hardened"
echo "baseline smali files:"; find "$OUT/evidence/smali-baseline" -name '*.smali'
echo "hardened smali files:"; find "$OUT/evidence/smali-hardened" -name '*.smali'

echo "== 10. string-pool size (dexdump header) =="
{
  echo -n "baseline string_ids_size: "; "$DEXDUMP" -f "$OUT/baseline/classes.dex" | grep string_ids_size | head -1
  echo -n "hardened string_ids_size: "; "$DEXDUMP" -f "$OUT/hardened/classes.dex" | grep string_ids_size | head -1
} | tee "$OUT/evidence/string-counts.txt"

echo
echo "Done. Artifacts in $OUT/, evidence in $OUT/evidence/."
