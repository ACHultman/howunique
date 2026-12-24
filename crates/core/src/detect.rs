//! Column profiling: cardinality, entropy, and detection of direct
//! identifiers and risky columns by value pattern and by column name.
//!
//! Detection matches whole cells. It does not look for an email address
//! buried in a paragraph; a free-text column is flagged as free text and that
//! is all. Nothing here returns a cell value: only kinds and shares.

use crate::infer::{self, ColType, Inference, TimePrecision};
use crate::table::{Codes, ColData, Column, Dictionary, NULL_WIDE};
use regex::bytes::Regex;
use serde::Serialize;
use std::sync::LazyLock;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    Email,
    Phone,
    UsSsn,
    CaSin,
    UkNino,
    PaymentCard,
    Iban,
    IpAddress,
    MacAddress,
    Uuid,
    Url,
    Postcode,
    PreciseCoordinates,
    TimestampToSecond,
    DateOfBirth,
    FreeText,
    NearUnique,
    HighCardinality,
    NameSuggestsIdentifier,
    NameSuggestsSensitive,
    HeaderLooksLikeData,
}

impl FindingKind {
    pub fn label(self) -> &'static str {
        match self {
            FindingKind::Email => "email addresses",
            FindingKind::Phone => "phone numbers",
            FindingKind::UsSsn => "US Social Security numbers",
            FindingKind::CaSin => "Canadian Social Insurance Numbers (checksum valid)",
            FindingKind::UkNino => "UK National Insurance numbers",
            FindingKind::PaymentCard => "payment card numbers (checksum valid)",
            FindingKind::Iban => "IBANs (checksum valid)",
            FindingKind::IpAddress => "IP addresses",
            FindingKind::MacAddress => "MAC addresses",
            FindingKind::Uuid => "UUIDs",
            FindingKind::Url => "URLs",
            FindingKind::Postcode => "full postcodes",
            FindingKind::PreciseCoordinates => "precise coordinates",
            FindingKind::TimestampToSecond => "timestamps to the second or finer",
            FindingKind::DateOfBirth => "dates of birth",
            FindingKind::FreeText => "free text",
            FindingKind::NearUnique => "a different value on nearly every row",
            FindingKind::HighCardinality => "very many distinct values",
            FindingKind::NameSuggestsIdentifier => "a column name that suggests an identifier",
            FindingKind::NameSuggestsSensitive => {
                "a column name that suggests a sensitive attribute"
            }
            FindingKind::HeaderLooksLikeData => "a header that looks like a data value",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Worth knowing.
    Note,
    /// Narrows people down when combined with other columns.
    Quasi,
    /// Identifies a person, account or device on its own.
    Direct,
}

#[derive(Debug, Clone, Serialize)]
pub struct Finding {
    pub kind: FindingKind,
    pub severity: Severity,
    /// Share of non-missing cells that match, where that is meaningful.
    pub share: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Storage {
    Dictionary,
    WideTyped,
    WideFingerprint,
}

#[derive(Debug, Clone, Serialize)]
pub struct ColumnProfile {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: ColType,
    pub storage: Storage,
    pub rows: u64,
    pub missing: u64,
    /// Cells that did not parse after the column switched to typed storage.
    pub invalid: u64,
    /// Distinct non-missing values.
    pub distinct: u64,
    /// Values that occur exactly once.
    pub singletons: u64,
    /// Share of rows whose value occurs exactly once.
    pub unique_share: f64,
    /// Shannon entropy of the value distribution, in bits.
    pub entropy_bits: f64,
    /// `entropy_bits / log2(rows)`: 1.0 means the column alone tells rows apart.
    pub entropy_ratio: f64,
    pub time_precision: Option<TimePrecision>,
    pub findings: Vec<Finding>,
    /// Detection looked at every distinct value (`false`: only those seen
    /// before the column outgrew its dictionary).
    pub detection_complete: bool,
    #[serde(skip)]
    pub inference: Inference,
}

impl ColumnProfile {
    pub fn worst(&self) -> Option<Severity> {
        self.findings.iter().map(|f| f.severity).max()
    }

    pub fn is_direct_identifier(&self) -> bool {
        self.worst() == Some(Severity::Direct)
    }

