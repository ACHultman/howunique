//! Linkage risk against an auxiliary file.
//!
//! The attacker's move, counted and never performed: join the released file
//! to another file that carries identities (a voter roll, a customer list) on
//! shared quasi-identifiers. This module reports how many rows of the release
//! would find exactly one candidate. It returns counts only. It never emits a
//! joined row.
//!
//! Matching is exact after trimming. Numbers and ISO dates are compared by
//! value ("7" equals "7.0"); text is case-sensitive.

use crate::classes::combine;
use crate::infer;
use crate::table::{fingerprint, unbias, ColData, Column, Table, WideKind, NULL_CODE, NULL_WIDE};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct LinkageReport {
    /// Pairs of (column in the file, column in the auxiliary file).
    pub on: Vec<(String, String)>,
    pub rows: u64,
    pub aux_rows: u64,
    /// Rows with at least one candidate in the auxiliary file.
    pub matched_rows: u64,
    /// Rows with exactly one candidate in the auxiliary file.
    pub single_candidate_rows: u64,
    /// Rows whose key is unique in both files: a one-to-one link.
    pub one_to_one_rows: u64,
    /// Rows with 2 to 5 candidates.
    pub few_candidate_rows: u64,
    /// Sum over matched rows of 1 / candidates: the expected number of correct
    /// links if every person in the file is in the auxiliary file and the
    /// attacker picks among candidates at random.
    pub expected_correct_links: f64,
    pub single_candidate_share: f64,
    pub one_to_one_share: f64,
    pub expected_correct_share: f64,
    /// Rows skipped because a key column was missing.
    pub rows_with_missing_key: u64,
}

fn canonical(v: &[u8]) -> u64 {
    if let Some(i) = infer::parse_int(v) {
        return fingerprint(format!("n:{}", i as f64).as_bytes());
    }
    if let Some(f) = infer::parse_float(v) {
        let f = if f == 0.0 { 0.0 } else { f };
        return fingerprint(format!("n:{f}").as_bytes());
    }
    if let Some(d) = infer::parse_date(v) {
        return fingerprint(format!("d:{d}").as_bytes());
    }
    if let Some((t, _)) = infer::parse_datetime(v) {
        return fingerprint(format!("t:{t}").as_bytes());
    }
    fingerprint(v)
}

/// A comparable 64-bit value per row; `None` marks a missing cell.
fn canonical_column(col: &Column) -> Vec<Option<u64>> {
    match &col.data {
        ColData::Dict { codes, dict } => {
            let table: Vec<Option<u64>> = (0..dict.len() as u32)
                .map(|c| (c != NULL_CODE).then(|| canonical(dict.get(c))))
                .collect();
            (0..codes.len())
                .map(|i| table[codes.get(i) as usize])
                .collect()
        }
        ColData::Wide { kind, vals } => vals
            .iter()
            .map(|&s| {
                if s == NULL_WIDE {
                    return None;
                }
                Some(match kind {
                    WideKind::Hash => s,
                    WideKind::Int => fingerprint(format!("n:{}", unbias(s) as f64).as_bytes()),
                    WideKind::Float => fingerprint(format!("n:{}", f64::from_bits(s)).as_bytes()),
                    WideKind::Date => fingerprint(format!("d:{}", unbias(s)).as_bytes()),
                    WideKind::DateTime => fingerprint(format!("t:{}", unbias(s)).as_bytes()),
                })
            })
            .collect(),
    }
}

fn keys(table: &Table, cols: &[usize]) -> Vec<Option<u64>> {
    let mut out: Vec<Option<u64>> = vec![Some(0); table.rows];
    for &c in cols {
        let col = canonical_column(&table.columns[c]);
        for (k, v) in out.iter_mut().zip(col) {
            *k = match (*k, v) {
                (Some(h), Some(x)) => Some(combine(h, x)),
                _ => None,
            };
        }
    }
    out
}

fn count_in(sorted: &[u64], k: u64) -> u64 {
    let lo = sorted.partition_point(|&x| x < k);
    let hi = sorted.partition_point(|&x| x <= k);
    (hi - lo) as u64
}

