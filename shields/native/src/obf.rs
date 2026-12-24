//! Compile-time string encryption and a split, opaque-predicate comparison.
//!
//! This module is only compiled into the HARDENED build (`--features harden`).
//! It has no dependencies: the encryption is a hand-rolled rolling-XOR done in a
//! `const` block, so the plaintext never reaches the final binary's read-only
//! data — only the ciphertext and the key do. The plaintext is reconstructed on
//! the stack at the point of use and dropped afterwards.
//!
//! Honest scope: a rolling XOR with an embedded key is defeated by anyone who
//! reads the key out of the binary and XORs it back, and the decrypted value is
//! plainly visible to a debugger that breaks after `reveal()` runs. The goal is
//! to beat a `strings` scan and a casual disassembly, nothing stronger.

/// Rolling key. Not secret from a determined reverse engineer — see the note above.
pub const KEY: [u8; 16] = [
    0x5a, 0x3c, 0xe7, 0x11, 0x9b, 0x42, 0xd8, 0x6f, 0x20, 0xa4, 0x7c, 0x03, 0xf1, 0x58, 0x8e, 0x2d,
];

/// Decrypt a ciphertext buffer back to a `String` at runtime.
#[inline(never)]
pub fn reveal(cipher: &[u8]) -> String {
    let mut out = Vec::with_capacity(cipher.len());
    let mut i = 0usize;
    while i < cipher.len() {
        out.push(cipher[i] ^ KEY[i % KEY.len()]);
        i += 1;
    }
    // If a literal was non-UTF8 this would panic; all our literals are UTF-8.
    String::from_utf8(out).expect("obfuscated literal was valid UTF-8")
}

/// Encrypt a string literal at compile time and hand back a runtime `String`.
///
/// The `const CIPHER` array is evaluated by the compiler, so only the encrypted
/// bytes land in the binary. `reveal` runs at execution time.
#[macro_export]
macro_rules! obf {
    ($s:expr) => {{
        const PLAIN: &[u8] = $s.as_bytes();
        const N: usize = PLAIN.len();
        const CIPHER: [u8; N] = {
            let mut out = [0u8; N];
            let mut i = 0usize;
            while i < N {
                out[i] = PLAIN[i] ^ $crate::obf::KEY[i % $crate::obf::KEY.len()];
                i += 1;
            }
            out
        };
        $crate::obf::reveal(&CIPHER)
    }};
}

// ---- Split, opaque-predicate license comparison ----------------------------
//
// The baseline compares with `input == EXPECTED`, which the compiler lowers to a
// length check and a `memcmp`/`cmp`+`je` against a plaintext key sitting in
// rodata. Here the comparison is:
//   * spread across two `#[inline(never)]` functions so there is no single
//     obvious compare site,
//   * folded byte-by-byte into an accumulator (equal only when every byte
//     matches), and
//   * salted with an opaque predicate that always evaluates to 0, so a reader of
//     the disassembly cannot tell by inspection that the added term is a no-op.
// `black_box` stops the optimizer from folding the whole thing back into a
// constant or a plain memcmp.

#[inline(never)]
fn diff_step(acc: u8, a: u8, b: u8, i: usize) -> u8 {
    // Opaque predicate: i*i + i is always even, so (… & 1) is always 0.
    // The optimizer is told not to reason about it via black_box below.
    let noise = (i.wrapping_mul(i).wrapping_add(i) & 1) as u8;
    acc | (a ^ b).wrapping_add(noise)
}

#[inline(never)]
pub fn obf_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut acc = 0u8;
    let mut i = 0usize;
    while i < a.len() {
        acc = std::hint::black_box(diff_step(acc, a[i], b[i], i));
        i += 1;
    }
    // acc stays 0 only if every byte matched.
    std::hint::black_box(acc) == 0
}