    pub fn has(&self, kind: FindingKind) -> bool {
        self.findings.iter().any(|f| f.kind == kind)
    }
}

fn re(p: &str) -> Regex {
    Regex::new(p).expect("static pattern")
}

static EMAIL: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^[A-Za-z0-9._%+\-]{1,64}@[A-Za-z0-9](?:[A-Za-z0-9\-]{0,62}\.)+[A-Za-z]{2,24}$")
});
static PHONE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:\+[1-9][0-9 .\-()]{7,18}[0-9]|\(?[2-9][0-9]{2}\)?[ .\-][0-9]{3}[ .\-][0-9]{4}|0[0-9]{2,4}[ \-][0-9]{3,4}[ \-]?[0-9]{3,4})$",
    )
});
static SSN: LazyLock<Regex> = LazyLock::new(|| re(r"^([0-9]{3})-([0-9]{2})-([0-9]{4})$"));
static SIN: LazyLock<Regex> = LazyLock::new(|| re(r"^[0-9]{3}[ \-]?[0-9]{3}[ \-]?[0-9]{3}$"));
static NINO: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^[A-CEGHJ-PR-TW-Za-ceghj-pr-tw-z]{2} ?[0-9]{2} ?[0-9]{2} ?[0-9]{2} ?[A-Da-d]$")
});
static CARD: LazyLock<Regex> = LazyLock::new(|| re(r"^[0-9](?:[ \-]?[0-9]){12,18}$"));
static IBAN: LazyLock<Regex> = LazyLock::new(|| re(r"^[A-Z]{2}[0-9]{2}(?: ?[A-Z0-9]){11,30}$"));
static IPV4: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^(?:(?:25[0-5]|2[0-4][0-9]|1?[0-9]?[0-9])\.){3}(?:25[0-5]|2[0-4][0-9]|1?[0-9]?[0-9])$")
});
static IPV6: LazyLock<Regex> =
    LazyLock::new(|| re(r"^(?:[0-9A-Fa-f]{0,4}:){2,7}[0-9A-Fa-f]{0,4}$"));
static MAC: LazyLock<Regex> = LazyLock::new(|| re(r"^[0-9A-Fa-f]{2}(?:[:\-][0-9A-Fa-f]{2}){5}$"));
static UUID: LazyLock<Regex> = LazyLock::new(|| {
    re(r"^[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}$")
});
static URL: LazyLock<Regex> = LazyLock::new(|| re(r"^(?:https?|ftp)://[^\s]{3,}$"));
static POSTCODE: LazyLock<Regex> = LazyLock::new(|| {
    re(
        r"^(?:[ABCEGHJ-NPRSTVXYabceghj-nprstvxy][0-9][A-Za-z] ?[0-9][A-Za-z][0-9]|[A-Za-z]{1,2}[0-9][0-9A-Za-z]? [0-9][A-Za-z]{2}|[0-9]{5}-[0-9]{4})$",
    )
});

static NAME_ID: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^a-z])(?:e[-_ ]?mail|phone|mobile|tel|fax|ssn|sin|nino|passport|licen[cs]e|mrn|nhs|phn|health[-_ ]?card|account|iban|card[-_ ]?(?:no|num|number)|user[-_ ]?name|login|first[-_ ]?name|last[-_ ]?name|sur[-_ ]?name|full[-_ ]?name|given[-_ ]?name|family[-_ ]?name|maiden|address|street|ip[-_ ]?addr(?:ess)?|device[-_ ]?id|imei|mac[-_ ]?addr(?:ess)?|plate|vin|patient[-_ ]?id|customer[-_ ]?id|member[-_ ]?id|employee[-_ ]?id|user[-_ ]?id|person[-_ ]?id|guid|uuid)(?:$|[^a-z])").expect("static pattern")
});
static NAME_NAME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:name|names|contact|owner|applicant)$").expect("static pattern")
});
static NAME_SENSITIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:diagnos|disease|illness|medical|health|condition|medication|drug|hiv|pregnan|disab|salary|income|wage|earning|debt|credit[-_ ]?score|religio|ethnic|race|sexual|orientation|gender[-_ ]?identity|politic|union|criminal|convict|arrest|immigration|citizenship|genetic|biometric)").expect("static pattern")
});
static NAME_DOB: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[^a-z])(?:dob|birth|born|birthday)").expect("static pattern")
});
static NAME_COORD: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:^|[^a-z])(?:lat|latitude|lon|lng|long|longitude|coord\w*|geo\w*|x|y)(?:$|[^a-z])",
    )
    .expect("static pattern")
});

