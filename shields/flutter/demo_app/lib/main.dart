import 'package:flutter/material.dart';

import 'license_validator.dart';

void main() {
  runApp(const MainApp());
}

class MainApp extends StatelessWidget {
  const MainApp({super.key});

  @override
  Widget build(BuildContext context) {
    // Reference the protected logic so the AOT compiler does not tree-shake it.
    final validator = LicenseValidator();
    final ok = validator.verifyPremiumLicense('demo-token');
    return MaterialApp(
      home: Scaffold(
        body: Center(
          child: Text('license check: ${ok ? "valid" : "invalid"}'),
        ),
      ),
    );
  }
}
