//! Remediation, measured: what each change does to k, and a search for the
//! cheapest set of changes that reaches a target k.
//!
//! The search space is the product of the column ladders from
//! [`crate::generalise`] (full-domain generalisation in the sense of Samarati
//! 2001), plus suppression of whole rows up to a budget. A node's loss is
//!
//! ```text
//! L = (1 - s) * G + s
//! ```
//!
//! where G is the mean NCP of the chosen rungs over the quasi-identifier
//! columns and s the share of rows that must be suppressed for every remaining
//! class to have at least k rows. Since L >= G and G is known without touching
//! the data, nodes are visited in order of G (uniform-cost search over the
//! lattice) and the search stops when the next G is no better than the best L
//! found. At that point the answer is optimal for this loss over this lattice.
//! If the evaluation cap is hit first, the best plan so far is returned and
//! marked as not proven optimal.
//!
//! Reaching k this way is k-anonymity. It is not a privacy guarantee; see the
//! README.

use crate::classes::{class_stats_of, classes_of, ClassStats};
use crate::generalise::{Ladder, Level, Rule};
use crate::table::{Column, Table};
use serde::Serialize;
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashSet};

#[derive(Debug, Clone)]
pub struct RemedyOptions {
    pub target_k: u32,
    /// Largest share of rows that may be suppressed.
    pub max_suppression: f64,
    /// Cap on lattice nodes grouped.
    pub max_evals: usize,
}

impl Default for RemedyOptions {
    fn default() -> Self {
        RemedyOptions {
            target_k: 5,
            max_suppression: 0.02,
            max_evals: 400,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq)]
pub struct Snapshot {
    pub min_k: u32,
    pub unique_share: f64,
    /// Share of rows in classes smaller than the target k.
    pub share_below_target: f64,
    pub classes: u64,
}

impl Snapshot {
    fn of(s: &ClassStats, k: u32) -> Self {
        Snapshot {
            min_k: s.min_k(),
            unique_share: s.unique_share(),
            share_below_target: s.share_below(k),
            classes: s.classes,
        }
    }
}

/// The measured effect of one change applied alone.
#[derive(Debug, Clone, Serialize)]
pub struct SingleEffect {
    pub column: String,
    pub change: String,
    pub ncp: f64,
    pub after: Snapshot,
}

#[derive(Debug, Clone, Serialize)]
pub struct Change {
    pub column: String,
    pub change: String,
    #[serde(flatten)]
    pub rule: Rule,
    pub ncp: f64,
    #[serde(skip)]
    pub col: usize,
    #[serde(skip)]
    pub level: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub target_k: u32,
    /// Changes to make. Columns not listed stay as they are.
    pub changes: Vec<Change>,
    pub suppressed_rows: u64,
    pub suppressed_share: f64,
    /// Mean NCP of the generalisation over the quasi-identifier columns.
    pub generalisation_loss: f64,
    /// `(1 - s) * G + s`.
    pub loss: f64,
    pub after: Snapshot,
    /// k after the suppressed rows are removed.
    pub k_after_suppression: u32,
    /// The search finished: nothing cheaper exists in the lattice.
    pub proven_optimal: bool,
    /// Rung chosen per quasi-identifier column, aligned with the ladders.
    #[serde(skip)]
    pub node: Vec<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Remedy {
    pub target_k: u32,
    pub max_suppression: f64,
    pub before: Snapshot,
    /// Every single change, measured alone, most effective first.
    pub single_changes: Vec<SingleEffect>,
    /// `None` when even the top of the lattice does not reach the target
    /// (only possible when the table has fewer than k rows).
    pub plan: Option<Plan>,
    pub lattice_nodes: f64,
    pub nodes_evaluated: u64,
}

struct Cache<'a> {
    table: &'a Table,
    ladders: &'a [Ladder],
    cols: Vec<Vec<Option<Option<Cow<'a, Column>>>>>,
}

impl<'a> Cache<'a> {
    fn new(table: &'a Table, ladders: &'a [Ladder]) -> Self {
        Cache {
            table,
            ladders,
            cols: ladders.iter().map(|l| vec![None; l.levels.len()]).collect(),
        }
    }

    fn ensure(&mut self, i: usize, level: usize) {
        if self.cols[i][level].is_none() {
            let lad = &self.ladders[i];
            let src = &self.table.columns[lad.col];
            self.cols[i][level] = Some(lad.levels[level].column(src));
        }
    }