fn luhn(digits: impl DoubleEndedIterator<Item = u8>) -> bool {
    let mut sum = 0u32;
    let mut n = 0usize;
    for (i, d) in digits.rev().enumerate() {
        let mut d = u32::from(d);
        if i % 2 == 1 {
            d *= 2;
            if d > 9 {
                d -= 9;
            }
        }
        sum += d;
        n += 1;
    }
    n > 0 && sum.is_multiple_of(10)
}

fn only_digits(v: &[u8]) -> Vec<u8> {
    v.iter()
        .filter(|b| b.is_ascii_digit())
        .map(|b| b - b'0')
        .collect()
}

fn valid_ssn(v: &[u8]) -> bool {
    let Some(c) = SSN.captures(v) else {
        return false;
    };
    let area = &c[1];
    area != b"000" && area != b"666" && area[0] != b'9' && &c[2] != b"00" && &c[3] != b"0000"
}

fn valid_iban(v: &[u8]) -> bool {
    if !IBAN.is_match(v) {
        return false;
    }
    let compact: Vec<u8> = v.iter().copied().filter(|b| *b != b' ').collect();
    if compact.len() < 15 || compact.len() > 34 {
        return false;
    }
    let mut rem = 0u32;
    for &b in compact[4..].iter().chain(&compact[..4]) {
        if b.is_ascii_digit() {
            rem = (rem * 10 + u32::from(b - b'0')) % 97;
        } else {
            let n = u32::from(b - b'A') + 10;
            rem = (rem * 100 + n) % 97;
        }
    }
    rem == 1
}

const VALUE_KINDS: [FindingKind; 12] = [
    FindingKind::Email,
    FindingKind::Phone,
    FindingKind::UsSsn,
    FindingKind::CaSin,
    FindingKind::UkNino,
    FindingKind::PaymentCard,
    FindingKind::Iban,
    FindingKind::IpAddress,
    FindingKind::MacAddress,
    FindingKind::Uuid,
    FindingKind::Url,
    FindingKind::Postcode,
];

/// Which whole-cell pattern `v` matches, if any. Public for fuzzing.
pub fn classify_value(v: &[u8]) -> Option<FindingKind> {
    if v.len() < 5 || v.len() > 320 {
        return None;
    }
    let has = |b: u8| v.contains(&b);
    if has(b'@') && EMAIL.is_match(v) {
        return Some(FindingKind::Email);
    }
    if UUID.is_match(v) {
        return Some(FindingKind::Uuid);
    }
    if MAC.is_match(v) {
        return Some(FindingKind::MacAddress);
    }
    if (has(b'.') && IPV4.is_match(v)) || (has(b':') && v.len() >= 6 && IPV6.is_match(v)) {
        return Some(FindingKind::IpAddress);
    }
    if has(b':') && URL.is_match(v) {
        return Some(FindingKind::Url);
    }
    if valid_ssn(v) {
        return Some(FindingKind::UsSsn);
    }
    if POSTCODE.is_match(v) {
        return Some(FindingKind::Postcode);
    }
    if NINO.is_match(v) {
        return Some(FindingKind::UkNino);
    }
    if valid_iban(v) {
        return Some(FindingKind::Iban);
    }
    if CARD.is_match(v) {
        let d = only_digits(v);
        if (13..=19).contains(&d.len()) && luhn(d.iter().copied()) {
            return Some(FindingKind::PaymentCard);
        }
    }
    if SIN.is_match(v) {
        let d = only_digits(v);
        if d.len() == 9 && d.iter().any(|&x| x != 0) && luhn(d.iter().copied()) {
            return Some(FindingKind::CaSin);
        }
    }
    if PHONE.is_match(v) {
        let digits = v.iter().filter(|b| b.is_ascii_digit()).count();
        if (10..=15).contains(&digits) {
            return Some(FindingKind::Phone);
        }
    }
    None
}

fn kind_index(k: FindingKind) -> usize {
    VALUE_KINDS.iter().position(|&x| x == k).unwrap_or(0)
}

struct ValueScan {
    matched: [f64; VALUE_KINDS.len()],
    total: f64,
    long_text: f64,
    total_len: f64,
}

fn scan_values(dict: &Dictionary, weights: Option<&[u32]>) -> ValueScan {
    let mut s = ValueScan {
        matched: [0.0; VALUE_KINDS.len()],
        total: 0.0,
        long_text: 0.0,
        total_len: 0.0,
    };
    for (code, v) in dict.iter() {
        let w = weights.map_or(1.0, |w| f64::from(w[code as usize]));
        if w == 0.0 {
            continue;
        }
        s.total += w;
        s.total_len += w * v.len() as f64;
        if let Some(k) = classify_value(v) {
            s.matched[kind_index(k)] += w;
        }
        if v.len() >= 30 && v.iter().filter(|&&b| b == b' ').count() >= 3 {
            s.long_text += w;
        }
    }
    s
}

