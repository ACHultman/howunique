//! Quasi-identifier discovery: which small sets of columns make rows unique.
//!
//! The search walks the subset lattice level by level (all pairs, then all
//! triples, and so on). It relies on one fact, proved by the property tests in
//! `classes.rs`: adding a column can only split classes, so the number of
//! unique rows never goes down. Three prunings follow.
//!
//! 1. A superset of a set that already meets the threshold is not minimal and
//!    is skipped.
//! 2. A set cannot have more classes than (classes of a subset) x (distinct
//!    values of the added column). If that bound is below the threshold the
//!    set is not grouped at all.
//! 3. On large tables each candidate is first grouped on a row sample. A row
//!    that is unique in the full table is unique in any sample containing it,
//!    so the sample's unique share overestimates the full one. A candidate
//!    whose sample share is well below the threshold is skipped; one that
//!    passes is then counted exactly on the full table. The screen is
//!    one-sided and can wrongly skip a true result with probability about
//!    0.1% per candidate (three standard errors).
//!
//! Sampling for quasi-identifier discovery follows Motwani and Xu 2007.

use crate::classes::{class_stats, ClassStats};
use crate::table::Table;
use serde::Serialize;
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct SearchOptions {
    /// Largest column set considered.
    pub max_size: usize,
    /// A set is reported once this share of rows is unique on it.
    pub threshold: f64,
    /// Cap on exact groupings of the full table.
    pub max_evals: usize,
    /// Tables with more rows than this are screened on a sample of this size.
    pub sample_rows: usize,
    pub seed: u64,
}

