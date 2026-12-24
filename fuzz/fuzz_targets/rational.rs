#![no_main]
//! Exact rational parsing for privacy budgets.

use howunique_core::dp::Rational;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(s) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(r) = Rational::parse(s) else {
        return;
    };
    assert!(r.den != 0, "zero denominator from {s:?}");
    let f = r.as_f64();
    assert!(f.is_finite(), "as_f64 not finite for {s:?}");
    assert!(f > 0.0 || r.is_zero(), "as_f64 is {f} for non-zero {s:?}");
    assert!(!(r.is_zero() && f != 0.0), "zero with non-zero as_f64 for {s:?}");

    let back = Rational::parse(&r.to_string()).expect("Display output must parse");
    assert_eq!(back, r, "round trip changed the value of {s:?}");

    if let Some(sum) = r.checked_add(r) {
        assert!(r.le(sum), "r + r is below r for {s:?}");
        assert_eq!(sum.checked_sub(r), Some(r), "(r + r) - r is not r for {s:?}");
    }
    assert!(r.le(r));
    let zero = r.checked_sub(r).expect("r - r must fit");
    assert!(zero.is_zero(), "r - r is not zero for {s:?}");
});