fn entropy_from_counts(counts: impl Iterator<Item = u64>, n: f64) -> f64 {
    if n <= 0.0 {
        return 0.0;
    }
    let mut h = 0.0;
    for c in counts {
        if c > 0 {
            let p = c as f64 / n;
            h -= p * p.log2();
        }
    }
    h.max(0.0)
}

fn code_counts(codes: &Codes, len: usize) -> Vec<u32> {
    let mut counts = vec![0u32; len];
    match codes {
        Codes::U8(v) => v.iter().for_each(|&c| counts[c as usize] += 1),
        Codes::U16(v) => v.iter().for_each(|&c| counts[c as usize] += 1),
        Codes::U32(v) => v.iter().for_each(|&c| counts[c as usize] += 1),
    }
    counts
}

fn severity_of(kind: FindingKind) -> Severity {
    match kind {
        FindingKind::Email
        | FindingKind::Phone
        | FindingKind::UsSsn
        | FindingKind::CaSin
        | FindingKind::UkNino
        | FindingKind::PaymentCard
        | FindingKind::Iban
        | FindingKind::IpAddress
        | FindingKind::MacAddress
        | FindingKind::Uuid
        | FindingKind::NearUnique
        | FindingKind::FreeText
        | FindingKind::NameSuggestsIdentifier => Severity::Direct,
        FindingKind::Url
        | FindingKind::Postcode
        | FindingKind::PreciseCoordinates
        | FindingKind::TimestampToSecond
        | FindingKind::DateOfBirth
        | FindingKind::HighCardinality => Severity::Quasi,
        FindingKind::NameSuggestsSensitive | FindingKind::HeaderLooksLikeData => Severity::Note,
    }
}

/// Whether a header cell looks like a value rather than a name: the file
/// probably has no header row.
pub fn header_looks_like_data(name: &str) -> bool {
    let b = name.as_bytes();
    infer::parse_float(b).is_some()
        || infer::parse_date(b).is_some()
        || infer::parse_datetime(b).is_some()
        || classify_value(b).is_some()
}

