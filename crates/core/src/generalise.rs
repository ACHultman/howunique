//! Generalisation: ways to make a column coarser, each with a measured cost.
//!
//! For every column a ladder of rules is built from its type: number bins,
//! date and time truncation, prefix truncation of codes such as postcodes,
//! merging of rare categories, and finally dropping the column. Each rung
//! carries its information loss as a normalised certainty penalty (NCP, Xu et
//! al. 2006): 0 means the value is intact, 1 means nothing of it is left.
//!
//! * Numbers, dates, times: (width of the generalised interval) / (range of
//!   the column).
//! * Categories: (m - 1) / (M - 1), where the generalised value stands for m
//!   of the column's M distinct values, averaged over rows.

use crate::infer::{self, ColType, Inference};
use crate::table::{unbias, Codes, ColData, Column, Dictionary, WideKind, NULL_CODE, NULL_WIDE};
use serde::Serialize;
use std::borrow::Cow;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DateUnit {
    Month,
    Quarter,
    Year,
    FiveYears,
    Decade,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TimeUnit {
    Minute,
    Hour,
    Day,
    Month,
    Year,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case", tag = "rule")]
pub enum Rule {
    Keep,
    Bin { width: f64 },
    Date { unit: DateUnit },
    Time { unit: TimeUnit },
    Prefix { chars: usize },
    MergeRare { below: u32 },
    Drop,
}

fn trim_float(x: f64, decimals: usize) -> String {
    let s = format!("{x:.decimals$}");
    if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    }
}

impl Rule {
    /// A description that contains no data values.
    pub fn label(&self) -> String {
        match self {
            Rule::Keep => "keep as is".into(),
            Rule::Bin { width } if *width < 1.0 => format!("round to {}", trim_float(*width, 9)),
            Rule::Bin { width } => format!("bins of width {}", trim_float(*width, 3)),
            Rule::Date { unit } => match unit {
                DateUnit::Month => "truncate to month".into(),
                DateUnit::Quarter => "truncate to quarter".into(),
                DateUnit::Year => "truncate to year".into(),
                DateUnit::FiveYears => "5-year bands".into(),
                DateUnit::Decade => "truncate to decade".into(),
            },
            Rule::Time { unit } => match unit {
                TimeUnit::Minute => "truncate to minute".into(),
                TimeUnit::Hour => "truncate to hour".into(),
                TimeUnit::Day => "truncate to day".into(),
                TimeUnit::Month => "truncate to month".into(),
                TimeUnit::Year => "truncate to year".into(),
            },
            Rule::Prefix { chars } => format!("keep first {chars} character(s)"),
            Rule::MergeRare { below } => {
                format!("merge values with fewer than {below} rows into \"Other\"")
            }
            Rule::Drop => "drop the column".into(),
        }
    }

    /// Generalise one number. `integral` selects inclusive integer labels.
    fn bin_label(width: f64, x: f64, integral: bool) -> String {
        let lo = (x / width).floor() * width;
        if integral && width >= 1.0 {
            let lo_i = lo as i64;
            let hi_i = lo_i + width as i64 - 1;
            if lo_i == hi_i {
                format!("{lo_i}")
            } else {
                format!("{lo_i}..{hi_i}")
            }
        } else {
            let decimals = if width < 1.0 {
                (-width.log10()).ceil().max(0.0) as usize
            } else {
                0
            };
            trim_float(lo, decimals.min(12))
        }
    }

    fn date_label(unit: DateUnit, days: i64) -> String {
        let (y, m, _) = infer::civil_from_days(days);
        match unit {
            DateUnit::Month => format!("{y:04}-{m:02}"),
            DateUnit::Quarter => format!("{y:04}-Q{}", (m - 1) / 3 + 1),
            DateUnit::Year => format!("{y:04}"),
            DateUnit::FiveYears => {
                let lo = y.div_euclid(5) * 5;
                format!("{lo:04}..{:04}", lo + 4)
            }
            DateUnit::Decade => format!("{:04}s", y.div_euclid(10) * 10),
        }
    }

    fn time_label(unit: TimeUnit, ms: i64) -> String {
        let days = ms.div_euclid(86_400_000);
        let rem = ms.rem_euclid(86_400_000);
        let (y, mo, d) = infer::civil_from_days(days);
        let h = rem / 3_600_000;
        let mi = rem % 3_600_000 / 60_000;
        match unit {
            TimeUnit::Minute => format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}"),
            TimeUnit::Hour => format!("{y:04}-{mo:02}-{d:02}T{h:02}"),
            TimeUnit::Day => format!("{y:04}-{mo:02}-{d:02}"),
            TimeUnit::Month => format!("{y:04}-{mo:02}"),
            TimeUnit::Year => format!("{y:04}"),
        }
    }

    /// Apply a value-level rule to one trimmed, non-missing cell. `None` when
    /// the rule does not work cell by cell (`MergeRare`, `Drop`) or the cell
    /// does not parse.
    pub fn apply_value(&self, v: &[u8], ty: ColType) -> Option<String> {
        match self {
            Rule::Keep => Some(String::from_utf8_lossy(v).into_owned()),
            Rule::Bin { width } => {
                let x = infer::parse_float(v)?;
                Some(Self::bin_label(*width, x, ty == ColType::Int))
            }
            Rule::Date { unit } => Some(Self::date_label(*unit, infer::parse_date(v)?)),
            Rule::Time { unit } => Some(Self::time_label(*unit, infer::parse_datetime(v)?.0)),
            Rule::Prefix { chars } => {
                let s = String::from_utf8_lossy(v);
                let mut out: String = s.chars().take(*chars).collect();
                if s.chars().count() > *chars {
                    out.push('*');
                }
                Some(out)
            }
            Rule::MergeRare { .. } | Rule::Drop => None,
        }
    }

    /// Apply to a typed wide symbol.
    fn apply_wide(&self, kind: WideKind, sym: u64) -> Option<String> {
        match (self, kind) {
            (Rule::Bin { width }, WideKind::Int) => {
                Some(Self::bin_label(*width, unbias(sym) as f64, true))
            }
            (Rule::Bin { width }, WideKind::Float) => {
                Some(Self::bin_label(*width, f64::from_bits(sym), false))
            }
            (Rule::Date { unit }, WideKind::Date) => Some(Self::date_label(*unit, unbias(sym))),
            (Rule::Time { unit }, WideKind::DateTime) => Some(Self::time_label(*unit, unbias(sym))),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
enum Repr {
    Raw,
    /// Old dictionary code to new code, with the new dictionary.
    Map {
        map: Vec<u32>,
        dict: Dictionary,
    },
    /// A wide column generalised row by row.
    Col(Column),
    Dropped,
}

/// One rung of a column's ladder.
#[derive(Debug, Clone, Serialize)]
pub struct Level {
    #[serde(flatten)]
    pub rule: Rule,
    pub label: String,
    /// Information loss in [0, 1].
    pub ncp: f64,
    /// Distinct values left.
    pub distinct: u64,
    #[serde(skip)]
    repr: Repr,
}

impl Level {
    /// The generalised column, or `None` when the column is dropped.
    pub fn column<'a>(&'a self, src: &'a Column) -> Option<Cow<'a, Column>> {
        match &self.repr {
            Repr::Raw => Some(Cow::Borrowed(src)),
            Repr::Dropped => None,
            Repr::Col(c) => Some(Cow::Borrowed(c)),
            Repr::Map { map, dict } => {
                let ColData::Dict { codes, .. } = &src.data else {
                    return Some(Cow::Borrowed(src));
                };
                let new: Vec<u32> = match codes {
                    Codes::U8(v) => v.iter().map(|&c| map[c as usize]).collect(),
                    Codes::U16(v) => v.iter().map(|&c| map[c as usize]).collect(),
                    Codes::U32(v) => v.iter().map(|&c| map[c as usize]).collect(),
                };
                Some(Cow::Owned(Column::from_dict(
                    src.name.clone(),
                    new,
                    dict.clone(),
                )))
            }
        }
    }

    /// The generalised text for one raw cell of the source column, for
    /// writing a transformed file. `None` means the column is dropped.
    pub fn render(&self, src: &Column, ty: ColType, cell: &[u8]) -> Option<String> {
        let raw = || String::from_utf8_lossy(cell).into_owned();
        match (&self.rule, &self.repr) {
            (Rule::Drop, _) | (_, Repr::Dropped) => None,
            (Rule::MergeRare { .. }, Repr::Map { map, dict }) => {
                let ColData::Dict { dict: src_dict, .. } = &src.data else {
                    return Some(raw());
                };
                match src_dict.lookup(cell) {
                    Some(code) => {
                        let new = map[code as usize];
                        Some(String::from_utf8_lossy(dict.get(new)).into_owned())
                    }
                    // Missing tokens are not in the dictionary: keep them.
                    None => Some(raw()),
                }
            }
            // Value-level rules. A cell that does not parse (a missing
            // token) is passed through.
            (rule, _) => Some(rule.apply_value(cell, ty).unwrap_or_else(raw)),
        }
    }
}

/// The rungs for one column, from intact to dropped, by increasing loss.
#[derive(Debug, Clone, Serialize)]
pub struct Ladder {
    #[serde(skip)]
    pub col: usize,
    pub column: String,
    pub levels: Vec<Level>,
}

fn nice_widths(base: f64, range: f64, one_two_five: bool) -> Vec<f64> {
    let mut out = Vec::new();
    if !(range > 0.0 && base > 0.0) {
        return out;
    }
    let mut exp = base.log10().floor() as i32;
    while 10f64.powi(exp) < range && out.len() < 64 {
        let p = 10f64.powi(exp);
        let mults: &[f64] = if one_two_five {
            &[1.0, 2.0, 5.0]
        } else {
            &[1.0]
        };
        for &m in mults {
            let w = p * m;
            if w > base * 1.000_001 && w < range {
                out.push(w);
            }
        }
        exp += 1;
    }
    out
}

fn candidate_rules(inf: &Inference, col: &Column) -> Vec<Rule> {
    let range = inf.max - inf.min;
    match inf.ty {
        ColType::Int => nice_widths(1.0, range + 1.0, true)
            .into_iter()
            .map(|w| Rule::Bin { width: w })
            .collect(),
        ColType::Float => {
            let base = 10f64.powi(-i32::from(inf.max_decimals));
            nice_widths(base, range, false)
                .into_iter()
                .map(|w| Rule::Bin { width: w })
                .collect()
        }
        ColType::Date => [
            DateUnit::Month,
            DateUnit::Quarter,
            DateUnit::Year,
            DateUnit::FiveYears,
            DateUnit::Decade,
        ]
        .into_iter()
        .map(|unit| Rule::Date { unit })
        .collect(),
        ColType::DateTime => [
            TimeUnit::Minute,
            TimeUnit::Hour,
            TimeUnit::Day,
            TimeUnit::Month,
            TimeUnit::Year,
        ]
        .into_iter()
        .map(|unit| Rule::Time { unit })
        .collect(),
        ColType::Text => {
            let mut rules = Vec::new();
            if let ColData::Dict { dict, .. } = &col.data {
                let max_chars = dict
                    .iter()
                    .map(|(_, v)| String::from_utf8_lossy(v).chars().count())
                    .max()
                    .unwrap_or(0);
                // Prefixes make sense for short codes, not for prose.
                if (2..=12).contains(&max_chars) {
                    for chars in (1..max_chars).rev() {
                        rules.push(Rule::Prefix { chars });
                    }
                }
                for below in [2u32, 5, 10, 20, 50, 100, 1000] {
                    rules.push(Rule::MergeRare { below });
                }
            }
            rules
        }
        ColType::Bool | ColType::Empty => Vec::new(),
    }
}

fn interval_ncp(rule: &Rule, inf: &Inference) -> f64 {
    let range = inf.max - inf.min;
    if !(range > 0.0) {
        return 0.0;
    }
    let width = match rule {
        Rule::Bin { width } if inf.ty == ColType::Int => width - 1.0,
        Rule::Bin { width } => *width,
        Rule::Date { unit } => {
            (match unit {
                DateUnit::Month => 30.44,
                DateUnit::Quarter => 91.31,
                DateUnit::Year => 365.25,
                DateUnit::FiveYears => 1826.25,
                DateUnit::Decade => 3652.5,
            }) - 1.0
        }
        Rule::Time { unit } => match unit {
            TimeUnit::Minute => 60_000.0,
            TimeUnit::Hour => 3_600_000.0,
            TimeUnit::Day => 86_400_000.0,
            TimeUnit::Month => 30.44 * 86_400_000.0,
            TimeUnit::Year => 365.25 * 86_400_000.0,
        },
        _ => return 0.0,
    };
    (width / range).clamp(0.0, 1.0)
}

fn code_counts(codes: &Codes, len: usize) -> Vec<u32> {
    let mut counts = vec![0u32; len];
    for i in 0..codes.len() {
        counts[codes.get(i) as usize] += 1;
    }
    counts
}

/// Build one level for a dictionary column. `None` if the rule changes nothing.
fn dict_level(
    rule: &Rule,
    inf: &Inference,
    dict: &Dictionary,
    counts: &[u32],
    rows: usize,
) -> Option<Level> {
    let mut new_dict = Dictionary::new();
    let mut map = vec![NULL_CODE; dict.len()];
    for (code, v) in dict.iter() {
        let label = match rule {
            Rule::MergeRare { below } => {
                if counts[code as usize] < *below {
                    "Other".to_string()
                } else {
                    String::from_utf8_lossy(v).into_owned()
                }
            }
            _ => rule.apply_value(v, inf.ty)?,
        };
        map[code as usize] = new_dict.intern(label.as_bytes())?;
    }
    let distinct = new_dict.distinct() as u64;
    if distinct >= dict.distinct() as u64 {
        return None;
    }
    let ncp = match rule {
        Rule::Prefix { .. } | Rule::MergeRare { .. } => {
            // (m - 1) / (M - 1) per row, m = raw values behind the new value.
            let mut members = vec![0u32; new_dict.len()];
            for code in 1..dict.len() {
                members[map[code] as usize] += 1;
            }
            let big_m = dict.distinct().max(2) as f64 - 1.0;
            let total: f64 = (1..dict.len())
                .map(|code| {
                    f64::from(counts[code]) * (f64::from(members[map[code] as usize]) - 1.0) / big_m
                })
                .sum();
            total / rows.max(1) as f64
        }
        _ => {
            let present: u64 = counts[1..].iter().map(|&c| u64::from(c)).sum();
            interval_ncp(rule, inf) * present as f64 / rows.max(1) as f64
        }
    };
    Some(Level {
        rule: rule.clone(),
        label: rule.label(),
        ncp: ncp.clamp(0.0, 1.0),
        distinct,
        repr: Repr::Map {
            map,
            dict: new_dict,
        },
    })
}

fn wide_level(rule: &Rule, inf: &Inference, col: &Column, raw_distinct: u64) -> Option<Level> {
    let ColData::Wide { kind, vals } = &col.data else {
        return None;
    };
    let mut new_dict = Dictionary::new();
    let mut by_label: HashMap<String, u32> = HashMap::new();
    let mut memo: HashMap<u64, u32> = HashMap::new();
    let mut codes = Vec::with_capacity(vals.len());
    let mut present = 0u64;
    for &s in vals {
        if s == NULL_WIDE {
            codes.push(NULL_CODE);
            continue;
        }
        present += 1;
        // Memoise on the raw symbol while the memo stays small.
        if let Some(&c) = memo.get(&s) {
            codes.push(c);
            continue;
        }
        let label = rule.apply_wide(*kind, s)?;
        let code = if let Some(&c) = by_label.get(&label) {
            c
        } else {
            let c = new_dict.intern(label.as_bytes())?;
            by_label.insert(label, c);
            c
        };
        if memo.len() < 1 << 20 {
            memo.insert(s, code);
        }
        codes.push(code);
    }
    let distinct = new_dict.distinct() as u64;
    if distinct >= raw_distinct {
        return None;
    }
    let ncp = interval_ncp(rule, inf) * present as f64 / vals.len().max(1) as f64;
    Some(Level {
        rule: rule.clone(),
        label: rule.label(),
        ncp: ncp.clamp(0.0, 1.0),
        distinct,
        repr: Repr::Col(Column::from_dict(col.name.clone(), codes, new_dict)),
    })
}

/// Most rungs kept between "intact" and "dropped".
const MAX_RUNGS: usize = 7;

/// Build the ladder for column `idx`. `raw_distinct` is the column's distinct
/// count (from its profile).
pub fn ladder(col: &Column, idx: usize, inf: &Inference, raw_distinct: u64, rows: usize) -> Ladder {
    let mut levels: Vec<Level> = Vec::new();
    let rules = candidate_rules(inf, col);
    match &col.data {
        ColData::Dict { codes, dict } => {
            let counts = code_counts(codes, dict.len());
            for r in &rules {
                if let Some(l) = dict_level(r, inf, dict, &counts, rows) {
                    levels.push(l);
                }
            }
        }
        ColData::Wide { .. } => {
            for r in &rules {
                if let Some(l) = wide_level(r, inf, col, raw_distinct) {
                    levels.push(l);
                }
            }
        }
    }
    // A rung that leaves one value is the same as dropping the column.
    levels.retain(|l| l.distinct >= 2);
    levels.sort_by(|a, b| a.ncp.total_cmp(&b.ncp).then(b.distinct.cmp(&a.distinct)));
    // Keep rungs that buy something: each must have fewer distinct values
    // than every cheaper rung kept so far.
    let mut kept: Vec<Level> = Vec::new();
    for l in levels {
        if kept.last().is_none_or(|k| l.distinct < k.distinct) {
            kept.push(l);
        }
    }
    if kept.len() > MAX_RUNGS {
        let n = kept.len();
        let pick: Vec<usize> = (0..MAX_RUNGS)
            .map(|i| i * (n - 1) / (MAX_RUNGS - 1))
            .collect();
        kept = kept
            .into_iter()
            .enumerate()
            .filter(|(i, _)| pick.contains(i))
            .map(|(_, l)| l)
            .collect();
    }
    let mut all = vec![Level {
        rule: Rule::Keep,
        label: Rule::Keep.label(),
        ncp: 0.0,
        distinct: raw_distinct,
        repr: Repr::Raw,
    }];
    all.extend(kept);
    all.push(Level {
        rule: Rule::Drop,
        label: Rule::Drop.label(),
        ncp: 1.0,
        distinct: 1,
        repr: Repr::Dropped,
    });
    Ladder {
        col: idx,
        column: col.name.clone(),
        levels: all,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::profile;
    use crate::table::{BuildOptions, TableBuilder};

    fn column(name: &str, vals: &[String], cap: usize) -> Column {
        let mut b = TableBuilder::new(
            &[name],
            BuildOptions {
                dict_cap: cap,
                ..BuildOptions::default()
            },
        );
        for v in vals {
            b.push_record([v.as_bytes()]);
        }
        b.finish().columns.into_iter().next().unwrap()
    }

    fn ladder_of(col: &Column, n: usize) -> Ladder {
        let p = profile(col, n);
        ladder(col, 0, &p.inference, p.distinct, n)
    }

    #[test]
    fn labels() {
        assert_eq!(Rule::bin_label(10.0, 37.0, true), "30..39");
        assert_eq!(Rule::bin_label(10.0, -3.0, true), "-10..-1");
        assert_eq!(Rule::bin_label(1.0, 5.0, true), "5");
        assert_eq!(Rule::bin_label(0.01, 49.2827, false), "49.28");
        assert_eq!(Rule::bin_label(0.1, -123.1207, false), "-123.2");
        assert_eq!(Rule::bin_label(100.0, 1234.5, false), "1200");
        let d = infer::parse_date(b"1987-11-23").unwrap();
        assert_eq!(Rule::date_label(DateUnit::Month, d), "1987-11");
        assert_eq!(Rule::date_label(DateUnit::Quarter, d), "1987-Q4");
        assert_eq!(Rule::date_label(DateUnit::FiveYears, d), "1985..1989");
        assert_eq!(Rule::date_label(DateUnit::Decade, d), "1980s");
        let t = infer::parse_datetime(b"2024-03-09T17:45:12").unwrap().0;
        assert_eq!(Rule::time_label(TimeUnit::Hour, t), "2024-03-09T17");
        assert_eq!(Rule::time_label(TimeUnit::Minute, t), "2024-03-09T17:45");
        assert_eq!(Rule::time_label(TimeUnit::Day, t), "2024-03-09");
        let p = Rule::Prefix { chars: 3 };
        assert_eq!(p.apply_value(b"V6B 1A1", ColType::Text).unwrap(), "V6B*");
        assert_eq!(p.apply_value(b"V6", ColType::Text).unwrap(), "V6");
    }

    #[test]
    fn age_ladder_is_monotone() {
        let vals: Vec<String> = (0..900).map(|i| (18 + i % 73).to_string()).collect();
        let col = column("age", &vals, 1000);
        let l = ladder_of(&col, 900);
        assert_eq!(l.levels.first().unwrap().rule, Rule::Keep);
        assert_eq!(l.levels.last().unwrap().rule, Rule::Drop);
        assert!(l.levels.iter().any(|x| x.rule == Rule::Bin { width: 5.0 }));
        assert!(l.levels.iter().any(|x| x.rule == Rule::Bin { width: 10.0 }));
        for w in l.levels.windows(2) {
            assert!(w[0].ncp <= w[1].ncp);
            assert!(w[0].distinct > w[1].distinct);
        }
        // Width 10 over a range of 72: (10 - 1) / 72.
        let ten = l
            .levels
            .iter()
            .find(|x| x.rule == Rule::Bin { width: 10.0 })
            .unwrap();
        assert!((ten.ncp - 9.0 / 72.0).abs() < 1e-12);
        let c = ten.column(&col).unwrap();
        assert_eq!(c.len(), 900);
        assert_eq!(c.radix(), Some(ten.distinct + 1));
    }

    #[test]
    fn wide_and_dict_ladders_agree() {
        let vals: Vec<String> = (0..500).map(|i| (i * 7 % 311).to_string()).collect();
        let dict = column("n", &vals, 10_000);
        let wide = column("n", &vals, 16);
        assert!(wide.is_wide());
        let (ld, lw) = (ladder_of(&dict, 500), ladder_of(&wide, 500));
        assert_eq!(ld.levels.len(), lw.levels.len());
        for (a, b) in ld.levels.iter().zip(&lw.levels) {
            assert_eq!(a.rule, b.rule);
            assert_eq!(a.distinct, b.distinct);
            assert!((a.ncp - b.ncp).abs() < 1e-12);
            // Same partition of the rows.
            if let (Some(ca), Some(cb)) = (a.column(&dict), b.column(&wide)) {
                for i in 0..500 {
                    for j in (0..500).step_by(37) {
                        assert_eq!(ca.symbol(i) == ca.symbol(j), cb.symbol(i) == cb.symbol(j));
                    }
                }
            }
        }
    }

    #[test]
    fn postcode_prefixes_and_rare_merge() {
        let vals: Vec<String> = (0..600)
            .map(|i| format!("V{}{} {}A{}", i % 6, ["A", "B", "C"][i % 3], i % 7, i % 5))
            .collect();
        let col = column("postcode", &vals, 10_000);
        let l = ladder_of(&col, 600);
        assert!(l
            .levels
            .iter()
            .any(|x| matches!(x.rule, Rule::Prefix { .. })));
        let three = l
            .levels
            .iter()
            .find(|x| x.rule == Rule::Prefix { chars: 3 });
        if let Some(lv) = three {
            assert_eq!(lv.render(&col, ColType::Text, b"V1B 3A2").unwrap(), "V1B*");
        }
        // Rare merge: a column with a long tail.
        let mut vals: Vec<String> = vec!["common".to_string(); 500];
        vals.extend((0..40).map(|i| format!("rare-category-{i}")));
        let col = column("job", &vals, 10_000);
        let l = ladder_of(&col, 540);
        let merge = l
            .levels
            .iter()
            .find(|x| matches!(x.rule, Rule::MergeRare { .. }))
            .unwrap();
        assert_eq!(merge.distinct, 2);
        // 40 rows each stand for 40 of 41 values: 40 * 39/40 / 540.
        assert!((merge.ncp - 40.0 * (39.0 / 40.0) / 540.0).abs() < 1e-12);
        assert_eq!(
            merge
                .render(&col, ColType::Text, b"rare-category-3")
                .unwrap(),
            "Other"
        );
        assert_eq!(
            merge.render(&col, ColType::Text, b"common").unwrap(),
            "common"
        );
    }

    #[test]
    fn timestamps() {
        let vals: Vec<String> = (0..2000)
            .map(|i| {
                format!(
                    "2024-01-{:02}T{:02}:{:02}:{:02}",
                    1 + i % 28,
                    i % 24,
                    i % 60,
                    i * 7 % 60
                )
            })
            .collect();
        let col = column("ts", &vals, 100_000);
        let l = ladder_of(&col, 2000);
        let units: Vec<_> = l.levels.iter().map(|x| x.rule.clone()).collect();
        assert!(units.contains(&Rule::Time {
            unit: TimeUnit::Hour
        }));
        assert!(units.contains(&Rule::Time {
            unit: TimeUnit::Day
        }));
        let hour = l
            .levels
            .iter()
            .find(|x| {
                x.rule
                    == Rule::Time {
                        unit: TimeUnit::Hour,
                    }
            })
            .unwrap();
        assert_eq!(
            hour.render(&col, ColType::DateTime, b"2024-01-05T13:22:10")
                .unwrap(),
            "2024-01-05T13"
        );
    }

    #[test]
    fn boolean_column_has_only_keep_and_drop() {
        let vals: Vec<String> = (0..100).map(|i| ["yes", "no"][i % 2].to_string()).collect();
        let col = column("flag", &vals, 100);
        let l = ladder_of(&col, 100);
        assert_eq!(l.levels.len(), 2);
    }
}
