// VARIANT: encrypted. The secret never appears as a plaintext literal in
// source; it is stored XOR-obscured and reconstructed at runtime.
// Used for the HARDENED (obfuscation + string-encryption) build.
// The build script copies this over lib/license_validator.dart.
//
// Honest limit: XOR with an embedded key is obfuscation, not cryptography.
// A determined attacker who runs the app or reads the decode routine can
// recover the key. The point is only to defeat a plaintext `strings` scan —
// the layer Dart's own --obfuscate does not provide (it does not encrypt
// string literals). See README.
import 'dart:convert';

const List<int> _k = [0x5a, 0x3c, 0x91, 0x27, 0xe8, 0x14, 0x6b, 0xbd];

const List<int> _enc = [
  0x0d, 0x77, 0xd6, 0x73, 0xc5, 0x47, 0x2e, 0xfe, 0x08, 0x79, 0xc5, 0x0a,
  0xd1, 0x72, 0x58, 0xde, 0x6b, 0x5d, 0xa6, 0x45, 0xda, 0x70, 0x53, 0xd8,
  0x6e, 0x0c, 0xa4, 0x11, 0xc5, 0x50, 0x2e, 0xf0, 0x15, 0x77, 0xd4, 0x7e,
];

/// Recognizable class/method names an attacker would grep for.
class LicenseValidator {
  static String get embeddedApiKey {
    final out = List<int>.filled(_enc.length, 0);
    for (var i = 0; i < _enc.length; i++) {
      out[i] = _enc[i] ^ _k[i % _k.length];
    }
    return utf8.decode(out);
  }

  bool verifyPremiumLicense(String token) {
    return token == _deriveExpectedToken();
  }

  String _deriveExpectedToken() {
    return 'premium-${embeddedApiKey.hashCode}';
  }
}
