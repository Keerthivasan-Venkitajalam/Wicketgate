//! Demo target for the native-binary shield.
//!
//! One source file, two builds, selected by the `harden` feature:
//!
//!   cargo build --release                      -> BASELINE  (secrets in plain text)
//!   cargo build --release --features harden    -> HARDENED  (encrypted + split compare)
//!
//! It holds three things a reverse engineer would want:
//!   1. a hardcoded API-key-shaped secret,
//!   2. a license check with a flippable valid/invalid branch, and
//!   3. a plain banner string.
//!
//! The point is NOT the program's behaviour (it just prints), it is what the
//! compiled `.exe` leaks to `strings` and a disassembler. See README.md.

#[cfg(feature = "harden")]
#[macro_use]
mod obf;

// --------------------------------------------------------------------------
// BASELINE: everything in the clear.
// --------------------------------------------------------------------------
#[cfg(not(feature = "harden"))]
mod secrets {
    pub const API_KEY: &str = "sk_live_wgate_7h3R34lK3yN3v3rSh1pTh1s_4b9c2d";
    pub const EXPECTED_LICENSE: &str = "WKGT-2026-PRO-9F3C-ADA7";
    pub const BANNER: &str = "Wicketgate native shield demo (baseline build)";

    pub fn check_license(input: &str) -> bool {
        // Lowers to a length check + memcmp/cmp against the plaintext key.
        input == EXPECTED_LICENSE
    }

    pub fn api_key() -> String {
        API_KEY.to_string()
    }
    pub fn banner() -> String {
        BANNER.to_string()
    }
    pub fn valid_msg() -> &'static str {
        "License valid - unlocking pro features."
    }
    pub fn invalid_msg() -> &'static str {
        "License INVALID - access denied."
    }
}

// --------------------------------------------------------------------------
// HARDENED: strings encrypted at compile time, compare split + obfuscated.
// --------------------------------------------------------------------------
#[cfg(feature = "harden")]
mod secrets {
    pub fn api_key() -> String {
        obf!("sk_live_wgate_7h3R34lK3yN3v3rSh1pTh1s_4b9c2d")
    }
    pub fn banner() -> String {
        obf!("Wicketgate native shield demo (hardened build)")
    }

    pub fn check_license(input: &str) -> bool {
        let expected = obf!("WKGT-2026-PRO-9F3C-ADA7");
        crate::obf::obf_eq(input.as_bytes(), expected.as_bytes())
    }

    // Returned as owned Strings so the plaintext is built on the stack at use.
    pub fn valid_msg() -> String {
        obf!("License valid - unlocking pro features.")
    }
    pub fn invalid_msg() -> String {
        obf!("License INVALID - access denied.")
    }
}

fn main() {
    let key = std::env::args().nth(1).unwrap_or_default();

    println!("{}", secrets::banner());
    // Deliberately exercise the secret so the optimizer cannot discard it.
    let api = secrets::api_key();
    println!("api key ends with ...{}", &api[api.len().saturating_sub(4)..]);

    if secrets::check_license(&key) {
        println!("{}", secrets::valid_msg());
        std::process::exit(0);
    } else {
        println!("{}", secrets::invalid_msg());
        std::process::exit(1);
    }
}
