//! Equivalence classes: rows that agree on a set of columns.
//!
//! Every statistic in this crate that mentions k is derived from the
//! frequency-of-frequencies table computed here: for each class size j, the
//! number of classes of that size.

use crate::table::{Codes, ColData, Column, Table};
use serde::Serialize;

/// Largest key space counted with a direct array.
const DIRECT_LIMIT: u64 = 1 << 24;

/// How class keys were formed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum KeyKind {
    /// Mixed-radix keys over dictionary codes, or a single column's values.
    /// No collisions are possible.
    Exact,
    /// 64-bit fingerprints of the combined values. Two different combinations
    /// collide with probability below n^2 / 2^65.
    Hashed,
}

/// Class sizes for one column set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ClassStats {
    pub rows: u64,
    pub classes: u64,
    /// `(size, number of classes of that size)`, ascending by size.
    pub fof: Vec<(u32, u64)>,
    pub keys: KeyKind,
}

impl ClassStats {
    /// Rows that share their combination with nobody.
    pub fn uniques(&self) -> u64 {
        self.count_of(1)
    }

    /// Number of classes of exactly `size` rows.
    pub fn count_of(&self, size: u32) -> u64 {
        self.fof
            .binary_search_by_key(&size, |&(s, _)| s)
            .map_or(0, |i| self.fof[i].1)
    }

    pub fn unique_share(&self) -> f64 {
        if self.rows == 0 {
            0.0
        } else {
            self.uniques() as f64 / self.rows as f64
        }
    }

    /// The k of k-anonymity: the smallest class. Zero for an empty table.
    pub fn min_k(&self) -> u32 {
        self.fof.first().map_or(0, |&(s, _)| s)
    }

    pub fn max_class(&self) -> u32 {
        self.fof.last().map_or(0, |&(s, _)| s)
    }

    /// Rows in classes smaller than `k`.
    pub fn rows_below(&self, k: u32) -> u64 {
        self.fof
            .iter()
            .take_while(|&&(s, _)| s < k)
            .map(|&(s, c)| u64::from(s) * c)
            .sum()
    }

    pub fn share_below(&self, k: u32) -> f64 {
        if self.rows == 0 {
            0.0
        } else {
            self.rows_below(k) as f64 / self.rows as f64
        }
    }

    /// The class size of the median row.
    pub fn median_row_class(&self) -> u32 {
        let half = self.rows.div_ceil(2);
        let mut acc = 0u64;
        for &(s, c) in &self.fof {
            acc += u64::from(s) * c;
            if acc >= half {
                return s;
            }
        }
        0
    }

    /// Mean over rows of 1/(class size). Equals classes/rows. This is the
    /// expected success rate of an attacker who picks one row from the
    /// matching class at random, for a target known to be in the data.
    pub fn mean_row_risk(&self) -> f64 {
        if self.rows == 0 {
            0.0
        } else {
            self.classes as f64 / self.rows as f64
        }
    }

    pub fn from_sizes<I: IntoIterator<Item = u32>>(sizes: I, keys: KeyKind) -> Self {
        let mut v: Vec<u32> = sizes.into_iter().filter(|&s| s > 0).collect();
        v.sort_unstable();
        let mut fof: Vec<(u32, u64)> = Vec::new();
        let mut rows = 0u64;
        for s in &v {
            rows += u64::from(*s);
            match fof.last_mut() {
                Some((size, c)) if size == s => *c += 1,
                _ => fof.push((*s, 1)),
            }
        }
        ClassStats {
            rows,
            classes: v.len() as u64,
            fof,
            keys,
        }
    }
}

#[inline]
fn fmix(mut z: u64) -> u64 {
    z ^= z >> 33;
    z = z.wrapping_mul(0xff51_afd7_ed55_8ccd);
    z ^= z >> 33;
    z = z.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    z ^ (z >> 33)
}

/// Mix one more symbol into a running 64-bit key.
#[inline]
pub fn combine(h: u64, x: u64) -> u64 {
    fmix(h.rotate_left(23) ^ fmix(x.wrapping_add(0x9e37_79b9_7f4a_7c15)))
}

