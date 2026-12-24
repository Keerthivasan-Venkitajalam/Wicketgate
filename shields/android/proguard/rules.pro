# R8 configuration for the DEX shield.
#
# Keep only the real entry point (what an app's manifest/launcher would call).
# Everything reachable from it — LicenseManager, its methods and fields — is
# fair game for renaming to meaningless short identifiers. This is exactly the
# renaming that R8/ProGuard apply to a release Android build.

-keep class com.example.licensing.Main {
    public static void main(java.lang.String[]);
}

# Turn renaming on for everything else and let names be as short as possible.
-repackageclasses ''
-allowaccessmodification
-overloadaggressively

# Keep R8's whole-program OPTIMIZER off. Renaming and shrinking stay on; only
# the optimizer is disabled. This matters: with optimization on, R8 evaluates
# the XOR-decrypt loop at compile time (the array and mask are constants) and
# folds the plaintext secret straight back into the string pool, undoing the
# source-level string encryption. Measured and documented in README.md. A
# production string-encryption pass would run on bytecode after optimization,
# or use a key R8 cannot constant-fold; this demo keeps the two techniques
# cleanly separable instead.
-dontoptimize

# The build writes the rename mapping via --pg-map-output (build.sh). Keep that
# file to de-obfuscate your own stack traces; never ship it inside the app.

# No Android framework here (pure Java demo), so silence library-reference noise.
-dontwarn **
-ignorewarnings
