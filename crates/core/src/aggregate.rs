//! Checks for a table of counts, and differentially private release.
//!
//! A table of counts is not safe because it is a table of counts. Three
//! things are checked here.
//!
//! * **Small cells.** A count of 1 or 2 describes one or two people.
//! * **Suppression that can be undone.** If a small cell is blanked but the
//!   row total is published, the cell is the total minus its neighbours. This
//!   module finds every blanked cell that follows from published totals by
//!   repeated subtraction. It does not compute the tighter bounds that linear
//!   programming would give.
//! * **Differencing.** Two tables, each harmless, whose cell-by-cell
//!   difference is a small count: this week against last week, everyone
//!   against everyone over 18. Also the one-table version: a total minus one
//!   category leaves a small remainder.

use crate::classes::{classes, dense_ids};
use crate::dp::{release_counts, DpError, Entropy, ReleaseSpec, Released};
use crate::infer;
use crate::table::{ColData, Table};
use serde::Serialize;
use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell {
    Count(u64),
    Suppressed,
}

/// Read the count column. `Err` names the first problem without quoting data.
pub fn read_counts(table: &Table, col: usize) -> Result<Vec<Cell>, String> {
    let column = &table.columns[col];
    let mut out = Vec::with_capacity(table.rows);
    match &column.data {
        ColData::Dict { codes, dict } => {
            let parsed: Vec<Option<Cell>> = (0..dict.len() as u32)
                .map(|c| {
                    if c == 0 {
                        return Some(Cell::Suppressed);
                    }
                    let v = dict.get(c);
                    if let Some(i) = infer::parse_int(v) {
                        return u64::try_from(i).ok().map(Cell::Count);
                    }
                    if let Some(f) = infer::parse_float(v) {
                        if f >= 0.0 && f.fract() == 0.0 && f < 1e15 {
                            return Some(Cell::Count(f as u64));
                        }
                        return None;
                    }
                    let lower = v.to_ascii_lowercase();
                    let marker = matches!(
                        lower.as_slice(),
                        b"*" | b"x"
                            | b"s"
                            | b"c"
                            | b"-"
                            | b".."
                            | b"..."
                            | b"suppressed"
                            | b"redacted"
                            | b"masked"
                    ) || lower.starts_with(b"<");
                    marker.then_some(Cell::Suppressed)
                })
                .collect();
            for i in 0..codes.len() {
                match parsed[codes.get(i) as usize] {
                    Some(c) => out.push(c),
                    None => {
                        return Err(format!(
                            "row {} of the count column is neither a non-negative whole number nor a suppression marker",
                            i + 1
                        ))
                    }
                }
            }
        }
        ColData::Wide { .. } => {
            for i in 0..table.rows {
                match column.render(i) {
                    None => out.push(Cell::Suppressed),
                    Some(s) => match s.parse::<u64>() {
                        Ok(c) => out.push(Cell::Count(c)),
                        Err(_) => {
                            return Err(format!(
                                "row {} of the count column is not a non-negative whole number",
                                i + 1
                            ))
                        }
                    },
                }
            }
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize)]
pub struct CellsReport {
    pub dimensions: Vec<String>,
    pub count_column: String,
    pub cells: u64,
    /// Cells below this are small.
    pub threshold: u64,
    pub zero_cells: u64,
    /// Published counts in `[1, threshold)`.
    pub small_cells: u64,
    pub smallest_nonzero: Option<u64>,
    /// People counted in small cells.
    pub rows_in_small_cells: u64,
    pub suppressed_cells: u64,
    /// Dimensions that carry a total level ("Total", "All", ...).
    pub dimensions_with_totals: Vec<String>,
    /// Suppressed cells whose exact value follows from published totals.
    pub recoverable_suppressed: u64,
    /// Of those, the ones that turn out to be small.
    pub recoverable_small: u64,
    /// Published (total, cell) pairs whose difference is in `[1, threshold)`:
    /// the rest of the line is a small group.
    pub small_complements: u64,
    /// Lines where the published total differs from the sum of its parts.
    pub inconsistent_totals: u64,
    /// Rows with the same dimension values as an earlier row.
    pub duplicate_keys: u64,
}

fn is_total(v: &str) -> bool {
    matches!(
        v.trim().to_ascii_lowercase().as_str(),
        "total"
            | "all"
            | "sum"
            | "overall"
            | "any"
            | "totals"
            | "grand total"
            | "(all)"
            | "*all*"
            | "_total"
    )
}

/// Check a table of counts. `dims` are the dimension columns.
pub fn check_cells(
    table: &Table,
    dims: &[usize],
    count_col: usize,
    threshold: u64,
) -> Result<CellsReport, String> {
    let cells = read_counts(table, count_col)?;
    let n = table.rows;
    // Dense value ids per dimension, and which id is the total level.
    let mut ids: Vec<Vec<u32>> = Vec::new();
    let mut total_id: Vec<Option<u32>> = Vec::new();
    for &d in dims {
        let col = &table.columns[d];
        let (keys, _) = crate::classes::row_keys(table, &[d]);
        let (id, _) = dense_ids(&keys);
        let mut tot = None;
        for (i, &v) in id.iter().enumerate() {
            if col.render(i).is_some_and(|s| is_total(&s)) {
                tot = Some(v);
                break;
            }
        }
        ids.push(id);
        total_id.push(tot);
    }
    let mut rep = CellsReport {
        dimensions: dims
            .iter()
            .map(|&d| table.columns[d].name.clone())
            .collect(),
        count_column: table.columns[count_col].name.clone(),
        cells: n as u64,
        threshold,
        zero_cells: 0,
        small_cells: 0,
        smallest_nonzero: None,
        rows_in_small_cells: 0,
        suppressed_cells: 0,
        dimensions_with_totals: dims
            .iter()
            .zip(&total_id)
            .filter(|(_, t)| t.is_some())
            .map(|(&d, _)| table.columns[d].name.clone())
            .collect(),
        recoverable_suppressed: 0,
        recoverable_small: 0,
        small_complements: 0,
        inconsistent_totals: 0,
        duplicate_keys: 0,
    };
    // Interior cells only for the small-cell tally: a total row is not a cell.
    let interior = |i: usize| ids.iter().zip(&total_id).all(|(id, t)| Some(id[i]) != *t);
    for (i, c) in cells.iter().enumerate() {
        match *c {
            Cell::Suppressed => rep.suppressed_cells += 1,
            Cell::Count(0) => rep.zero_cells += 1,
            Cell::Count(v) => {
                if interior(i) {
                    rep.smallest_nonzero = Some(rep.smallest_nonzero.map_or(v, |m| m.min(v)));
                    if v < threshold {
                        rep.small_cells += 1;
                        rep.rows_in_small_cells += v;
                    }
                }
            }
        }
    }
    // Index rows by full key.
    let key_of = |i: usize| -> Vec<u32> { ids.iter().map(|id| id[i]).collect() };
    let mut index: HashMap<Vec<u32>, usize> = HashMap::with_capacity(n);
    for i in 0..n {
        if index.insert(key_of(i), i).is_some() {
            rep.duplicate_keys += 1;
        }
    }
    // Lines: for each dimension with a total, group rows by the other dims.
    let mut value: Vec<Option<u64>> = cells
        .iter()
        .map(|c| match c {
            Cell::Count(v) => Some(*v),
            Cell::Suppressed => None,
        })
        .collect();
    let mut lines: Vec<(usize, Vec<usize>)> = Vec::new(); // (total row, part rows)
    for (d, tot) in total_id.iter().enumerate() {
        let Some(tot) = *tot else { continue };
        let mut groups: HashMap<Vec<u32>, (Option<usize>, Vec<usize>)> = HashMap::new();
        for i in 0..n {
            let mut k = key_of(i);
            let v = k[d];
            k[d] = 0;
            let e = groups.entry(k).or_default();
            if v == tot {
                e.0 = Some(i);
            } else {
                e.1.push(i);
            }
        }
        for (_, (t, parts)) in groups {
            if let Some(t) = t {
                if !parts.is_empty() {
                    lines.push((t, parts));
                }
            }
        }
    }
    lines.sort();
    // Consistency and complements, on published values only.
    for (t, parts) in &lines {
        let Some(total) = value[*t] else { continue };
        if parts.iter().all(|&p| value[p].is_some()) {
            let sum: u64 = parts.iter().filter_map(|&p| value[p]).sum();
            if sum != total {
                rep.inconsistent_totals += 1;
            }
        }
        if parts.len() >= 2 {
            for &p in parts {
                if let Some(v) = value[p] {
                    let rest = total.saturating_sub(v);
                    if rest >= 1 && rest < threshold {
                        rep.small_complements += 1;
                    }
                }
            }
        }
    }
    // Undo suppression by repeated subtraction until nothing changes.
    let published: Vec<bool> = value.iter().map(Option::is_some).collect();
    loop {
        let mut changed = false;
        for (t, parts) in &lines {
            let unknown: Vec<usize> = parts
                .iter()
                .copied()
                .filter(|&p| value[p].is_none())
                .collect();
            let known: u64 = parts.iter().filter_map(|&p| value[p]).sum();
            match (value[*t], unknown.as_slice()) {
                (Some(total), [one]) => {
                    if let Some(v) = total.checked_sub(known) {
                        value[*one] = Some(v);
                        changed = true;
                    }
                }
                (None, []) => {
                    value[*t] = Some(known);
                    changed = true;
                }
                _ => {}
            }
        }
        if !changed {
            break;
        }
    }
    for i in 0..n {
        if !published[i] {
            if let Some(v) = value[i] {
                rep.recoverable_suppressed += 1;
                if v < threshold {
                    rep.recoverable_small += 1;
                }
            }
        }
    }
    Ok(rep)
}

#[derive(Debug, Clone, Serialize)]
pub struct DifferencingReport {
    pub shared_dimensions: Vec<String>,
    pub cells_compared: u64,
    pub threshold: u64,
    /// Cells whose two published counts differ by 1 to threshold - 1.
    pub small_differences: u64,
    /// Of those, differences of exactly 1.
    pub differences_of_one: u64,
    /// Cells present in only one of the two tables with a small count.
    pub small_unmatched: u64,
}

fn sums_by_key(t: &Table, cols: &[usize], cells: &[Cell]) -> HashMap<String, Option<u64>> {
    let mut sums: HashMap<String, Option<u64>> = HashMap::new();
    for (i, cell) in cells.iter().enumerate() {
        let mut k = String::new();
        for &c in cols {
            k.push_str(&t.columns[c].render(i).unwrap_or_default());
            k.push('\u{1f}');
        }
        let e = sums.entry(k).or_insert(Some(0));
        *e = match (*e, cell) {
            (Some(s), Cell::Count(v)) => Some(s + v),
            _ => None,
        };
    }
    sums
}

/// Compare two count tables cell by cell on the dimensions they share.
pub fn check_differencing(
    a: &Table,
    a_count: usize,
    b: &Table,
    b_count: usize,
    threshold: u64,
) -> Result<DifferencingReport, String> {
    let shared: Vec<(usize, usize)> = a
        .columns
        .iter()
        .enumerate()
        .filter(|&(i, _)| i != a_count)
        .filter_map(|(i, c)| {
            b.columns
                .iter()
                .position(|d| d.name == c.name)
                .filter(|&j| j != b_count)
                .map(|j| (i, j))
        })
        .collect();
    if shared.is_empty() {
        return Err("the two tables share no dimension column names".into());
    }
    let ca = read_counts(a, a_count)?;
    let cb = read_counts(b, b_count)?;
    let acols: Vec<usize> = shared.iter().map(|p| p.0).collect();
    let bcols: Vec<usize> = shared.iter().map(|p| p.1).collect();
    // Sum counts per shared key (a table may have further dimensions).
    let sums_a = sums_by_key(a, &acols, &ca);
    let sums_b = sums_by_key(b, &bcols, &cb);
    let mut rep = DifferencingReport {
        shared_dimensions: acols.iter().map(|&c| a.columns[c].name.clone()).collect(),
        cells_compared: 0,
        threshold,
        small_differences: 0,
        differences_of_one: 0,
        small_unmatched: 0,
    };
    for (k, va) in &sums_a {
        match (va, sums_b.get(k)) {
            (Some(x), Some(Some(y))) => {
                rep.cells_compared += 1;
                let d = x.abs_diff(*y);
                if d >= 1 && d < threshold {
                    rep.small_differences += 1;
                    if d == 1 {
                        rep.differences_of_one += 1;
                    }
                }
            }
            (Some(x), None) if *x >= 1 && *x < threshold => rep.small_unmatched += 1,
            _ => {}
        }
    }
    for (k, vb) in &sums_b {
        if let (Some(y), false) = (vb, sums_a.contains_key(k)) {
            if *y >= 1 && *y < threshold {
                rep.small_unmatched += 1;
            }
        }
    }
    Ok(rep)
}

/// A histogram ready for release: one row of dimension values per cell.
#[derive(Debug, Clone)]
pub struct Histogram {
    pub dimensions: Vec<String>,
    pub keys: Vec<Vec<String>>,
    pub counts: Vec<u64>,
    /// Rows left out by contribution bounding.
    pub rows_dropped: u64,
    /// Largest number of rows any one contributor had before bounding.
    pub max_rows_per_contributor: Option<u64>,
}

/// Every combination of the per-dimension value lists, in order.
fn cross_product(domains: &[Vec<String>]) -> Vec<Vec<String>> {
    let mut out: Vec<Vec<String>> = vec![Vec::new()];
    for d in domains {
        let mut next = Vec::with_capacity(out.len() * d.len());
        for prefix in &out {
            for v in d {
                let mut k = prefix.clone();
                k.push(v.clone());
                next.push(k);
            }
        }
        out = next;
    }
    out
}

/// Count rows per group, optionally keeping at most `max_contribution` rows
/// per value of `user_col` (the first ones in file order). With
/// `full_domain`, every combination of the observed values of each dimension
/// becomes a cell, including empty ones.
pub fn histogram(
    table: &Table,
    dims: &[usize],
    user_col: Option<usize>,
    max_contribution: u64,
    full_domain: bool,
) -> Result<Histogram, String> {
    let n = table.rows;
    let mut keep = vec![true; n];
    let mut dropped = 0u64;
    let mut max_rows = None;
    if let Some(u) = user_col {
        let cl = classes(table, &[u]);
        max_rows = cl.sizes.iter().copied().max().map(u64::from);
        let mut seen = vec![0u64; cl.sizes.len()];
        for i in 0..n {
            let c = cl.id[i] as usize;
            seen[c] += 1;
            if seen[c] > max_contribution {
                keep[i] = false;
                dropped += 1;
            }
        }
    }
    for &d in dims {
        let col = &table.columns[d];
        if matches!(
            col.data,
            ColData::Wide {
                kind: crate::table::WideKind::Hash,
                ..
            }
        ) {
            return Err(format!(
                "column {:?} has too many distinct values to group by",
                col.name
            ));
        }
    }
    let cl = classes(table, dims);
    let mut counts = vec![0u64; cl.sizes.len()];
    let mut rep_row: Vec<Option<usize>> = vec![None; cl.sizes.len()];
    for i in 0..n {
        let c = cl.id[i] as usize;
        if rep_row[c].is_none() {
            rep_row[c] = Some(i);
        }
        if keep[i] {
            counts[c] += 1;
        }
    }
    let render_key = |i: usize| -> Vec<String> {
        dims.iter()
            .map(|&d| table.columns[d].render(i).unwrap_or_default())
            .collect()
    };
    let mut cells: Vec<(Vec<String>, u64)> = rep_row
        .iter()
        .zip(&counts)
        .filter_map(|(r, &c)| r.map(|i| (render_key(i), c)))
        .collect();
    if full_domain {
        let mut domains: Vec<Vec<String>> = Vec::new();
        let mut product: u64 = 1;
        for j in 0..dims.len() {
            let mut vals: Vec<String> = cells.iter().map(|(k, _)| k[j].clone()).collect();
            vals.sort();
            vals.dedup();
            product = product.saturating_mul(vals.len() as u64);
            domains.push(vals);
        }
        if product > 5_000_000 {
            return Err(format!(
                "the full domain has {product} cells; group by fewer or coarser columns"
            ));
        }
        let have: HashMap<Vec<String>, u64> = cells.into_iter().collect();
        cells = cross_product(&domains)
            .into_iter()
            .map(|k| {
                let c = have.get(&k).copied().unwrap_or(0);
                (k, c)
            })
            .collect();
    }
    cells.sort();
    let (keys, counts): (Vec<_>, Vec<_>) = cells.into_iter().unzip();
    Ok(Histogram {
        dimensions: dims
            .iter()
            .map(|&d| table.columns[d].name.clone())
            .collect(),
        keys,
        counts,
        rows_dropped: dropped,
        max_rows_per_contributor: max_rows,
    })
}

/// Release a histogram with discrete Laplace noise.
pub fn release_histogram<E: Entropy>(
    hist: &Histogram,
    spec: &ReleaseSpec,
    rng: &mut E,
) -> Result<Released, DpError> {
    release_counts(&hist.counts, spec, rng)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::table::{BuildOptions, TableBuilder};

    fn table(header: &[&str], rows: &[&[&str]]) -> Table {
        let mut b = TableBuilder::new(header, BuildOptions::default());
        for r in rows {
            b.push_record(r.iter().map(|s| s.as_bytes()));
        }
        b.finish()
    }

    #[test]
    fn small_cells_and_recovery() {
        // Area x category with totals; one cell suppressed in each area.
        let t = table(
            &["area", "category", "n"],
            &[
                &["North", "music", "40"],
                &["North", "dogs", "*"],
                &["North", "traffic", "25"],
                &["North", "Total", "68"],
                &["South", "music", "12"],
                &["South", "dogs", "<5"],
                &["South", "traffic", "<5"],
                &["South", "Total", "20"],
                &["West", "music", "1"],
                &["West", "dogs", "0"],
                &["West", "traffic", "30"],
                &["West", "Total", "31"],
            ],
        );
        let r = check_cells(&t, &[0, 1], 2, 5).unwrap();
        assert_eq!(r.cells, 12);
        assert_eq!(r.suppressed_cells, 3);
        assert_eq!(r.small_cells, 1);
        assert_eq!(r.rows_in_small_cells, 1);
        assert_eq!(r.zero_cells, 1);
        assert_eq!(r.smallest_nonzero, Some(1));
        assert_eq!(r.dimensions_with_totals, vec!["category".to_string()]);
        // North/dogs = 68 - 65 = 3: recoverable and small. South has two
        // unknowns on one line: not recoverable.
        assert_eq!(r.recoverable_suppressed, 1);
        assert_eq!(r.recoverable_small, 1);
        // West: total 31 minus traffic 30 leaves 1.
        assert_eq!(r.small_complements, 1);
        assert_eq!(r.inconsistent_totals, 0);
    }

    #[test]
    fn recovery_chains_across_dimensions() {
        // 2x2 with both margins. Two suppressed cells in the same row are
        // each recovered through their column totals.
        let t = table(
            &["a", "b", "n"],
            &[
                &["x", "p", "*"],
                &["x", "q", "*"],
                &["x", "All", "10"],
                &["y", "p", "7"],
                &["y", "q", "20"],
                &["y", "All", "27"],
                &["All", "p", "10"],
                &["All", "q", "27"],
                &["All", "All", "37"],
            ],
        );
        let r = check_cells(&t, &[0, 1], 2, 5).unwrap();
        assert_eq!(r.suppressed_cells, 2);
        assert_eq!(r.recoverable_suppressed, 2);
        assert_eq!(r.recoverable_small, 1); // x/p = 3
        assert_eq!(r.dimensions_with_totals.len(), 2);
    }

    #[test]
    fn inconsistent_and_bad_input() {
        let t = table(&["a", "n"], &[&["x", "3"], &["y", "4"], &["Total", "9"]]);
        assert_eq!(check_cells(&t, &[0], 1, 5).unwrap().inconsistent_totals, 1);
        let bad = table(&["a", "n"], &[&["x", "three"]]);
        let err = check_cells(&bad, &[0], 1, 5).unwrap_err();
        assert!(!err.contains("three"), "error must not quote data: {err}");
        let neg = table(&["a", "n"], &[&["x", "-3"]]);
        assert!(check_cells(&neg, &[0], 1, 5).is_err());
    }

    #[test]
    fn differencing_between_releases() {
        let week1 = table(
            &["area", "n"],
            &[&["North", "120"], &["South", "45"], &["West", "9"]],
        );
        let week2 = table(
            &["area", "n"],
            &[
                &["North", "121"],
                &["South", "45"],
                &["West", "30"],
                &["East", "2"],
            ],
        );
        let r = check_differencing(&week1, 1, &week2, 1, 5).unwrap();
        assert_eq!(r.cells_compared, 3);
        assert_eq!(r.small_differences, 1);
        assert_eq!(r.differences_of_one, 1);
        assert_eq!(r.small_unmatched, 1);
        let other = table(&["region", "n"], &[&["N", "1"]]);
        assert!(check_differencing(&week1, 1, &other, 1, 5).is_err());
    }

    #[test]
    fn histogram_bounding_and_domain() {
        let t = table(
            &["user", "area", "hour"],
            &[
                &["u1", "N", "1"],
                &["u1", "N", "1"],
                &["u1", "N", "2"],
                &["u2", "S", "1"],
                &["u3", "N", "1"],
            ],
        );
        let h = histogram(&t, &[1, 2], None, 1, false).unwrap();
        assert_eq!(h.keys.len(), 3);
        assert_eq!(h.counts.iter().sum::<u64>(), 5);
        let h = histogram(&t, &[1, 2], Some(0), 1, false).unwrap();
        assert_eq!(h.rows_dropped, 2);
        assert_eq!(h.max_rows_per_contributor, Some(3));
        assert_eq!(h.counts.iter().sum::<u64>(), 3);
        // N/2 keeps its cell with a zero count: u1's only row there was dropped.
        let n2 = h
            .keys
            .iter()
            .position(|k| k == &["N".to_string(), "2".to_string()])
            .unwrap();
        assert_eq!(h.counts[n2], 0);
        let full = histogram(&t, &[1, 2], None, 1, true).unwrap();
        assert_eq!(full.keys.len(), 4);
        let s2 = full
            .keys
            .iter()
            .position(|k| k == &["S".to_string(), "2".to_string()])
            .unwrap();
        assert_eq!(full.counts[s2], 0);
        assert_eq!(full.counts.iter().sum::<u64>(), 5);
    }
}
