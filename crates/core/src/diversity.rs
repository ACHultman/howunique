//! l-diversity and t-closeness of a sensitive column within the equivalence
//! classes of a quasi-identifier set.
//!
//! * Distinct l-diversity and entropy l-diversity: Machanavajjhala, Kifer,
//!   Gehrke and Venkitasubramaniam 2007. Recursive (c, l)-diversity is not
//!   implemented.
//! * t-closeness: Li, Li and Venkatasubramanian 2007. The distance is the
//!   earth mover's distance between a class's distribution of the sensitive
//!   value and the whole table's. For numbers and dates the ordered ground
//!   distance is used; otherwise the equal ground distance, which is the
//!   total variation distance. The hierarchical distance is not implemented.
//!
//! A missing sensitive value counts as a value of its own.

use crate::classes::{classes, dense_ids};
use crate::infer::{self, ColType};
use crate::table::{ColData, Column, Table, NULL_CODE};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GroundDistance {
    Equal,
    Ordered,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiversityReport {
    pub sensitive: String,
    /// Distinct sensitive values in the whole table.
    pub values: u64,
    /// The l of distinct l-diversity: fewest distinct values in any class.
    pub distinct_l: u32,
    /// The l of entropy l-diversity: `exp` of the lowest class entropy.
    pub entropy_l: f64,
    /// Classes in which every row has the same sensitive value.
    pub homogeneous_classes: u64,
    /// Rows in such classes: their sensitive value is disclosed to anyone who
    /// can place them in the class. Classes of one row are counted too.
    pub homogeneous_rows: u64,
    pub homogeneous_row_share: f64,
    /// Rows in homogeneous classes of two or more rows. These leak the value
    /// without the row being unique.
    pub homogeneous_rows_k2: u64,
    /// Share of rows in classes with fewer than l distinct values.
    pub share_below_l2: f64,
    pub share_below_l3: f64,
    pub distance: GroundDistance,
    /// The t of t-closeness: largest class distance.
    pub t_max: f64,
    /// Row-weighted mean distance.
    pub t_mean: f64,
}

/// Rank of each row's sensitive value: dense ids ordered by value when the
/// column is numeric, arbitrary otherwise. Returns `(ids, domain size, ordered)`.
fn sensitive_ids(col: &Column) -> (Vec<u32>, usize, bool) {
    match &col.data {
        ColData::Dict { codes, dict } => {
            let inf = infer::infer_dictionary(dict);
            let numeric = matches!(
                inf.ty,
                ColType::Int | ColType::Float | ColType::Date | ColType::DateTime
            );
            if !numeric {
                return (codes.to_u32(), dict.len(), false);
            }
            // Order codes by parsed value; missing sorts first.
            let mut order: Vec<(f64, u32)> = dict
                .iter()
                .map(|(c, v)| {
                    let x = match inf.ty {
                        ColType::Date => infer::parse_date(v).map(|d| d as f64),
                        ColType::DateTime => infer::parse_datetime(v).map(|d| d.0 as f64),
                        _ => infer::parse_float(v),
                    };
                    (x.unwrap_or(f64::NEG_INFINITY), c)
                })
                .collect();
            order.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut rank = vec![0u32; dict.len()];
            // Equal numeric values written differently ("1" and "1.0") share a rank.
            let mut next = 1u32;
            let mut prev: Option<f64> = None;
            for (x, c) in order {
                if prev.is_some_and(|p| p != x) {
                    next += 1;
                }
                prev = Some(x);
                rank[c as usize] = next;
            }
            rank[NULL_CODE as usize] = 0;
            let mut ids: Vec<u32> = (0..codes.len())
                .map(|i| rank[codes.get(i) as usize])
                .collect();
            // Without missing values rank 0 is unused: close the gap so the
            // domain size is the number of values actually present.
            if ids.iter().all(|&r| r != 0) {
                for r in &mut ids {
                    *r -= 1;
                }
                (ids, next as usize, true)
            } else {
                (ids, next as usize + 1, true)
            }
        }
        ColData::Wide { kind, vals } => {
            let ordered = *kind != crate::table::WideKind::Hash;
            if ordered {
                // Sort distinct values numerically and rank them.
                let mut distinct: Vec<u64> = vals.clone();
                distinct.sort_unstable();
                distinct.dedup();
                let key = |s: u64| infer::wide_to_f64(*kind, s).unwrap_or(f64::NEG_INFINITY);
                distinct.sort_by(|a, b| key(*a).total_cmp(&key(*b)));
                let map: std::collections::HashMap<u64, u32> = distinct
                    .iter()
                    .enumerate()
                    .map(|(i, &s)| (s, i as u32))
                    .collect();
                let ids = vals.iter().map(|s| map[s]).collect();
                (ids, distinct.len(), true)
            } else {
                let (ids, sizes) = dense_ids(vals);
                (ids, sizes.len(), false)
            }
        }
    }
}

/// Sum over `i` in `[lo, hi)` of `|c - q_cum[i]|` for non-decreasing `q_cum`.
fn abs_dev_range(c: f64, q_cum: &[f64], prefix: &[f64], lo: usize, hi: usize) -> f64 {
    if lo >= hi {
        return 0.0;
    }
    // First index in [lo, hi) with q_cum >= c.
    let split = lo + q_cum[lo..hi].partition_point(|&q| q < c);
    let below = c * (split - lo) as f64 - (prefix[split] - prefix[lo]);
    let above = (prefix[hi] - prefix[split]) - c * (hi - split) as f64;
    below + above
}

/// l-diversity and t-closeness of column `sensitive` over the classes of `qi`.
pub fn diversity(table: &Table, qi: &[usize], sensitive: usize) -> DiversityReport {
    let n = table.rows;
    let col = &table.columns[sensitive];
    let cls = classes(table, qi);
    let (sens, domain, ordered) = sensitive_ids(col);
    // Global distribution.
    let mut global = vec![0u64; domain.max(1)];
    for &s in &sens {
        global[s as usize] += 1;
    }
    let values = global.iter().filter(|&&c| c > 0).count() as u64;
    let nf = n.max(1) as f64;
    let q: Vec<f64> = global.iter().map(|&c| c as f64 / nf).collect();
    // Cumulative global distribution and its prefix sums, for the ordered EMD.
    let mut q_cum = Vec::with_capacity(q.len());
    let mut acc = 0.0;
    for &x in &q {
        acc += x;
        q_cum.push(acc);
    }
    let mut prefix = Vec::with_capacity(q.len() + 1);
    prefix.push(0.0);
    for &x in &q_cum {
        prefix.push(prefix.last().copied().unwrap_or(0.0) + x);
    }
    // Sort rows by (class, sensitive id).
    let mut pairs: Vec<u64> = (0..n)
        .map(|i| (u64::from(cls.id[i]) << 32) | u64::from(sens[i]))
        .collect();
    pairs.sort_unstable();
    let mut rep = DiversityReport {
        sensitive: col.name.clone(),
        values,
        distinct_l: u32::MAX,
        entropy_l: f64::INFINITY,
        homogeneous_classes: 0,
        homogeneous_rows: 0,
        homogeneous_row_share: 0.0,
        homogeneous_rows_k2: 0,
        share_below_l2: 0.0,
        share_below_l3: 0.0,
        distance: if ordered {
            GroundDistance::Ordered
        } else {
            GroundDistance::Equal
        },
        t_max: 0.0,
        t_mean: 0.0,
    };
    let m = domain.max(1);
    let mut below2 = 0u64;
    let mut below3 = 0u64;
    let mut t_weighted = 0.0;
    let mut i = 0usize;
    let mut support: Vec<(u32, u32)> = Vec::new();
    while i < pairs.len() {
        let class = pairs[i] >> 32;
        support.clear();
        let start = i;
        while i < pairs.len() && pairs[i] >> 32 == class {
            let s = pairs[i] as u32;
            let run = i;
            while i < pairs.len() && pairs[i] >> 32 == class && pairs[i] as u32 == s {
                i += 1;
            }
            support.push((s, (i - run) as u32));
        }
        let size = (i - start) as f64;
        let l = support.len() as u32;
        rep.distinct_l = rep.distinct_l.min(l);
        let h: f64 = support
            .iter()
            .map(|&(_, c)| {
                let p = f64::from(c) / size;
                -p * p.ln()
            })
            .sum();
        rep.entropy_l = rep.entropy_l.min(h.exp());
        if l == 1 {
            rep.homogeneous_classes += 1;
            rep.homogeneous_rows += size as u64;
            if size >= 2.0 {
                rep.homogeneous_rows_k2 += size as u64;
            }
        }
        if l < 2 {
            below2 += size as u64;
        }
        if l < 3 {
            below3 += size as u64;
        }
        let t = if ordered {
            if m <= 1 {
                0.0
            } else {
                // sum_{i=0}^{m-2} |P_i - Q_i| / (m - 1), with P a step function
                // that only changes at the class's support.
                let mut total = 0.0;
                let mut p_cum = 0.0;
                let mut at = 0usize;
                for &(s, c) in &support {
                    let s = s as usize;
                    total += abs_dev_range(p_cum, &q_cum, &prefix, at, s.min(m - 1));
                    p_cum += f64::from(c) / size;
                    at = s.min(m - 1);
                }
                total += abs_dev_range(p_cum, &q_cum, &prefix, at, m - 1);
                total / (m - 1) as f64
            }
        } else {
            // Total variation: 1/2 sum |p - q|, visiting only the support.
            let on: f64 = support
                .iter()
                .map(|&(s, c)| {
                    let p = f64::from(c) / size;
                    (p - q[s as usize]).abs() - q[s as usize]
                })
                .sum();
            f64::midpoint(on, 1.0)
        };
        let t = t.clamp(0.0, 1.0);
        rep.t_max = rep.t_max.max(t);
        t_weighted += t * size;
    }
    if n == 0 {
        rep.distinct_l = 0;
        rep.entropy_l = 0.0;
    } else {
        rep.homogeneous_row_share = rep.homogeneous_rows as f64 / nf;
        rep.share_below_l2 = below2 as f64 / nf;
        rep.share_below_l3 = below3 as f64 / nf;
        rep.t_mean = t_weighted / nf;
    }
    rep
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::{BuildOptions, TableBuilder};
    use proptest::prelude::*;
    use std::collections::{BTreeMap, HashMap};

    fn build(rows: &[(u8, u8, i32)], sens_text: bool, cap: usize) -> Table {
        let mut b = TableBuilder::new(
            &["a", "b", "s"],
            BuildOptions {
                dict_cap: cap,
                ..BuildOptions::default()
            },
        );
        for &(x, y, s) in rows {
            let sv = if sens_text {
                format!("v{s}")
            } else {
                s.to_string()
            };
            b.push_record([
                format!("a{x}").as_bytes(),
                format!("b{y}").as_bytes(),
                sv.as_bytes(),
            ]);
        }
        b.finish()
    }

    /// Straightforward reference, dense over the whole domain.
    fn naive(rows: &[(u8, u8, i32)], ordered: bool) -> (u32, f64, f64, f64, u64) {
        let n = rows.len() as f64;
        let mut domain: Vec<i32> = rows.iter().map(|r| r.2).collect();
        domain.sort_unstable();
        domain.dedup();
        let idx: HashMap<i32, usize> = domain.iter().enumerate().map(|(i, &v)| (v, i)).collect();
        let m = domain.len();
        let mut q = vec![0.0; m];
        for r in rows {
            q[idx[&r.2]] += 1.0 / n;
        }
        let mut groups: BTreeMap<(u8, u8), Vec<i32>> = BTreeMap::new();
        for r in rows {
            groups.entry((r.0, r.1)).or_default().push(r.2);
        }
        let (mut l_min, mut e_min, mut t_max, mut t_mean, mut homog) =
            (u32::MAX, f64::INFINITY, 0f64, 0f64, 0u64);
        for vals in groups.values() {
            let size = vals.len() as f64;
            let mut p = vec![0.0; m];
            for v in vals {
                p[idx[v]] += 1.0 / size;
            }
            let l = p.iter().filter(|&&x| x > 0.0).count() as u32;
            l_min = l_min.min(l);
            if l == 1 {
                homog += vals.len() as u64;
            }
            let h: f64 = p.iter().filter(|&&x| x > 0.0).map(|&x| -x * x.ln()).sum();
            e_min = e_min.min(h.exp());
            let t = if ordered {
                if m <= 1 {
                    0.0
                } else {
                    let mut acc = 0.0;
                    let mut total = 0.0;
                    for i in 0..m - 1 {
                        acc += p[i] - q[i];
                        total += f64::abs(acc);
                    }
                    total / (m - 1) as f64
                }
            } else {
                0.5 * p.iter().zip(&q).map(|(a, b)| (a - b).abs()).sum::<f64>()
            };
            t_max = t_max.max(t);
            t_mean += t * size / n;
        }
        (l_min, e_min, t_max, t_mean, homog)
    }

    proptest! {
        #[test]
        fn matches_reference(
            rows in proptest::collection::vec((0u8..3, 0u8..3, -5i32..6), 1..150),
            text in any::<bool>(),
            cap in prop_oneof![Just(3usize), Just(1000usize)],
        ) {
            let t = build(&rows, text, cap);
            let got = diversity(&t, &[0, 1], 2);
            let ordered = !text;
            let (l, e, tmax, tmean, homog) = naive(&rows, ordered);
            prop_assert_eq!(got.distance == GroundDistance::Ordered, ordered);
            prop_assert_eq!(got.distinct_l, l);
            prop_assert!((got.entropy_l - e).abs() < 1e-9);
            prop_assert!((got.t_max - tmax).abs() < 1e-9, "{} vs {}", got.t_max, tmax);
            prop_assert!((got.t_mean - tmean).abs() < 1e-9);
            prop_assert_eq!(got.homogeneous_rows, homog);
            prop_assert!(got.entropy_l <= f64::from(got.distinct_l) + 1e-9);
        }
    }

    /// The worked example in Li, Li and Venkatasubramanian 2007, section 4:
    /// salaries 3k..11k, class {3k, 4k, 5k} has ordered EMD 0.375 and class
    /// {6k, 8k, 11k} has 0.167.
    #[test]
    fn t_closeness_paper_example() {
        let salaries = [3, 4, 5, 6, 8, 11, 7, 9, 10];
        let class = [0, 0, 0, 1, 1, 1, 2, 2, 2];
        let rows: Vec<(u8, u8, i32)> = salaries
            .iter()
            .zip(class)
            .map(|(&s, c)| (c, 0u8, s))
            .collect();
        let (_, _, tmax, _, _) = naive(&rows, true);
        assert!((tmax - 0.375).abs() < 1e-12);
        let t = build(&rows, false, 1000);
        let got = diversity(&t, &[0, 1], 2);
        assert!((got.t_max - 0.375).abs() < 1e-12);
        // Second class alone.
        let two: Vec<(u8, u8, i32)> = rows
            .iter()
            .map(|&(c, _, s)| (u8::from(c == 1), 0, s))
            .collect();
        let t2 = build(&two, false, 1000);
        let d2 = diversity(&t2, &[0, 1], 2);
        // Classes: {6,8,11} (0.1667) and the other six values.
        let (_, _, tmax2, _, _) = naive(&two, true);
        assert!((d2.t_max - tmax2).abs() < 1e-12);
        let only: Vec<(u8, u8, i32)> = vec![(1, 0, 6), (1, 0, 8), (1, 0, 11)];
        let _ = only;
        let p = [
            0.0,
            0.0,
            0.0,
            1.0 / 3.0,
            0.0,
            1.0 / 3.0,
            0.0,
            0.0,
            1.0 / 3.0,
        ];
        let mut acc = 0.0;
        let mut total = 0.0;
        for x in p.iter().take(8) {
            acc += x - 1.0 / 9.0;
            total += f64::abs(acc);
        }
        assert!((total / 8.0 - 0.1667).abs() < 1e-3);
    }
}
