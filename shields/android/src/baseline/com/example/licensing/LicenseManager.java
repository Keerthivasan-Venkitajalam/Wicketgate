package com.example.licensing;

/**
 * A small, realistic piece of app logic worth protecting: it carries a
 * hardcoded, API-key-shaped secret and checks a license key against it.
 *
 * This is the BASELINE. It is deliberately naive: the key is a plaintext
 * string constant and every name describes what it does. Compile it, dex it,
 * and a decompiler hands the secret and the logic straight back.
 */
public final class LicenseManager {

    /** The embedded secret a developer would not want shipped in the clear. */
    private static final String API_KEY = "sk_live_51H8xQ2eZvKYlo3kTnBq7fXdR";

    private final String licensedTo;

    public LicenseManager(String licensedTo) {
        this.licensedTo = licensedTo;
    }

    /** True when the presented key matches the embedded license key. */
    public boolean validateLicense(String presentedKey) {
        return API_KEY.equals(presentedKey);
    }

    /** Derives a per-user activation token from the embedded key. */
    public String activationToken() {
        int h = 0;
        for (int i = 0; i < licensedTo.length(); i++) {
            h = h * 31 + licensedTo.charAt(i);
        }
        return Integer.toHexString(h ^ API_KEY.hashCode());
    }

    static String getApiKey() {
        return API_KEY;
    }
}
