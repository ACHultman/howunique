#![no_main]
//! Single-value parsers and the whole-cell pattern classifier.

use howunique_core::detect::classify_value;
use howunique_core::infer::{
    civil_from_days, days_from_civil, parse_date, parse_datetime, parse_float, parse_int,
};
use libfuzzer_sys::fuzz_target;

fn two(v: &[u8]) -> i64 {
    i64::from(v[0] - b'0') * 10 + i64::from(v[1] - b'0')
}

fuzz_target!(|data: &[u8]| {
    let _ = parse_int(data);
    if let Some(x) = parse_float(data) {
        assert!(!x.is_nan(), "parse_float returned NaN");
    }
    let _ = classify_value(data);

    if let Some(days) = parse_date(data) {
        // parse_date only accepts YYYY?MM?DD with ASCII digits.
        let y = two(&data[0..2]) * 100 + two(&data[2..4]);
        let m = two(&data[5..7]);
        let d = two(&data[8..10]);
        assert_eq!(days_from_civil(y, m, d), days, "parse_date disagrees with days_from_civil");
        assert_eq!(civil_from_days(days), (y, m, d), "civil_from_days does not invert");
    }
    if let Some((ms, _precision)) = parse_datetime(data) {
        // The date part must agree with parse_date on the first ten bytes.
        let days = parse_date(&data[..10]).expect("datetime parsed but its date did not");
        // Seconds may be 60 (a leap second), so 23:59:60 lands on the first
        // second of the next day. Nothing may land further out than that.
        let offset = ms - days * 86_400_000;
        assert!(
            (0..86_401_000).contains(&offset),
            "datetime is {offset} ms from the start of its own date"
        );
    }

    // The civil-date pair must invert on arbitrary day numbers too.
    if data.len() >= 4 {
        let z = i64::from(i32::from_le_bytes([data[0], data[1], data[2], data[3]]));
        let (y, m, d) = civil_from_days(z);
        assert!((1..=12).contains(&m) && (1..=31).contains(&d), "bad civil date {y}-{m}-{d}");
        assert_eq!(days_from_civil(y, m, d), z, "days_from_civil does not invert");
    }
});