/// Profile one column.
pub fn profile(col: &Column, rows: usize) -> ColumnProfile {
    let inference = infer::infer_column(col);
    let n = rows as f64;
    let (storage, distinct, singletons, entropy, scan, complete) = match &col.data {
        ColData::Dict { codes, dict } => {
            let counts = code_counts(codes, dict.len());
            let singletons = counts[1..].iter().filter(|&&c| c == 1).count() as u64;
            let entropy = entropy_from_counts(counts.iter().map(|&c| u64::from(c)), n);
            let scan = scan_values(dict, Some(&counts));
            (
                Storage::Dictionary,
                dict.distinct() as u64,
                singletons,
                entropy,
                scan,
                true,
            )
        }
        ColData::Wide { kind, vals } => {
            let mut sorted = vals.clone();
            sorted.sort_unstable();
            let mut distinct = 0u64;
            let mut singletons = 0u64;
            let mut h = 0.0;
            let mut i = 0usize;
            while i < sorted.len() {
                let k = sorted[i];
                let start = i;
                while i < sorted.len() && sorted[i] == k {
                    i += 1;
                }
                let c = (i - start) as f64;
                let p = c / n;
                h -= p * p.log2();
                if k != NULL_WIDE {
                    distinct += 1;
                    if i - start == 1 {
                        singletons += 1;
                    }
                }
            }
            let scan = col.sample.as_ref().map_or(
                ValueScan {
                    matched: [0.0; VALUE_KINDS.len()],
                    total: 0.0,
                    long_text: 0.0,
                    total_len: 0.0,
                },
                |d| scan_values(d, None),
            );
            let storage = if *kind == crate::table::WideKind::Hash {
                Storage::WideFingerprint
            } else {
                Storage::WideTyped
            };
            (storage, distinct, singletons, h.max(0.0), scan, false)
        }
    };
    let present = (rows as u64).saturating_sub(col.nulls);
    let mut findings: Vec<Finding> = Vec::new();
    let mut add = |kind: FindingKind, share: Option<f64>| {
        findings.push(Finding {
            kind,
            severity: severity_of(kind),
            share,
        });
    };
    if scan.total > 0.0 {
        for (i, &kind) in VALUE_KINDS.iter().enumerate() {
            let share = scan.matched[i] / scan.total;
            // A handful of accidental matches is not a finding; a tenth is.
            if share >= 0.1 {
                add(kind, Some(share));
            }
        }
        let text_share = scan.long_text / scan.total;
        if inference.ty == ColType::Text && text_share >= 0.3 {
            add(FindingKind::FreeText, Some(text_share));
        }
    }
    let unique_share = if rows == 0 {
        0.0
    } else {
        singletons as f64 / n
    };
    if present >= 20 && singletons as f64 >= 0.9 * present as f64 {
        add(
            FindingKind::NearUnique,
            Some(singletons as f64 / present as f64),
        );
    } else if present >= 20 && distinct as f64 >= 0.5 * present as f64 {
        add(FindingKind::HighCardinality, None);
    }
    if inference.ty == ColType::DateTime
        && inference
            .time_precision
            .is_some_and(|p| p >= TimePrecision::Second)
    {
        add(FindingKind::TimestampToSecond, None);
    }
    let name = col.name.as_str();
    let name_b = name.as_bytes();
    if matches!(inference.ty, ColType::Date | ColType::DateTime) && NAME_DOB.is_match(name_b) {
        add(FindingKind::DateOfBirth, None);
    }
    if inference.ty == ColType::Float
        && inference.max_decimals >= 4
        && inference.min >= -180.0
        && inference.max <= 180.0
        && (NAME_COORD.is_match(name_b) || inference.max_decimals >= 5)
    {
        add(FindingKind::PreciseCoordinates, None);
    }
    let named_identifier = NAME_ID.is_match(name_b) || NAME_NAME.is_match(name_b);
    if named_identifier {
        add(FindingKind::NameSuggestsIdentifier, None);
    }
    if NAME_SENSITIVE.is_match(name_b) {
        add(FindingKind::NameSuggestsSensitive, None);
    }
    if header_looks_like_data(name) {
        add(FindingKind::HeaderLooksLikeData, None);
    }
    // A name alone is a hint. It counts as a direct identifier only when the
    // values back it up by being mostly distinct.
    if named_identifier && (present < 20 || (distinct as f64) < 0.5 * present as f64) {
        for f in &mut findings {
            if f.kind == FindingKind::NameSuggestsIdentifier {
                f.severity = Severity::Quasi;
            }
        }
    }
    // Long values that repeat are category labels, not prose. Free text
    // identifies people when most of it was written once.
    if present >= 20 && (distinct as f64) < 0.2 * present as f64 {
        findings.retain(|f| f.kind != FindingKind::FreeText);
    }
    findings.sort_by_key(|f| std::cmp::Reverse(f.severity));
    let max_entropy = if rows > 1 { n.log2() } else { 1.0 };
    ColumnProfile {
        name: col.name.clone(),
        ty: inference.ty,
        storage,
        rows: rows as u64,
        missing: col.nulls,
        invalid: col.invalid,
        distinct,
        singletons,
        unique_share,
        entropy_bits: entropy,
        entropy_ratio: (entropy / max_entropy).clamp(0.0, 1.0),
        time_precision: inference.time_precision,
        findings,
        detection_complete: complete,
        inference,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::{BuildOptions, TableBuilder};

    #[test]
    fn value_patterns() {
        use FindingKind::*;
        let cases: &[(&str, Option<FindingKind>)] = &[
            ("someone@example.com", Some(Email)),
            ("not an email@", None),
            ("+1 604 555 0199", Some(Phone)),
            ("(604) 555-0199", Some(Phone)),
            ("604-555-0199", Some(Phone)),
            ("6045550199", None),
            ("078-05-1120", Some(UsSsn)),
            ("000-12-3456", None),
            ("046 454 286", Some(CaSin)),
            ("046 454 287", None),
            ("AB 12 34 56 C", Some(UkNino)),
            ("4111 1111 1111 1111", Some(PaymentCard)),
            ("4111 1111 1111 1112", None),
            ("GB82 WEST 1234 5698 7654 32", Some(Iban)),
            ("GB82 WEST 1234 5698 7654 33", None),
            ("192.168.1.20", Some(IpAddress)),
            ("999.1.1.1", None),
            ("2001:db8::8a2e:370:7334", Some(IpAddress)),
            ("00:1B:44:11:3A:B7", Some(MacAddress)),
            ("123e4567-e89b-12d3-a456-426614174000", Some(Uuid)),
            ("https://example.com/a?b=c", Some(Url)),
            ("V6B 1A1", Some(Postcode)),
            ("v6b1a1", Some(Postcode)),
            ("SW1A 1AA", Some(Postcode)),
            ("90210-1234", Some(Postcode)),
            ("90210", None),
            ("12:30", None),
            ("hello world", None),
            ("2020-01-01", None),
        ];
        for (v, want) in cases {
            assert_eq!(classify_value(v.as_bytes()), *want, "{v}");
        }
    }

    fn col(name: &str, vals: &[String]) -> (Column, usize) {
        let mut b = TableBuilder::new(&[name], BuildOptions::default());
        for v in vals {
            b.push_record([v.as_bytes()]);
        }
        let t = b.finish();
        (t.columns.into_iter().next().unwrap(), vals.len())
    }

    #[test]
    fn email_column_is_direct() {
        let vals: Vec<String> = (0..50).map(|i| format!("user{i}@example.org")).collect();
        let (c, n) = col("contact_email", &vals);
        let p = profile(&c, n);
        assert!(p.has(FindingKind::Email));
        assert!(p.has(FindingKind::NearUnique));
        assert!(p.has(FindingKind::NameSuggestsIdentifier));
        assert!(p.is_direct_identifier());
        assert!((p.entropy_ratio - 1.0).abs() < 1e-9);
        assert_eq!(p.singletons, 50);
    }

    #[test]
    fn low_cardinality_column_is_clean() {
        let vals: Vec<String> = (0..200)
            .map(|i| ["a", "b", "c"][i % 3].to_string())
            .collect();
        let (c, n) = col("group", &vals);
        let p = profile(&c, n);
        assert!(p.findings.is_empty(), "{:?}", p.findings);
        assert_eq!(p.distinct, 3);
        assert!((p.entropy_bits - 3f64.log2()).abs() < 0.01);
    }

    #[test]
    fn timestamps_coordinates_and_names() {
        let ts: Vec<String> = (0..30)
            .map(|i| format!("2024-05-01T10:00:{i:02}"))
            .collect();
        let (c, n) = col("created", &ts);
        assert!(profile(&c, n).has(FindingKind::TimestampToSecond));
        let minute: Vec<String> = (0..30).map(|i| format!("2024-05-01T10:{i:02}")).collect();
        let (c, n) = col("created", &minute);
        assert!(!profile(&c, n).has(FindingKind::TimestampToSecond));
        let lat: Vec<String> = (0..30).map(|i| format!("49.28{i:03}")).collect();
        let (c, n) = col("lat", &lat);
        assert!(profile(&c, n).has(FindingKind::PreciseCoordinates));
        let dob: Vec<String> = (0..30).map(|i| format!("19{:02}-01-01", 50 + i)).collect();
        let (c, n) = col("date_of_birth", &dob);
        assert!(profile(&c, n).has(FindingKind::DateOfBirth));
        let (c, n) = col("diagnosis", &vec!["x".to_string(); 30]);
        assert!(profile(&c, n).has(FindingKind::NameSuggestsSensitive));
        let (c, n) = col("42.5", &vec!["x".to_string(); 30]);
        assert!(profile(&c, n).has(FindingKind::HeaderLooksLikeData));
    }

    #[test]
    fn free_text() {
        let vals: Vec<String> = (0..40)
            .map(|i| format!("the neighbour upstairs was drilling again at number {i}"))
            .collect();
        let (c, n) = col("notes", &vals);
        assert!(profile(&c, n).has(FindingKind::FreeText));
        // The same long label many times over is a category.
        let labels: Vec<String> = (0..400)
            .map(|i| {
                format!(
                    "Abandoned or uninsured vehicle request, case type {}",
                    i % 4
                )
            })
            .collect();
        let (c, n) = col("request_type", &labels);
        assert!(!profile(&c, n).has(FindingKind::FreeText));
    }

    #[test]
    fn wide_column_profile_counts_exactly() {
        let mut b = TableBuilder::new(
            &["n"],
            BuildOptions {
                dict_cap: 4,
                ..BuildOptions::default()
            },
        );
        for i in 0..100 {
            b.push_record([(i % 60).to_string().as_bytes()]);
        }
        let t = b.finish();
        let p = profile(&t.columns[0], 100);
        assert_eq!(p.storage, Storage::WideTyped);
        assert_eq!(p.distinct, 60);
        assert_eq!(p.singletons, 20);
        assert!(!p.detection_complete);
    }
}
