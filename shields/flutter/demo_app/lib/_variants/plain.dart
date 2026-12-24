// VARIANT: plain. The secret is a plaintext string constant.
// Used for the BASELINE build and the obfuscation-only build.
// The build script copies this over lib/license_validator.dart.

/// Recognizable class/method names an attacker would grep for.
class LicenseValidator {
  // API-key-shaped literal. Nothing here is a real secret.
  // Dart's --obfuscate renames `LicenseValidator` but leaves this literal
  // in plain bytes (documented behaviour: obfuscation does not encrypt
  // resources). The encrypted variant removes it.
  static const String embeddedApiKey =
      'WKGT-SECRET-9f3c1a7b2d8e4056-DEMOKEY';

  bool verifyPremiumLicense(String token) {
    return token == _deriveExpectedToken();
  }

  String _deriveExpectedToken() {
    return 'premium-${embeddedApiKey.hashCode}';
  }
}
