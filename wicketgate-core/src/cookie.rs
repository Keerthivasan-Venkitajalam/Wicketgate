//! The signed, personal-data-free returning-visitor cookie.
//!
//! The value is `v1.<issued-ms>.<nonce>.<hmac>` where the HMAC is SHA-256 over
//! `v1.<issued-ms>.<nonce>` keyed by the gate's secret, hex-encoded. This is the
//! same scheme as the TS/Python cores, with two deliberate purity choices so the
//! engine stays deterministic and WASM-clean:
//!
//! * the `issued` field is **milliseconds** (the engine's single time unit — the
//!   caller passes the clock in as `now_ms`), and
//! * the `nonce` is a caller-supplied `u64` rather than locally generated
//!   randomness (the core never touches an RNG).
//!
//! Verification is constant time (via [`hmac::Mac::verify_slice`]), so a forged
//! or altered cookie is simply treated as a brand-new stranger. Hex is used
//! instead of base64 to avoid pulling in a non-essential dependency.

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

/// Cookie scheme version, the first dotted field.
const COOKIE_VERSION: &str = "v1";
/// Clock-skew tolerance (ms): a cookie claiming to be issued more than this far
/// in the future is rejected, matching the other cores' `60_000`/`60` check.
const FUTURE_SKEW_MS: i128 = 60_000;

type HmacSha256 = Hmac<Sha256>;

/// Lower-case hex encoding (no dependency needed for 32 bytes).
fn hex_lower(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        // Unwrap is infallible: a nibble is always 0..=15.
        s.push(char::from_digit((b >> 4) as u32, 16).unwrap());
        s.push(char::from_digit((b & 0x0f) as u32, 16).unwrap());
    }
    s
}

/// Decode lower/upper-case hex back to bytes, or `None` if malformed.
fn hex_decode(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len() / 2);
    let mut i = 0;
    while i < b.len() {
        let hi = (b[i] as char).to_digit(16)?;
        let lo = (b[i + 1] as char).to_digit(16)?;
        out.push(((hi << 4) | lo) as u8);
        i += 2;
    }
    Some(out)
}

/// HMAC-SHA256 of `payload` under `secret`, as raw bytes.
fn mac_bytes(secret: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut m = HmacSha256::new_from_slice(secret).expect("HMAC accepts a key of any length");
    m.update(payload);
    m.finalize().into_bytes().to_vec()
}

/// Mint a fresh cookie **value** (the part after `name=`): `v1.<issued>.<nonce>.<hmac>`.
///
/// `now_ms` is stamped as the issue time; `rand_nonce` is the caller-supplied
/// nonce that keeps the core free of its own randomness. The same `secret` must
/// be used for [`verify_cookie`].
///
/// ```
/// use wicketgate_core::{issue_cookie, verify_cookie};
/// let c = issue_cookie(b"secret", 1_000, 42);
/// assert!(verify_cookie(b"secret", &c, 1_000, 60_000));
/// ```
pub fn issue_cookie(secret: &[u8], now_ms: u64, rand_nonce: u64) -> String {
    let payload = format!("{COOKIE_VERSION}.{now_ms}.{rand_nonce}");
    let mac = mac_bytes(secret, payload.as_bytes());
    format!("{payload}.{}", hex_lower(&mac))
}

/// Whether `value` is a cookie this secret minted, still inside its TTL and not
/// implausibly future-dated. Constant-time on the signature. A malformed,
/// forged, tampered, expired, or future cookie all return `false`.
///
/// `now_ms` is the current time and `ttl_ms` the cookie lifetime, both in the
/// engine's millisecond unit.
pub fn verify_cookie(secret: &[u8], value: &str, now_ms: u64, ttl_ms: u64) -> bool {
    let parts: Vec<&str> = value.split('.').collect();
    if parts.len() != 4 {
        return false;
    }
    let (ver, issued_raw, nonce, mac_hex) = (parts[0], parts[1], parts[2], parts[3]);
    if ver != COOKIE_VERSION {
        return false;
    }

    // Recompute and compare the signature in constant time.
    let payload = format!("{ver}.{issued_raw}.{nonce}");
    let Some(provided) = hex_decode(mac_hex) else {
        return false;
    };
    let mut m = HmacSha256::new_from_slice(secret).expect("HMAC accepts a key of any length");
    m.update(payload.as_bytes());
    if m.verify_slice(&provided).is_err() {
        return false;
    }

    // Signature is good; enforce the time window. i128 keeps the subtraction
    // safe for any u64 pair without wrapping.
    let Ok(issued) = issued_raw.parse::<u64>() else {
        return false;
    };
    let now = now_ms as i128;
    let iss = issued as i128;
    if now - iss > ttl_ms as i128 {
        return false; // expired
    }
    if iss - now > FUTURE_SKEW_MS {
        return false; // issued implausibly in the future
    }
    true
}

/// Serialize a `Set-Cookie` header value for a freshly minted cookie. `Path=/`,
/// `HttpOnly` and `SameSite=Lax` match the other cores; `Max-Age` is derived
/// from the TTL. (`Secure` is intentionally omitted so it works on plain-HTTP
/// localhost; an HTTPS adapter can append it.)
pub(crate) fn serialize_cookie(name: &str, value: &str, ttl_ms: u64) -> String {
    let max_age = ttl_ms / 1000;
    format!("{name}={value}; Path=/; HttpOnly; SameSite=Lax; Max-Age={max_age}")
}

/// Pull the named cookie's value out of a raw `Cookie:` header, or `None`.
pub(crate) fn read_cookie(header: &str, name: &str) -> Option<String> {
    for pair in header.split(';') {
        if let Some(eq) = pair.find('=') {
            let n = pair[..eq].trim();
            if n == name {
                return Some(pair[eq + 1..].trim().to_string());
            }
        }
    }
    None
}
