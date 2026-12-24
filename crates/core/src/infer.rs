//! Type inference over the distinct values of a column.
//!
//! Deliberately strict. A value with a leading zero ("02139") is text, not a
//! number, because postcodes and identifiers must keep their digits. Dates are
//! recognised in ISO 8601 form only; anything else stays text and is left to
//! the pattern detectors.

use crate::table::{ColData, Column, Dictionary, WideKind, NULL_WIDE};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ColType {
    Empty,
    Bool,
    Int,
    Float,
    Date,
    DateTime,
    Text,
}

impl ColType {
    pub fn label(self) -> &'static str {
        match self {
            ColType::Empty => "empty",
            ColType::Bool => "boolean",
            ColType::Int => "integer",
            ColType::Float => "decimal",
            ColType::Date => "date",
            ColType::DateTime => "timestamp",
            ColType::Text => "text",
        }
    }
}

/// Finest clock resolution seen in a timestamp column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TimePrecision {
    Hour,
    Minute,
    Second,
    Subsecond,
}

#[derive(Debug, Clone, Copy)]
pub struct Inference {
    pub ty: ColType,
    /// Numeric range of the parsed values (ints, floats, days or milliseconds).
    pub min: f64,
    pub max: f64,
    pub time_precision: Option<TimePrecision>,
    /// Most digits after the decimal point in a decimal column.
    pub max_decimals: u8,
}

pub fn parse_int(v: &[u8]) -> Option<i64> {
    let (neg, digits) = match v {
        [b'-', rest @ ..] => (true, rest),
        [b'+', rest @ ..] => (false, rest),
        _ => (false, v),
    };
    if digits.is_empty() || digits.len() > 18 {
        return None;
    }
    if digits.len() > 1 && digits[0] == b'0' {
        return None;
    }
    let mut n: i64 = 0;
    for &d in digits {
        if !d.is_ascii_digit() {
            return None;
        }
        n = n * 10 + i64::from(d - b'0');
    }
    Some(if neg { -n } else { n })
}

/// Digits after the decimal point, if `v` is a plain decimal.
fn decimals(v: &[u8]) -> u8 {
    let mantissa = v
        .iter()
        .position(|&b| b == b'e' || b == b'E')
        .map_or(v, |p| &v[..p]);
    mantissa
        .iter()
        .position(|&b| b == b'.')
        .map_or(0, |p| (mantissa.len() - p - 1).min(255) as u8)
}

pub fn parse_float(v: &[u8]) -> Option<f64> {
    let body = match v {
        [b'-' | b'+', rest @ ..] => rest,
        _ => v,
    };
    if body.is_empty() || body.len() > 40 {
        return None;
    }
    let mut seen_digit = false;
    let mut seen_dot = false;
    let mut seen_exp = false;
    let mut int_digits = 0usize;
    let mut i = 0;
    while i < body.len() {
        let b = body[i];
        match b {
            b'0'..=b'9' => {
                seen_digit = true;
                if !seen_dot && !seen_exp {
                    int_digits += 1;
                }
            }
            b'.' if !seen_dot && !seen_exp => seen_dot = true,
            b'e' | b'E' if seen_digit && !seen_exp => {
                seen_exp = true;
                if matches!(body.get(i + 1), Some(b'-' | b'+')) {
                    i += 1;
                }
                if !matches!(body.get(i + 1), Some(b'0'..=b'9')) {
                    return None;
                }
            }
            _ => return None,
        }
        i += 1;
    }
    if !seen_digit {
        return None;
    }
    if int_digits > 1 && body[0] == b'0' {
        return None;
    }
    let s = std::str::from_utf8(v).ok()?;
    let f: f64 = s.parse().ok()?;
    f.is_finite().then_some(f)
}

fn digits(v: &[u8]) -> Option<i64> {
    if v.is_empty() {
        return None;
    }
    let mut n = 0i64;
    for &d in v {
        if !d.is_ascii_digit() {
            return None;
        }
        n = n * 10 + i64::from(d - b'0');
    }
    Some(n)
}

