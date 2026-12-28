//! The two pieces of arithmetic `core` does not have.

#[cfg(feature = "std")]
pub fn sqrt(x: f64) -> f64 {
    x.sqrt()
}

#[cfg(all(not(feature = "std"), feature = "libm"))]
pub fn sqrt(x: f64) -> f64 {
    libm::sqrt(x)
}

#[cfg(not(any(feature = "std", feature = "libm")))]
compile_error!("wicketgate-core needs the `std` feature, or `libm` where there is no std");

/// The next whole number up, for numbers from 0 to `u32::MAX`.
pub fn ceil(x: f64) -> u32 {
    let whole = x as u32;
    whole.saturating_add(u32::from(f64::from(whole) < x))
}

#[cfg(test)]
mod tests {
    #[test]
    fn rounds_up_like_everybody_else() {
        for x in [0.0, 0.2, 1.0, 1.000_000_1, 1.5, 7.999, 59.5, 60.0, 4_294_967_294.5, 1e12, f64::INFINITY, f64::NAN] {
            assert_eq!(super::ceil(x), x.ceil() as u32, "{x}");
        }
    }
}