impl Default for SearchOptions {
    fn default() -> Self {
        SearchOptions {
            max_size: 4,
            threshold: 0.5,
            max_evals: 5000,
            sample_rows: 1 << 20,
            seed: 0x5eed,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Combo {
    /// Column indices, ascending.
    #[serde(skip)]
    pub columns: Vec<usize>,
    pub names: Vec<String>,
    pub unique_share: f64,
    pub uniques: u64,
    pub classes: u64,
    pub min_k: u32,
    pub share_below_5: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct SearchResult {
    /// Minimal sets whose unique share meets the threshold, smallest first.
    pub minimal: Vec<Combo>,
    /// For each size, the most identifying sets that were counted exactly.
    pub top_by_size: Vec<Vec<Combo>>,
    pub threshold: f64,
    pub max_size: usize,
    pub candidates: usize,
    pub evaluated: u64,
    pub skipped_superset: u64,
    pub skipped_by_bound: u64,
    pub skipped_by_sample: u64,
    /// The row sample used for screening, if any.
    pub screen_sample_rows: Option<u64>,
    /// False when the evaluation cap stopped the search early.
    pub complete: bool,
}

struct SplitMix(u64);

impl SplitMix {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

/// `m` distinct row indices chosen uniformly from `0..n`, ascending.
pub fn sample_rows(n: usize, m: usize, seed: u64) -> Vec<u32> {
    if m >= n {
        return (0..n as u32).collect();
    }
    // Selection sampling (Knuth 3.4.2 Algorithm S): one pass, exact size.
    let mut rng = SplitMix(seed);
    let mut out = Vec::with_capacity(m);
    let mut need = m as u64;
    for i in 0..n as u64 {
        if need == 0 {
            break;
        }
        let left = n as u64 - i;
        // Choose with probability need/left. The modulo bias is below 2^-32.
        if rng.next() % left < need {
            out.push(i as u32);
            need -= 1;
        }
    }
    out
}

fn combo(table: &Table, cols: &[usize], s: &ClassStats) -> Combo {
    Combo {
        columns: cols.to_vec(),
        names: cols
            .iter()
            .map(|&c| table.columns[c].name.clone())
            .collect(),
        unique_share: s.unique_share(),
        uniques: s.uniques(),
        classes: s.classes,
        min_k: s.min_k(),
        share_below_5: s.share_below(5),
    }
}

fn is_subset(small: &[usize], big: &[usize]) -> bool {
    small.iter().all(|c| big.binary_search(c).is_ok())
}

/// All `k`-subsets of `items`, in lexicographic order.
fn subsets(items: &[usize], k: usize) -> Vec<Vec<usize>> {
    let mut out = Vec::new();
    let n = items.len();
    if k == 0 || k > n {
        return out;
    }
    let mut idx: Vec<usize> = (0..k).collect();
    loop {
        out.push(idx.iter().map(|&i| items[i]).collect());
        let mut i = k;
        loop {
            if i == 0 {
                return out;
            }
            i -= 1;
            if idx[i] != i + n - k {
                break;
            }
        }
        idx[i] += 1;
        for j in i + 1..k {
            idx[j] = idx[j - 1] + 1;
        }
    }
}

fn eval_many(table: &Table, sets: &[Vec<usize>], parallel: bool) -> Vec<ClassStats> {
    #[cfg(feature = "parallel")]
    if parallel {
        use rayon::prelude::*;
        return sets.par_iter().map(|s| class_stats(table, s)).collect();
    }
    let _ = parallel;
    sets.iter().map(|s| class_stats(table, s)).collect()
}

/// Search the subsets of `candidates` for minimal identifying sets.
pub fn search(table: &Table, candidates: &[usize], opts: &SearchOptions) -> SearchResult {
    let n = table.rows;
    let mut cands: Vec<usize> = candidates.to_vec();
    cands.sort_unstable();
    cands.dedup();
    let max_size = opts.max_size.min(cands.len());
    let need = opts.threshold * n as f64;
    let sampled = n > opts.sample_rows && opts.sample_rows > 0;
    let sample = sampled.then(|| table.gather(&sample_rows(n, opts.sample_rows, opts.seed)));
    let screen_cut = sample.as_ref().map(|s| {
        let m = s.rows as f64;
        let tau = opts.threshold;
        tau - 3.0 * (tau * (1.0 - tau) / m).sqrt()
    });
    let mut res = SearchResult {
        minimal: Vec::new(),
        top_by_size: Vec::new(),
        threshold: opts.threshold,
        max_size,
        candidates: cands.len(),
        evaluated: 0,
        skipped_superset: 0,
        skipped_by_bound: 0,
        skipped_by_sample: 0,
        screen_sample_rows: sample.as_ref().map(|s| s.rows as u64),
        complete: true,
    };
    // Exact class counts of evaluated sets, for the cardinality bound.
    let mut classes_of: HashMap<Vec<usize>, u64> = HashMap::new();
    let mut distinct_of: HashMap<usize, u64> = HashMap::new();
    let mut budget = opts.max_evals as u64;
    for size in 1..=max_size {
        let mut todo: Vec<Vec<usize>> = Vec::new();
        for set in subsets(&cands, size) {
            if res.minimal.iter().any(|m| is_subset(&m.columns, &set)) {
                res.skipped_superset += 1;
                continue;
            }
            if size > 1 {
                // Tightest bound over (subset, added column) splits.
                let mut bound = u64::MAX;
                for (i, &c) in set.iter().enumerate() {
                    let mut sub = set.clone();
                    sub.remove(i);
                    if let (Some(&k), Some(&d)) = (classes_of.get(&sub), distinct_of.get(&c)) {
                        bound = bound.min(k.saturating_mul(d));
                    }
                }
                if (bound as f64) < need {
                    res.skipped_by_bound += 1;
                    continue;
                }
            }
            todo.push(set);
        }
        if let (Some(sample), Some(cut)) = (&sample, screen_cut) {
            if size > 1 {
                let screened = eval_many(sample, &todo, true);
                let before = todo.len();
                todo = todo
                    .into_iter()
                    .zip(screened)
                    .filter(|(_, s)| s.unique_share() >= cut)
                    .map(|(set, _)| set)
                    .collect();
                res.skipped_by_sample += (before - todo.len()) as u64;
            }
        }
        if todo.len() as u64 > budget {
            todo.truncate(budget as usize);
            res.complete = false;
        }
        budget -= todo.len() as u64;
        let stats = eval_many(table, &todo, !sampled);
        res.evaluated += stats.len() as u64;
        let mut level: Vec<Combo> = Vec::with_capacity(stats.len());
        for (set, s) in todo.iter().zip(&stats) {
            if size == 1 {
                // Distinct symbols including the missing one.
                distinct_of.insert(set[0], s.classes);
            }
            classes_of.insert(set.clone(), s.classes);
            let c = combo(table, set, s);
            if n > 0 && s.uniques() as f64 >= need {
                res.minimal.push(c.clone());
            }
            level.push(c);
        }
        level.sort_by(|a, b| {
            b.uniques
                .cmp(&a.uniques)
                .then(b.classes.cmp(&a.classes))
                .then(a.columns.cmp(&b.columns))
        });
        level.truncate(5);
        res.top_by_size.push(level);
        if budget == 0 && size < max_size {
            res.complete = false;
            break;
        }
    }
    res.minimal.sort_by(|a, b| {
        a.columns
            .len()
            .cmp(&b.columns.len())
            .then(b.uniques.cmp(&a.uniques))
            .then(a.columns.cmp(&b.columns))
    });
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::classes::testutil::table_from;
    use proptest::prelude::*;

    /// Minimal threshold-meeting sets by brute force over every subset.
    fn brute(table: &Table, width: usize, threshold: f64) -> Vec<Vec<usize>> {
        let need = threshold * table.rows as f64;
        let mut hits: Vec<Vec<usize>> = Vec::new();
        for mask in 1u32..(1 << width) {
            let set: Vec<usize> = (0..width).filter(|c| mask & (1 << c) != 0).collect();
            if class_stats(table, &set).uniques() as f64 >= need {
                hits.push(set);
            }
        }
        hits.iter()
            .filter(|s| !hits.iter().any(|o| o.len() < s.len() && is_subset(o, s)))
            .cloned()
            .collect()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(200))]
        #[test]
        fn search_equals_brute_force(
            w in 1usize..=6,
            seed_rows in proptest::collection::vec(proptest::collection::vec(0u8..4, 6), 1..120),
            tau in prop_oneof![Just(0.1f64), Just(0.5), Just(0.9), Just(1.0)],
        ) {
            let cells: Vec<Vec<u8>> = seed_rows.iter().map(|r| r[..w].to_vec()).collect();
            let t = table_from(&cells, w, 1000);
            let all: Vec<usize> = (0..w).collect();
            let opts = SearchOptions { max_size: w, threshold: tau, ..SearchOptions::default() };
            let got = search(&t, &all, &opts);
            let mut got_sets: Vec<Vec<usize>> = got.minimal.iter().map(|c| c.columns.clone()).collect();
            got_sets.sort();
            let mut want = brute(&t, w, tau);
            want.sort();
            prop_assert_eq!(got_sets, want);
            prop_assert!(got.complete);
            // Every reported statistic is the exact one.
            for c in &got.minimal {
                let s = class_stats(&t, &c.columns);
                prop_assert_eq!(c.uniques, s.uniques());
                prop_assert_eq!(c.min_k, s.min_k());
            }
        }

        #[test]
        fn row_sample_is_sorted_distinct_and_sized(n in 0usize..5000, m in 0usize..6000, seed in any::<u64>()) {
            let s = sample_rows(n, m, seed);
            prop_assert_eq!(s.len(), m.min(n));
            prop_assert!(s.windows(2).all(|w| w[0] < w[1]));
            prop_assert!(s.iter().all(|&r| (r as usize) < n));
        }
    }

    #[test]
    fn subsets_enumeration() {
        assert_eq!(
            subsets(&[3, 5, 9], 2),
            vec![vec![3, 5], vec![3, 9], vec![5, 9]]
        );
        assert_eq!(subsets(&[1, 2, 3, 4, 5], 3).len(), 10);
        assert_eq!(subsets(&[1], 2), [] as [std::vec::Vec<usize>; 0]);
    }

    /// With screening on, sets that pass are still counted exactly, and a
    /// clear quasi-identifier is found.
    #[test]
    fn sampled_screen_finds_planted_identifier() {
        let n = 6000usize;
        // c0 x c1 is unique (60 x 100); c2 is noise with 3 values.
        let cells: Vec<Vec<u8>> = (0..n)
            .map(|i| vec![(i % 60) as u8, (i / 60) as u8, (i % 3) as u8])
            .collect();
        let t = table_from(&cells, 3, 1000);
        let opts = SearchOptions {
            max_size: 3,
            threshold: 0.9,
            sample_rows: 1000,
            ..SearchOptions::default()
        };
        let r = search(&t, &[0, 1, 2], &opts);
        assert_eq!(r.screen_sample_rows, Some(1000));
        assert_eq!(r.minimal.len(), 1);
        assert_eq!(r.minimal[0].columns, vec![0, 1]);
        assert_eq!(r.minimal[0].uniques, n as u64);
    }

    #[test]
    fn evaluation_cap_is_reported() {
        let cells: Vec<Vec<u8>> = (0..50).map(|i| vec![i % 2, i % 3, i % 5, i % 7]).collect();
        let t = table_from(&cells, 4, 1000);
        let opts = SearchOptions {
            max_size: 4,
            threshold: 1.0,
            max_evals: 5,
            ..SearchOptions::default()
        };
        let r = search(&t, &[0, 1, 2, 3], &opts);
        assert!(!r.complete);
        assert!(r.evaluated <= 5);
    }
}