    fn columns(&mut self, node: &[usize]) -> Vec<&Column> {
        for (i, &lv) in node.iter().enumerate() {
            self.ensure(i, lv);
        }
        node.iter()
            .enumerate()
            .filter_map(|(i, &lv)| self.cols[i][lv].as_ref().and_then(|c| c.as_deref()))
            .collect()
    }

    fn stats(&mut self, node: &[usize]) -> ClassStats {
        let rows = self.table.rows;
        let cols = self.columns(node);
        class_stats_of(&cols, rows)
    }
}

#[derive(PartialEq)]
struct Node {
    g: f64,
    levels: Vec<usize>,
}

impl Eq for Node {}

impl Ord for Node {
    fn cmp(&self, other: &Self) -> Ordering {
        // Min-heap on g, ties broken deterministically.
        other
            .g
            .total_cmp(&self.g)
            .then_with(|| other.levels.cmp(&self.levels))
    }
}

impl PartialOrd for Node {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn mean_ncp(ladders: &[Ladder], node: &[usize]) -> f64 {
    if ladders.is_empty() {
        return 0.0;
    }
    node.iter()
        .zip(ladders)
        .map(|(&lv, l)| l.levels[lv].ncp)
        .sum::<f64>()
        / ladders.len() as f64
}

fn level(ladders: &[Ladder], i: usize, lv: usize) -> &Level {
    &ladders[i].levels[lv]
}

/// Measure single changes and search for the cheapest plan reaching the target.
pub fn remedy(table: &Table, ladders: &[Ladder], opts: &RemedyOptions) -> Remedy {
    let n = table.rows;
    let k = opts.target_k.max(1);
    let mut cache = Cache::new(table, ladders);
    let root: Vec<usize> = vec![0; ladders.len()];
    let before_stats = cache.stats(&root);
    let before = Snapshot::of(&before_stats, k);
    // Single changes.
    let mut singles: Vec<SingleEffect> = Vec::new();
    for (i, lad) in ladders.iter().enumerate() {
        for lv in 1..lad.levels.len() {
            let mut node = root.clone();
            node[i] = lv;
            let s = cache.stats(&node);
            singles.push(SingleEffect {
                column: lad.column.clone(),
                change: lad.levels[lv].label.clone(),
                ncp: lad.levels[lv].ncp,
                after: Snapshot::of(&s, k),
            });
        }
    }
    singles.sort_by(|a, b| {
        a.after
            .share_below_target
            .total_cmp(&b.after.share_below_target)
            .then(a.ncp.total_cmp(&b.ncp))
    });
    let lattice_nodes: f64 = ladders.iter().map(|l| l.levels.len() as f64).product();
    // Uniform-cost search.
    let mut heap = BinaryHeap::new();
    let mut seen: HashSet<Vec<usize>> = HashSet::new();
    heap.push(Node {
        g: 0.0,
        levels: root.clone(),
    });
    seen.insert(root);
    let mut best: Option<(f64, Vec<usize>, ClassStats, u64)> = None;
    let mut evals = 0u64;
    let mut proven = false;
    while let Some(Node { g, levels }) = heap.pop() {
        if best.as_ref().is_some_and(|b| g >= b.0) {
            proven = true;
            break;
        }
        if evals as usize >= opts.max_evals {
            break;
        }
        let s = cache.stats(&levels);
        evals += 1;
        let suppressed = s.rows_below(k);
        let share = if n == 0 {
            0.0
        } else {
            suppressed as f64 / n as f64
        };
        // A plan that suppresses everything is not a plan.
        let feasible = share <= opts.max_suppression && (suppressed as usize) < n.max(1);
        if feasible || n == 0 {
            let loss = (1.0 - share) * g + share;
            if best.as_ref().is_none_or(|b| loss < b.0) {
                best = Some((loss, levels.clone(), s, suppressed));
            }
        }
        for i in 0..levels.len() {
            if levels[i] + 1 < ladders[i].levels.len() {
                let mut next = levels.clone();
                next[i] += 1;
                if seen.insert(next.clone()) {
                    heap.push(Node {
                        g: mean_ncp(ladders, &next),
                        levels: next,
                    });
                }
            }
        }
    }
    if heap.is_empty() && best.is_some() {
        proven = true;
    }
    if best.is_none() && evals as usize >= opts.max_evals && !ladders.is_empty() {
        // Cap hit before anything feasible was found: fall back to a greedy
        // climb, always taking the single step that removes most small-class
        // rows per unit of loss.
        let mut node: Vec<usize> = vec![0; ladders.len()];
        loop {
            let s = cache.stats(&node);
            let suppressed = s.rows_below(k);
            let share = suppressed as f64 / n.max(1) as f64;
            if share <= opts.max_suppression && (suppressed as usize) < n.max(1) {
                let g = mean_ncp(ladders, &node);
                best = Some(((1.0 - share) * g + share, node.clone(), s, suppressed));
                break;
            }
            let mut pick: Option<(f64, usize)> = None;
            for i in 0..node.len() {
                if node[i] + 1 >= ladders[i].levels.len() {
                    continue;
                }
                let mut next = node.clone();
                next[i] += 1;
                let gain = suppressed.saturating_sub(cache.stats(&next).rows_below(k)) as f64;
                let cost =
                    (level(ladders, i, next[i]).ncp - level(ladders, i, node[i]).ncp).max(1e-9);
                let score = (gain + 1.0) / cost;
                if pick.is_none_or(|p| score > p.0) {
                    pick = Some((score, i));
                }
            }
            match pick {
                Some((_, i)) => node[i] += 1,
                None => break,
            }
        }
    }
    let plan = best.map(|(loss, node, s, suppressed)| {
        let changes = node
            .iter()
            .enumerate()
            .filter(|&(_, &lv)| lv > 0)
            .map(|(i, &lv)| {
                let l = level(ladders, i, lv);
                Change {
                    column: ladders[i].column.clone(),
                    change: l.label.clone(),
                    rule: l.rule.clone(),
                    ncp: l.ncp,
                    col: ladders[i].col,
                    level: lv,
                }
            })
            .collect();
        let k_after = s
            .fof
            .iter()
            .map(|&(size, _)| size)
            .find(|&size| size >= k)
            .unwrap_or(0);
        Plan {
            target_k: k,
            changes,
            suppressed_rows: suppressed,
            suppressed_share: if n == 0 {
                0.0
            } else {
                suppressed as f64 / n as f64
            },
            generalisation_loss: mean_ncp(ladders, &node),
            loss,
            after: Snapshot::of(&s, k),
            k_after_suppression: k_after,
            proven_optimal: proven,
            node,
        }
    });
    Remedy {
        target_k: k,
        max_suppression: opts.max_suppression,
        before,
        single_changes: singles,
        plan,
        lattice_nodes,
        nodes_evaluated: evals,
    }
}

/// Rows the plan suppresses: `true` where the row's class is below the target.
pub fn suppression_mask(table: &Table, ladders: &[Ladder], plan: &Plan) -> Vec<bool> {
    let mut cache = Cache::new(table, ladders);
    let cols = cache.columns(&plan.node);
    let cls = classes_of(&cols, table.rows);
    cls.id
        .iter()
        .map(|&c| cls.sizes[c as usize] < plan.target_k)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::profile;
    use crate::generalise::ladder;
    use crate::table::{BuildOptions, TableBuilder};
    use proptest::prelude::*;

    fn table(rows: &[(u32, u32, &str)]) -> Table {
        let mut b = TableBuilder::new(&["age", "zip", "sex"], BuildOptions::default());
        for &(a, z, s) in rows {
            b.push_record([
                a.to_string().as_bytes(),
                format!("Z{z:04}").as_bytes(),
                s.as_bytes(),
            ]);
        }
        b.finish()
    }

    fn ladders(t: &Table, qi: &[usize]) -> Vec<Ladder> {
        qi.iter()
            .map(|&c| {
                let p = profile(&t.columns[c], t.rows);
                ladder(&t.columns[c], c, &p.inference, p.distinct, t.rows)
            })
            .collect()
    }

    /// Exhaustive optimum over the whole lattice.
    fn brute(t: &Table, lads: &[Ladder], k: u32, max_s: f64) -> Option<f64> {
        let mut best: Option<f64> = None;
        let mut node = vec![0usize; lads.len()];
        let mut cache = Cache::new(t, lads);
        loop {
            let s = cache.stats(&node);
            let sup = s.rows_below(k);
            let share = sup as f64 / t.rows as f64;
            if share <= max_s && (sup as usize) < t.rows {
                let loss = (1.0 - share) * mean_ncp(lads, &node) + share;
                if best.is_none_or(|b| loss < b) {
                    best = Some(loss);
                }
            }
            let mut i = 0;
            loop {
                if i == node.len() {
                    return best;
                }
                node[i] += 1;
                if node[i] < lads[i].levels.len() {
                    break;
                }
                node[i] = 0;
                i += 1;
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(60))]
        #[test]
        fn search_is_optimal_and_plan_holds(
            raw in proptest::collection::vec((18u32..60, 0u32..30, any::<bool>()), 8..90),
            k in 2u32..5,
            max_s in prop_oneof![Just(0.0f64), Just(0.1), Just(0.3)],
        ) {
            let rows: Vec<(u32, u32, &str)> = raw.iter().map(|&(a, z, s)| (a, z, if s { "F" } else { "M" })).collect();
            let t = table(&rows);
            let lads = ladders(&t, &[0, 1, 2]);
            let opts = RemedyOptions { target_k: k, max_suppression: max_s, max_evals: 100_000 };
            let r = remedy(&t, &lads, &opts);
            let want = brute(&t, &lads, k, max_s);
            match (&r.plan, want) {
                (Some(p), Some(w)) => {
                    prop_assert!(p.proven_optimal);
                    prop_assert!((p.loss - w).abs() < 1e-9, "{} vs {}", p.loss, w);
                    prop_assert!(p.suppressed_share <= max_s + 1e-12);
                    // The plan delivers: after suppression every class has >= k rows.
                    let mask = suppression_mask(&t, &lads, p);
                    prop_assert_eq!(mask.iter().filter(|&&m| m).count() as u64, p.suppressed_rows);
                    let keep: Vec<u32> = (0..t.rows as u32).filter(|&i| !mask[i as usize]).collect();
                    let mut cache = Cache::new(&t, &lads);
                    let cols: Vec<Column> = cache.columns(&p.node).iter().map(|c| c.gather(&keep)).collect();
                    let refs: Vec<&Column> = cols.iter().collect();
                    let after = class_stats_of(&refs, keep.len());
                    prop_assert!(after.min_k() >= k, "k after = {}", after.min_k());
                    prop_assert_eq!(after.min_k(), p.k_after_suppression);
                }
                (None, None) => {}
                (a, b) => prop_assert!(false, "plan {:?} vs brute {:?}", a.is_some(), b),
            }
        }

        /// Climbing any ladder never increases the number of rows in small classes.
        #[test]
        fn generalising_never_hurts(
            raw in proptest::collection::vec((18u32..60, 0u32..30, any::<bool>()), 8..90),
        ) {
            let rows: Vec<(u32, u32, &str)> = raw.iter().map(|&(a, z, s)| (a, z, if s { "F" } else { "M" })).collect();
            let t = table(&rows);
            // Nested rungs only: number bins of widths 1-2-5-10 are not all
            // nested, so compare each rung against the raw column.
            let lads = ladders(&t, &[0, 1, 2]);
            let mut cache = Cache::new(&t, &lads);
            let base = cache.stats(&[0, 0, 0]);
            for i in 0..3 {
                for lv in 1..lads[i].levels.len() {
                    let mut node = vec![0; 3];
                    node[i] = lv;
                    let s = cache.stats(&node);
                    prop_assert!(s.uniques() <= base.uniques());
                    prop_assert!(s.rows_below(5) <= base.rows_below(5));
                    prop_assert!(s.min_k() >= base.min_k());
                }
            }
        }
    }

    #[test]
    fn already_anonymous_needs_nothing() {
        let rows: Vec<(u32, u32, &str)> = (0..40).map(|i| (30 + i % 2, 1, "F")).collect();
        let t = table(&rows);
        let lads = ladders(&t, &[0, 1, 2]);
        let r = remedy(&t, &lads, &RemedyOptions::default());
        let p = r.plan.unwrap();
        assert!(p.changes.is_empty());
        assert_eq!(p.loss, 0.0);
        assert!(p.proven_optimal);
        assert_eq!(r.nodes_evaluated, 1);
    }

    #[test]
    fn eval_cap_falls_back_to_greedy() {
        let rows: Vec<(u32, u32, &str)> = (0..300)
            .map(|i| (18 + i % 50, i * 7 % 200, if i % 2 == 0 { "F" } else { "M" }))
            .collect();
        let t = table(&rows);
        let lads = ladders(&t, &[0, 1, 2]);
        let r = remedy(
            &t,
            &lads,
            &RemedyOptions {
                target_k: 5,
                max_suppression: 0.0,
                max_evals: 3,
            },
        );
        let p = r.plan.unwrap();
        assert!(!p.proven_optimal);
        assert!(p.after.min_k >= 5);
    }
}