fn for_each_symbol(col: &Column, keys: &mut [u64], f: impl Fn(u64, u64) -> u64) {
    match &col.data {
        ColData::Dict { codes, .. } => match codes {
            Codes::U8(v) => keys
                .iter_mut()
                .zip(v)
                .for_each(|(k, &c)| *k = f(*k, u64::from(c))),
            Codes::U16(v) => keys
                .iter_mut()
                .zip(v)
                .for_each(|(k, &c)| *k = f(*k, u64::from(c))),
            Codes::U32(v) => keys
                .iter_mut()
                .zip(v)
                .for_each(|(k, &c)| *k = f(*k, u64::from(c))),
        },
        ColData::Wide { vals, .. } => keys.iter_mut().zip(vals).for_each(|(k, &c)| *k = f(*k, c)),
    }
}

/// Size of the mixed-radix key space, if every column is a dictionary column
/// and the product fits in 64 bits.
fn radix_product(cols: &[&Column]) -> Option<u64> {
    let mut p: u64 = 1;
    for c in cols {
        p = p.checked_mul(c.radix()?)?;
    }
    Some(p)
}

fn pick<'a>(table: &'a Table, cols: &[usize]) -> Vec<&'a Column> {
    cols.iter().map(|&c| &table.columns[c]).collect()
}

/// One key per row such that equal rows on `cols` have equal keys.
pub fn row_keys(table: &Table, cols: &[usize]) -> (Vec<u64>, KeyKind) {
    row_keys_of(&pick(table, cols), table.rows)
}

/// [`row_keys`] over borrowed columns of `rows` rows each.
pub fn row_keys_of(cols: &[&Column], rows: usize) -> (Vec<u64>, KeyKind) {
    let mut keys = vec![0u64; rows];
    if cols.is_empty() {
        return (keys, KeyKind::Exact);
    }
    if radix_product(cols).is_some() {
        for c in cols {
            let radix = c.radix().unwrap_or(1);
            for_each_symbol(c, &mut keys, |k, s| k * radix + s);
        }
        return (keys, KeyKind::Exact);
    }
    if let [only] = cols {
        for_each_symbol(only, &mut keys, |_, s| s);
        return (keys, KeyKind::Exact);
    }
    for c in cols {
        for_each_symbol(c, &mut keys, combine);
    }
    (keys, KeyKind::Hashed)
}

fn sort_keys(keys: &mut [u64]) {
    #[cfg(feature = "parallel")]
    {
        use rayon::prelude::*;
        if keys.len() >= 1 << 16 {
            keys.par_sort_unstable();
            return;
        }
    }
    keys.sort_unstable();
}

fn fof_from_counts(counts: impl Iterator<Item = u32>) -> (Vec<(u32, u64)>, u64) {
    // Class sizes are usually small; count those in an array, the rest sorted.
    const SMALL: usize = 4096;
    let mut small = vec![0u64; SMALL];
    let mut large: Vec<u32> = Vec::new();
    let mut classes = 0u64;
    for c in counts {
        if c == 0 {
            continue;
        }
        classes += 1;
        if (c as usize) < SMALL {
            small[c as usize] += 1;
        } else {
            large.push(c);
        }
    }
    let mut fof: Vec<(u32, u64)> = small
        .iter()
        .enumerate()
        .filter(|&(_, &n)| n > 0)
        .map(|(s, &n)| (s as u32, n))
        .collect();
    large.sort_unstable();
    for s in large {
        match fof.last_mut() {
            Some((size, c)) if *size == s => *c += 1,
            _ => fof.push((s, 1)),
        }
    }
    (fof, classes)
}

/// Run lengths of a sorted slice.
fn runs(sorted: &[u64]) -> impl Iterator<Item = u32> + '_ {
    let mut i = 0usize;
    std::iter::from_fn(move || {
        if i >= sorted.len() {
            return None;
        }
        let k = sorted[i];
        let start = i;
        while i < sorted.len() && sorted[i] == k {
            i += 1;
        }
        Some((i - start) as u32)
    })
}

/// Class sizes of `table` grouped on `cols`.
pub fn class_stats(table: &Table, cols: &[usize]) -> ClassStats {
    class_stats_of(&pick(table, cols), table.rows)
}