/// Count how the rows of `data` would link to `aux` on the given column pairs.
pub fn linkage(data: &Table, aux: &Table, on: &[(usize, usize)]) -> LinkageReport {
    let dcols: Vec<usize> = on.iter().map(|p| p.0).collect();
    let acols: Vec<usize> = on.iter().map(|p| p.1).collect();
    let dkeys = keys(data, &dcols);
    let mut akeys: Vec<u64> = keys(aux, &acols).into_iter().flatten().collect();
    akeys.sort_unstable();
    let mut dsorted: Vec<u64> = dkeys.iter().flatten().copied().collect();
    dsorted.sort_unstable();
    let mut rep = LinkageReport {
        on: on
            .iter()
            .map(|&(d, a)| (data.columns[d].name.clone(), aux.columns[a].name.clone()))
            .collect(),
        rows: data.rows as u64,
        aux_rows: aux.rows as u64,
        matched_rows: 0,
        single_candidate_rows: 0,
        one_to_one_rows: 0,
        few_candidate_rows: 0,
        expected_correct_links: 0.0,
        single_candidate_share: 0.0,
        one_to_one_share: 0.0,
        expected_correct_share: 0.0,
        rows_with_missing_key: 0,
    };
    for k in &dkeys {
        let Some(k) = *k else {
            rep.rows_with_missing_key += 1;
            continue;
        };
        let c = count_in(&akeys, k);
        if c == 0 {
            continue;
        }
        rep.matched_rows += 1;
        rep.expected_correct_links += 1.0 / c as f64;
        if c == 1 {
            rep.single_candidate_rows += 1;
            if count_in(&dsorted, k) == 1 {
                rep.one_to_one_rows += 1;
            }
        } else if c <= 5 {
            rep.few_candidate_rows += 1;
        }
    }
    let n = data.rows.max(1) as f64;
    rep.single_candidate_share = rep.single_candidate_rows as f64 / n;
    rep.one_to_one_share = rep.one_to_one_rows as f64 / n;
    rep.expected_correct_share = rep.expected_correct_links / n;
    rep
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::{BuildOptions, TableBuilder};
    use proptest::prelude::*;

    fn table(header: &[&str], rows: &[Vec<String>], cap: usize) -> Table {
        let mut b = TableBuilder::new(
            header,
            BuildOptions {
                dict_cap: cap,
                ..BuildOptions::default()
            },
        );
        for r in rows {
            b.push_record(r.iter().map(String::as_bytes));
        }
        b.finish()
    }

    #[test]
    fn hand_example() {
        // Release: zip, year. Aux: name, postcode, birth_year.
        let data = table(
            &["zip", "year"],
            &[
                vec!["A1".into(), "1980".into()],
                vec!["A1".into(), "1981".into()],
                vec!["B2".into(), "1990".into()],
                vec!["B2".into(), "1990".into()],
                vec!["C3".into(), "2000".into()],
                vec![String::new(), "2000".into()],
            ],
            100,
        );
        let aux = table(
            &["name", "postcode", "birth_year"],
            &[
                vec!["p1".into(), "A1".into(), "1980.0".into()],
                vec!["p2".into(), "A1".into(), "1981".into()],
                vec!["p3".into(), "A1".into(), "1981".into()],
                vec!["p4".into(), "B2".into(), "1990".into()],
                vec!["p5".into(), "Z9".into(), "1955".into()],
            ],
            100,
        );
        let r = linkage(&data, &aux, &[(0, 1), (1, 2)]);
        assert_eq!(r.rows_with_missing_key, 1);
        assert_eq!(r.matched_rows, 4);
        // A1/1980 -> p1 only; B2/1990 x2 -> p4 only (but not unique in data).
        assert_eq!(r.single_candidate_rows, 3);
        assert_eq!(r.one_to_one_rows, 1);
        assert_eq!(r.few_candidate_rows, 1);
        assert!((r.expected_correct_links - 3.5).abs() < 1e-12);
        assert_eq!(r.on[1], ("year".to_string(), "birth_year".to_string()));
    }

    proptest! {
        /// Storage must not change the answer: dictionary and wide columns agree,
        /// and the counts equal a nested-loop join.
        #[test]
        fn agrees_with_nested_loop(
            d in proptest::collection::vec((0u8..6, 0u8..4), 1..60),
            a in proptest::collection::vec((0u8..6, 0u8..4), 1..60),
            text in any::<bool>(),
        ) {
            let render = |v: &[(u8, u8)]| -> Vec<Vec<String>> {
                v.iter().map(|&(x, y)| vec![
                    if text { format!("k{x}") } else { x.to_string() },
                    y.to_string(),
                ]).collect()
            };
            let naive_single = d.iter().filter(|x| a.iter().filter(|y| y == x).count() == 1).count() as u64;
            let naive_121 = d.iter().filter(|x| a.iter().filter(|y| y == x).count() == 1
                && d.iter().filter(|y| y == x).count() == 1).count() as u64;
            let naive_matched = d.iter().filter(|x| a.contains(x)).count() as u64;
            for (cap_d, cap_a) in [(1000, 1000), (2, 1000), (2, 2)] {
                let dt = table(&["x", "y"], &render(&d), cap_d);
                let at = table(&["x", "y"], &render(&a), cap_a);
                let r = linkage(&dt, &at, &[(0, 0), (1, 1)]);
                prop_assert_eq!(r.single_candidate_rows, naive_single);
                prop_assert_eq!(r.one_to_one_rows, naive_121);
                prop_assert_eq!(r.matched_rows, naive_matched);
            }
        }
    }
}
