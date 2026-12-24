package com.example.licensing;

/**
 * Entry point. Exercises the license logic so the before/after builds can be
 * run on a plain JVM and shown to behave identically.
 */
public final class Main {
    public static void main(String[] args) {
        LicenseManager lm = new LicenseManager("acme-corp");
        // Obtain the correct key from the manager rather than hardcoding the
        // literal here: a literal in this test driver would land in the .dex
        // string pool and pollute the before/after measurement of the component.
        String correct = LicenseManager.getApiKey();
        System.out.println("validate(correct)=" + lm.validateLicense(correct));
        System.out.println("validate(wrong)=" + lm.validateLicense("nope"));
        System.out.println("token=" + lm.activationToken());
    }
}