/// [`class_stats`] over borrowed columns of `rows` rows each.
pub fn class_stats_of(cols: &[&Column], n: usize) -> ClassStats {
    if n == 0 {
        return ClassStats {
            rows: 0,
            classes: 0,
            fof: Vec::new(),
            keys: KeyKind::Exact,
        };
    }
    if let Some(p) = radix_product(cols) {
        if p <= DIRECT_LIMIT && (p as usize) <= n.saturating_mul(8).max(1 << 16) {
            let mut counts = vec![0u32; p as usize];
            let (keys, _) = row_keys_of(cols, n);
            for k in keys {
                counts[k as usize] += 1;
            }
            let (fof, classes) = fof_from_counts(counts.into_iter());
            return ClassStats {
                rows: n as u64,
                classes,
                fof,
                keys: KeyKind::Exact,
            };
        }
    }
    let (mut keys, kind) = row_keys_of(cols, n);
    sort_keys(&mut keys);
    let (fof, classes) = fof_from_counts(runs(&keys));
    ClassStats {
        rows: n as u64,
        classes,
        fof,
        keys: kind,
    }
}

/// Dense class ids per row, with the size of each class.
#[derive(Debug, Clone)]
pub struct Classes {
    pub id: Vec<u32>,
    pub sizes: Vec<u32>,
    pub keys: KeyKind,
}

impl Classes {
    pub fn stats(&self) -> ClassStats {
        ClassStats::from_sizes(self.sizes.iter().copied(), self.keys)
    }
}

/// Assign each row the id of its equivalence class on `cols`.
pub fn classes(table: &Table, cols: &[usize]) -> Classes {
    classes_of(&pick(table, cols), table.rows)
}

/// [`classes`] over borrowed columns of `rows` rows each.
pub fn classes_of(cols: &[&Column], rows: usize) -> Classes {
    let (keys, kind) = row_keys_of(cols, rows);
    let (id, sizes) = dense_ids(&keys);
    Classes {
        id,
        sizes,
        keys: kind,
    }
}

/// Map arbitrary keys to dense ids `0..classes`, returning ids and class sizes.
pub fn dense_ids(keys: &[u64]) -> (Vec<u32>, Vec<u32>) {
    let n = keys.len();
    let mut order: Vec<u32> = (0..n as u32).collect();
    #[cfg(feature = "parallel")]
    {
        use rayon::prelude::*;
        if n >= 1 << 16 {
            order.par_sort_unstable_by_key(|&i| keys[i as usize]);
        } else {
            order.sort_unstable_by_key(|&i| keys[i as usize]);
        }
    }
    #[cfg(not(feature = "parallel"))]
    order.sort_unstable_by_key(|&i| keys[i as usize]);
    let mut id = vec![0u32; n];
    let mut sizes: Vec<u32> = Vec::new();
    let mut prev: Option<u64> = None;
    for &row in &order {
        let k = keys[row as usize];
        if prev != Some(k) {
            sizes.push(0);
            prev = Some(k);
        }
        let last = sizes.len() - 1;
        sizes[last] += 1;
        id[row as usize] = last as u32;
    }
    (id, sizes)
}

#[cfg(test)]
pub(crate) mod testutil {
    use crate::table::{BuildOptions, Table, TableBuilder};