/// Days since 1970-01-01 for a proleptic Gregorian date.
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`].
pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 {
                29
            } else {
                28
            }
        }
    }
}

/// `YYYY-MM-DD` or `YYYY/MM/DD` to days since the epoch.
pub fn parse_date(v: &[u8]) -> Option<i64> {
    if v.len() != 10 {
        return None;
    }
    let sep = v[4];
    if (sep != b'-' && sep != b'/') || v[7] != sep {
        return None;
    }
    let y = digits(&v[0..4])?;
    let m = digits(&v[5..7])?;
    let d = digits(&v[8..10])?;
    if !(1..=12).contains(&m) || d < 1 || d > days_in_month(y, m) {
        return None;
    }
    Some(days_from_civil(y, m, d))
}

/// ISO 8601 timestamp to milliseconds since the epoch, wall clock as written.
/// A trailing `Z` or UTC offset is accepted and ignored.
pub fn parse_datetime(v: &[u8]) -> Option<(i64, TimePrecision)> {
    if v.len() < 13 {
        return None;
    }
    let days = parse_date(&v[..10])?;
    if v[10] != b'T' && v[10] != b' ' {
        return None;
    }
    let mut rest = &v[11..];
    // Strip the zone designator.
    if let [head @ .., b'Z' | b'z'] = rest {
        rest = head;
    } else if let Some(p) = rest.iter().rposition(|&b| b == b'+' || b == b'-') {
        let zone = &rest[p + 1..];
        let ok = match zone.len() {
            2 => digits(zone).is_some(),
            4 => digits(zone).is_some(),
            5 => zone[2] == b':' && digits(&zone[..2]).is_some() && digits(&zone[3..]).is_some(),
            _ => false,
        };
        if !ok {
            return None;
        }
        rest = &rest[..p];
    }
    if rest.len() < 2 {
        return None;
    }
    let h = digits(&rest[..2])?;
    let mut precision = TimePrecision::Hour;
    let (mut mi, mut s, mut ms) = (0i64, 0i64, 0i64);
    if rest.len() > 2 {
        if rest.len() < 5 || rest[2] != b':' {
            return None;
        }
        mi = digits(&rest[3..5])?;
        precision = TimePrecision::Minute;
        if rest.len() > 5 {
            if rest.len() < 8 || rest[5] != b':' {
                return None;
            }
            s = digits(&rest[6..8])?;
            precision = TimePrecision::Second;
            if rest.len() > 8 {
                if rest[8] != b'.' && rest[8] != b',' {
                    return None;
                }
                let frac = &rest[9..];
                if frac.is_empty() || frac.len() > 9 {
                    return None;
                }
                let n = digits(frac)?;
                // Scale to milliseconds.
                let mut scaled = n;
                let mut len = frac.len();
                while len < 3 {
                    scaled *= 10;
                    len += 1;
                }
                while len > 3 {
                    scaled /= 10;
                    len -= 1;
                }
                ms = scaled;
                precision = TimePrecision::Subsecond;
            }
        }
    }
    // A leap second is written 23:59:60 and nowhere else. It lands on the
    // first instant of the next day, as POSIX time has it.
    if h > 23 || mi > 59 || s > 60 || (s == 60 && !(h == 23 && mi == 59)) {
        return None;
    }
    Some((
        days * 86_400_000 + h * 3_600_000 + mi * 60_000 + s * 1000 + ms,
        precision,
    ))
}

fn is_bool(v: &[u8]) -> bool {
    matches!(
        v.to_ascii_lowercase().as_slice(),
        b"true" | b"false" | b"yes" | b"no" | b"y" | b"n" | b"t" | b"f"
    )
}

/// Infer the type that every distinct non-missing value satisfies.
pub fn infer_dictionary(dict: &Dictionary) -> Inference {
    let mut all_bool = true;
    let mut all_int = true;
    let mut all_float = true;
    let mut all_date = true;
    let mut all_dt = true;
    let mut min = f64::INFINITY;
    let mut max = f64::NEG_INFINITY;
    let mut precision: Option<TimePrecision> = None;
    let mut max_decimals = 0u8;
    let mut any = false;
    for (_, v) in dict.iter() {
        any = true;
        if all_bool && !is_bool(v) {
            all_bool = false;
        }
        let mut num = None;
        if all_int {
            if let Some(i) = parse_int(v) {
                num = Some(i as f64);
            } else {
                all_int = false;
            }
        }
        if all_float && num.is_none() {
            if let Some(f) = parse_float(v) {
                max_decimals = max_decimals.max(decimals(v));
                num = Some(f);
            } else {
                all_float = false;
            }
        }
        if all_date {
            if let Some(d) = parse_date(v) {
                num = Some(d as f64);
            } else {
                all_date = false;
            }
        }
        if all_dt {
            if let Some((t, p)) = parse_datetime(v) {
                num = Some(t as f64);
                precision = Some(precision.map_or(p, |q| q.max(p)));
            } else {
                all_dt = false;
            }
        }
        if let Some(x) = num {
            min = min.min(x);
            max = max.max(x);
        }
        if !(all_bool || all_int || all_float || all_date || all_dt) {
            break;
        }
    }
    let ty = if !any {
        ColType::Empty
    } else if all_int {
        ColType::Int
    } else if all_float {
        ColType::Float
    } else if all_date {
        ColType::Date
    } else if all_dt {
        ColType::DateTime
    } else if all_bool {
        ColType::Bool
    } else {
        ColType::Text
    };
    let numeric = matches!(
        ty,
        ColType::Int | ColType::Float | ColType::Date | ColType::DateTime
    );
    Inference {
        ty,
        min: if numeric { min } else { f64::NAN },
        max: if numeric { max } else { f64::NAN },
        time_precision: if ty == ColType::DateTime {
            precision
        } else {
            None
        },
        max_decimals: if ty == ColType::Float {
            max_decimals
        } else {
            0
        },
    }
}

/// Decode a wide symbol to a number for range and binning arithmetic.
pub fn wide_to_f64(kind: WideKind, sym: u64) -> Option<f64> {
    if sym == NULL_WIDE {
        return None;
    }
    match kind {
        WideKind::Hash => None,
        WideKind::Float => Some(f64::from_bits(sym)),
        WideKind::Int | WideKind::Date | WideKind::DateTime => {
            Some(crate::table::unbias(sym) as f64)
        }
    }
}

/// Infer the type of a stored column.
pub fn infer_column(col: &Column) -> Inference {
    match &col.data {
        ColData::Dict { dict, .. } => infer_dictionary(dict),
        ColData::Wide { kind, vals } => {
            let ty = match kind {
                WideKind::Hash => ColType::Text,
                WideKind::Int => ColType::Int,
                WideKind::Float => ColType::Float,
                WideKind::Date => ColType::Date,
                WideKind::DateTime => ColType::DateTime,
            };
            let mut min = f64::INFINITY;
            let mut max = f64::NEG_INFINITY;
            for &s in vals {
                if let Some(x) = wide_to_f64(*kind, s) {
                    min = min.min(x);
                    max = max.max(x);
                }
            }
            let from_sample = col.sample.as_ref().map(infer_dictionary);
            Inference {
                ty,
                min,
                max,
                time_precision: from_sample.and_then(|s| s.time_precision),
                max_decimals: from_sample.map_or(0, |s| s.max_decimals),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ints_reject_leading_zeros() {
        assert_eq!(parse_int(b"42"), Some(42));
        assert_eq!(parse_int(b"-7"), Some(-7));
        assert_eq!(parse_int(b"0"), Some(0));
        assert_eq!(parse_int(b"02139"), None);
        assert_eq!(parse_int(b""), None);
        assert_eq!(parse_int(b"1e3"), None);
        assert_eq!(parse_int(b"1234567890123456789"), None);
    }

    #[test]
    fn floats() {
        assert_eq!(parse_float(b"1.5"), Some(1.5));
        assert_eq!(parse_float(b"-0.25"), Some(-0.25));
        assert_eq!(parse_float(b"1e3"), Some(1000.0));
        assert_eq!(parse_float(b".5"), Some(0.5));
        assert_eq!(parse_float(b"00.5"), None);
        assert_eq!(parse_float(b"inf"), None);
        assert_eq!(parse_float(b"nan"), None);
        assert_eq!(parse_float(b"1.2.3"), None);
        assert_eq!(parse_float(b"e5"), None);
        assert_eq!(parse_float(b"1e"), None);
        assert_eq!(parse_float(b"."), None);
    }

    #[test]
    fn civil_round_trip() {
        for z in [-800_000i64, -1, 0, 1, 59, 60, 11_016, 19_000, 2_000_000] {
            let (y, m, d) = civil_from_days(z);
            assert_eq!(days_from_civil(y, m, d), z);
        }
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
    }

    #[test]
    fn dates() {
        assert_eq!(parse_date(b"1970-01-02"), Some(1));
        assert_eq!(parse_date(b"2024/02/29"), parse_date(b"2024-02-29"));
        assert_eq!(parse_date(b"2023-02-29"), None);
        assert_eq!(parse_date(b"2023-13-01"), None);
        assert_eq!(parse_date(b"2023-1-01"), None);
        assert_eq!(parse_date(b"2023-01/01"), None);
    }

    #[test]
    fn datetimes() {
        let (t, p) = parse_datetime(b"1970-01-01T00:00:01").unwrap();
        assert_eq!((t, p), (1000, TimePrecision::Second));
        let (t, p) = parse_datetime(b"1970-01-01 01:30").unwrap();
        assert_eq!((t, p), (5_400_000, TimePrecision::Minute));
        let (t, p) = parse_datetime(b"1970-01-01T00:00:00.250Z").unwrap();
        assert_eq!((t, p), (250, TimePrecision::Subsecond));
        let (t, _) = parse_datetime(b"1970-01-01T00:00:02-08:00").unwrap();
        assert_eq!(t, 2000);
        let (t, _) = parse_datetime(b"1970-01-01T00:00:02.5+0100").unwrap();
        assert_eq!(t, 2500);
        assert!(parse_datetime(b"1970-01-01T25:00:00").is_none());
        assert!(parse_datetime(b"1970-01-01T0").is_none());
        assert!(parse_datetime(b"1970-01-01").is_none());
    }

    fn dict_of(vals: &[&str]) -> Dictionary {
        let mut d = Dictionary::new();
        for v in vals {
            d.intern(v.as_bytes());
        }
        d
    }

    #[test]
    fn inference() {
        assert_eq!(
            infer_dictionary(&dict_of(&["1", "20", "-3"])).ty,
            ColType::Int
        );
        assert_eq!(infer_dictionary(&dict_of(&["1", "2.5"])).ty, ColType::Float);
        assert_eq!(infer_dictionary(&dict_of(&["1", "x"])).ty, ColType::Text);
        assert_eq!(infer_dictionary(&dict_of(&["yes", "No"])).ty, ColType::Bool);
        assert_eq!(infer_dictionary(&dict_of(&[])).ty, ColType::Empty);
        assert_eq!(
            infer_dictionary(&dict_of(&["2020-01-01", "2021-05-06"])).ty,
            ColType::Date
        );
        let i = infer_dictionary(&dict_of(&["2020-01-01T10:00:00", "2020-01-01T10:00"]));
        assert_eq!(i.ty, ColType::DateTime);
        assert_eq!(i.time_precision, Some(TimePrecision::Second));
        let f = infer_dictionary(&dict_of(&["49.28273", "-123.12074"]));
        assert_eq!(f.max_decimals, 5);
        assert_eq!(
            infer_dictionary(&dict_of(&["02139", "90210"])).ty,
            ColType::Text
        );
        let r = infer_dictionary(&dict_of(&["5", "17", "9"]));
        assert_eq!((r.min, r.max), (5.0, 17.0));
    }
}