    /// Build a table from small integer cells; each cell is rendered as text.
    pub fn table_from(cells: &[Vec<u8>], width: usize, dict_cap: usize) -> Table {
        let header: Vec<String> = (0..width).map(|i| format!("c{i}")).collect();
        let mut b = TableBuilder::new(
            &header,
            BuildOptions {
                dict_cap,
                ..BuildOptions::default()
            },
        );
        for row in cells {
            let strs: Vec<String> = row.iter().map(|v| format!("v{v}")).collect();
            b.push_record(strs.iter().map(String::as_bytes));
        }
        b.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::table_from;
    use super::*;
    use proptest::prelude::*;
    use std::collections::HashMap;

    fn naive(cells: &[Vec<u8>], cols: &[usize]) -> ClassStats {
        let mut m: HashMap<Vec<u8>, u32> = HashMap::new();
        for row in cells {
            *m.entry(cols.iter().map(|&c| row[c]).collect()).or_insert(0) += 1;
        }
        ClassStats::from_sizes(m.into_values(), KeyKind::Exact)
    }

    fn rows_strategy() -> impl Strategy<Value = (Vec<Vec<u8>>, usize)> {
        (1usize..=5).prop_flat_map(|w| {
            (
                proptest::collection::vec(proptest::collection::vec(0u8..6, w), 0..200),
                Just(w),
            )
        })
    }

    proptest! {
        #[test]
        fn matches_naive_grouping((cells, w) in rows_strategy(), mask in 0u32..32, cap in prop_oneof![Just(2usize), Just(1000usize)]) {
            let cols: Vec<usize> = (0..w).filter(|c| mask & (1 << c) != 0).collect();
            let t = table_from(&cells, w, cap);
            let got = class_stats(&t, &cols);
            let want = naive(&cells, &cols);
            prop_assert_eq!(got.rows, want.rows);
            prop_assert_eq!(got.classes, want.classes);
            prop_assert_eq!(&got.fof, &want.fof);
            // The dense-id path agrees with the histogram path.
            let cl = classes(&t, &cols);
            prop_assert_eq!(cl.stats().fof, want.fof);
            for (i, a) in cells.iter().enumerate() {
                for (j, b) in cells.iter().enumerate() {
                    let same = cols.iter().all(|&c| a[c] == b[c]);
                    prop_assert_eq!(cl.id[i] == cl.id[j], same);
                }
                prop_assert_eq!(cl.sizes[cl.id[i] as usize] as usize,
                    cells.iter().filter(|b| cols.iter().all(|&c| a[c] == b[c])).count());
            }
        }

        #[test]
        fn fof_identities((cells, w) in rows_strategy()) {
            let t = table_from(&cells, w, 1000);
            let all: Vec<usize> = (0..w).collect();
            let s = class_stats(&t, &all);
            let rows: u64 = s.fof.iter().map(|&(j, c)| u64::from(j) * c).sum();
            let classes: u64 = s.fof.iter().map(|&(_, c)| c).sum();
            prop_assert_eq!(rows, cells.len() as u64);
            prop_assert_eq!(classes, s.classes);
            prop_assert_eq!(s.rows_below(1), 0);
            prop_assert_eq!(s.rows_below(2), s.uniques());
            prop_assert_eq!(s.rows_below(u32::MAX), s.rows);
            if !cells.is_empty() {
                prop_assert!(s.min_k() >= 1);
                prop_assert!(s.rows_below(s.min_k()) == 0);
            }
        }

        /// Adding a column can only split classes: uniques and class count
        /// never go down, and k never goes up.
        #[test]
        fn refinement_is_monotone((cells, w) in rows_strategy(), mask in 0u32..32, extra in 0usize..5) {
            let cols: Vec<usize> = (0..w).filter(|c| mask & (1 << c) != 0).collect();
            let extra = extra % w;
            let mut more = cols.clone();
            if !more.contains(&extra) { more.push(extra); }
            let t = table_from(&cells, w, 1000);
            let a = class_stats(&t, &cols);
            let b = class_stats(&t, &more);
            prop_assert!(b.uniques() >= a.uniques());
            prop_assert!(b.classes >= a.classes);
            prop_assert!(b.min_k() <= a.min_k());
            for k in [2u32, 3, 5, 10] {
                prop_assert!(b.rows_below(k) >= a.rows_below(k));
            }
        }
    }

    #[test]
    fn empty_column_set_is_one_class() {
        let t = table_from(&[vec![1], vec![2], vec![3]], 1, 100);
        let s = class_stats(&t, &[]);
        assert_eq!(s.fof, vec![(3, 1)]);
        assert_eq!(s.min_k(), 3);
    }

    #[test]
    fn median_row_class() {
        let s = ClassStats::from_sizes([1, 1, 4], KeyKind::Exact);
        assert_eq!(s.median_row_class(), 4);
        let s = ClassStats::from_sizes([1, 1, 1, 2], KeyKind::Exact);
        assert_eq!(s.median_row_class(), 1);
    }
}
