//! The audit: profile columns, pick quasi-identifiers, measure.

use crate::classes::{class_stats, ClassStats, KeyKind};
use crate::detect::{profile, ColumnProfile, FindingKind};
use crate::diversity::{diversity, DiversityReport};
use crate::estimate::{estimate, Model, PopulationEstimate};
use crate::infer::ColType;
use crate::lattice::{search, SearchOptions, SearchResult};
use crate::table::Table;
use serde::Serialize;

#[derive(Debug, Clone, Default)]
pub struct AuditOptions {
    /// Quasi-identifier columns. `None`: every column that is not sensitive,
    /// excluded, constant or a direct identifier.
    pub qi: Option<Vec<String>>,
    pub sensitive: Vec<String>,
    pub exclude: Vec<String>,
    /// The file is a sample of this fraction of the population.
    pub sampling_fraction: Option<f64>,
    /// Alternatively, the population size.
    pub population: Option<f64>,
    pub search: SearchOptions,
    pub skip_search: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct BelowK {
    pub k: u32,
    pub rows: u64,
    pub share: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Bucket {
    pub label: String,
    pub classes: u64,
    pub rows: u64,
    pub share: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct WhatIf {
    pub sampling_fraction: f64,
    pub population_unique_share: f64,
    pub model: Model,
}

#[derive(Debug, Clone, Serialize)]
pub struct Headline {
    pub quasi_identifiers: Vec<String>,
    /// `"given"` or `"default"`.
    pub chosen_by: &'static str,
    pub unique_rows: u64,
    pub unique_share: f64,
    /// The k of k-anonymity.
    pub min_k: u32,
    pub classes: u64,
    pub median_class_size: u32,
    /// Mean over rows of 1 / (class size).
    pub mean_row_risk: f64,
    pub below: Vec<BelowK>,
    pub class_sizes: Vec<Bucket>,
    pub keys: KeyKind,
    pub population: PopulationEstimate,
    /// The same file read as a sample at other fractions. Present only when
    /// no sampling fraction was given.
    pub what_if: Vec<WhatIf>,
}

#[derive(Debug, Clone, Default)]
pub struct Policy {
    pub min_k: Option<u32>,
    pub max_unique: Option<f64>,
    pub max_population_unique: Option<f64>,
    /// `(k, share)`: at most `share` of rows in classes smaller than `k`.
    pub max_below: Option<(u32, f64)>,
    pub no_direct_identifiers: bool,
    pub min_l: Option<u32>,
    pub max_t: Option<f64>,
}

impl Policy {
    pub fn is_empty(&self) -> bool {
        self.min_k.is_none()
            && self.max_unique.is_none()
            && self.max_population_unique.is_none()
            && self.max_below.is_none()
            && !self.no_direct_identifiers
            && self.min_l.is_none()
            && self.max_t.is_none()
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct PolicyOutcome {
    pub passed: bool,
    pub violations: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub tool: &'static str,
    pub version: &'static str,
    pub source: String,
    pub rows: u64,
    pub column_count: usize,
    pub ragged_rows: u64,
    pub headline: Headline,
    pub direct_identifiers: Vec<String>,
    /// Columns whose names suggest a sensitive attribute and were not nominated.
    pub possibly_sensitive: Vec<String>,
    pub columns: Vec<ColumnProfile>,
    pub search: Option<SearchResult>,
    pub sensitive: Vec<DiversityReport>,
    pub notes: Vec<String>,
    pub policy: Option<PolicyOutcome>,
}

pub fn resolve(table: &Table, names: &[String]) -> Result<Vec<usize>, String> {
    names
        .iter()
        .map(|n| {
            table
                .column_index(n)
                .ok_or_else(|| format!("no column named {n:?}"))
        })
        .collect()
}

fn buckets(s: &ClassStats) -> Vec<Bucket> {
    let edges: [(u32, u32, &str); 8] = [
        (1, 1, "1"),
        (2, 2, "2"),
        (3, 4, "3-4"),
        (5, 9, "5-9"),
        (10, 19, "10-19"),
        (20, 49, "20-49"),
        (50, 99, "50-99"),
        (100, u32::MAX, "100+"),
    ];
    edges
        .iter()
        .map(|&(lo, hi, label)| {
            let (mut classes, mut rows) = (0u64, 0u64);
            for &(size, count) in &s.fof {
                if size >= lo && size <= hi {
                    classes += count;
                    rows += u64::from(size) * count;
                }
            }
            Bucket {
                label: label.to_string(),
                classes,
                rows,
                share: if s.rows == 0 {
                    0.0
                } else {
                    rows as f64 / s.rows as f64
                },
            }
        })
        .collect()
}

/// Build the headline for one quasi-identifier set.
pub fn headline(table: &Table, qi: &[usize], chosen_by: &'static str, pi: Option<f64>) -> Headline {
    let s = class_stats(table, qi);
    let population = estimate(&s, pi.unwrap_or(1.0));
    let what_if = if pi.is_none() && s.uniques() > 0 {
        [0.5, 0.1, 0.01]
            .iter()
            .map(|&f| {
                let e = estimate(&s, f);
                WhatIf {
                    sampling_fraction: f,
                    population_unique_share: e.population_unique_share,
                    model: e.model,
                }
            })
            .collect()
    } else {
        Vec::new()
    };
    Headline {
        quasi_identifiers: qi.iter().map(|&c| table.columns[c].name.clone()).collect(),
        chosen_by,
        unique_rows: s.uniques(),
        unique_share: s.unique_share(),
        min_k: s.min_k(),
        classes: s.classes,
        median_class_size: s.median_row_class(),
        mean_row_risk: s.mean_row_risk(),
        below: [2u32, 3, 5, 10, 20]
            .iter()
            .map(|&k| BelowK {
                k,
                rows: s.rows_below(k),
                share: s.share_below(k),
            })
            .collect(),
        class_sizes: buckets(&s),
        keys: s.keys,
        population,
        what_if,
    }
}

/// Run the audit.
pub fn audit(table: &Table, source: &str, opts: &AuditOptions) -> Result<Report, String> {
    let n = table.rows;
    let profiles: Vec<ColumnProfile> = {
        #[cfg(feature = "parallel")]
        {
            use rayon::prelude::*;
            table.columns.par_iter().map(|c| profile(c, n)).collect()
        }
        #[cfg(not(feature = "parallel"))]
        {
            table.columns.iter().map(|c| profile(c, n)).collect()
        }
    };
    let sensitive = resolve(table, &opts.sensitive)?;
    let exclude = resolve(table, &opts.exclude)?;
    let pi = match (opts.sampling_fraction, opts.population) {
        (Some(f), _) => {
            if !(f > 0.0 && f <= 1.0) {
                return Err("the sampling fraction must be in (0, 1]".into());
            }
            Some(f)
        }
        (None, Some(p)) => {
            if !(p >= n as f64) {
                return Err("the population cannot be smaller than the file".into());
            }
            Some(if p > 0.0 { n as f64 / p } else { 1.0 })
        }
        (None, None) => None,
    };
    let direct: Vec<usize> = (0..profiles.len())
        .filter(|&i| profiles[i].is_direct_identifier() && !exclude.contains(&i))
        .collect();
    let (qi, chosen_by) = match &opts.qi {
        Some(names) => {
            let mut q = resolve(table, names)?;
            q.sort_unstable();
            q.dedup();
            (q, "given")
        }
        None => (
            (0..profiles.len())
                .filter(|i| {
                    !sensitive.contains(i)
                        && !exclude.contains(i)
                        && !direct.contains(i)
                        && profiles[*i].ty != ColType::Empty
                        && profiles[*i].distinct + u64::from(profiles[*i].missing > 0) > 1
                })
                .collect(),
            "default",
        ),
    };
    let head = headline(table, &qi, chosen_by, pi);
    let search_result =
        (!opts.skip_search && !qi.is_empty()).then(|| search(table, &qi, &opts.search));
    let sens_reports: Vec<DiversityReport> = sensitive
        .iter()
        .filter(|s| !qi.contains(s))
        .map(|&s| diversity(table, &qi, s))
        .collect();
    let mut notes: Vec<String> = Vec::new();
    if table.ragged_rows > 0 {
        notes.push(format!(
            "{} rows had a different number of fields than the header; missing fields were read as missing values and surplus fields ignored.",
            table.ragged_rows
        ));
    }
    for p in &profiles {
        if !p.detection_complete {
            notes.push(format!(
                "Column {:?} outgrew its dictionary and is held in compact form; pattern detection saw only the values before the switch{}.",
                p.name,
                if p.invalid > 0 {
                    format!(", and {} later cells did not parse and were read as missing", p.invalid)
                } else {
                    String::new()
                }
            ));
        }
        if p.has(FindingKind::HeaderLooksLikeData) {
            notes.push(format!(
                "The header {:?} looks like a data value. If the file has no header row, rerun with --no-header.",
                p.name
            ));
        }
    }
    if head.keys == KeyKind::Hashed {
        notes.push(format!(
            "Classes were formed on 64-bit fingerprints of the combined values. The chance that any two distinct combinations collided is below {:.1e}.",
            (n as f64) * (n as f64) / 2f64.powi(65)
        ));
    }
    if opts.qi.is_none() && !direct.is_empty() {
        notes.push(
            "Direct identifiers were left out of the quasi-identifier set: each identifies a row on its own, and the question that remains is what the other columns do once they are removed.".into(),
        );
    }
    if sensitive.iter().any(|s| qi.contains(s)) {
        notes.push("A column was given as both quasi-identifier and sensitive; it was treated as a quasi-identifier.".into());
    }
    let possibly_sensitive = (0..profiles.len())
        .filter(|i| profiles[*i].has(FindingKind::NameSuggestsSensitive) && !sensitive.contains(i))
        .map(|i| profiles[i].name.clone())
        .collect();
    Ok(Report {
        tool: "howunique",
        version: env!("CARGO_PKG_VERSION"),
        source: source.to_string(),
        rows: n as u64,
        column_count: table.columns.len(),
        ragged_rows: table.ragged_rows,
        headline: head,
        direct_identifiers: direct.iter().map(|&i| profiles[i].name.clone()).collect(),
        possibly_sensitive,
        columns: profiles,
        search: search_result,
        sensitive: sens_reports,
        notes,
        policy: None,
    })
}

/// Check a report against a policy.
pub fn apply_policy(report: &mut Report, policy: &Policy) {
    if policy.is_empty() {
        return;
    }
    let h = &report.headline;
    let mut v: Vec<String> = Vec::new();
    if let Some(k) = policy.min_k {
        if h.min_k < k {
            v.push(format!("k is {}, policy requires at least {k}", h.min_k));
        }
    }
    if let Some(m) = policy.max_unique {
        if h.unique_share > m {
            v.push(format!(
                "{:.4}% of rows are unique, policy allows {:.4}%",
                h.unique_share * 100.0,
                m * 100.0
            ));
        }
    }
    if let Some(m) = policy.max_population_unique {
        if h.population.population_unique_share > m {
            v.push(format!(
                "estimated population uniqueness is {:.4}%, policy allows {:.4}%",
                h.population.population_unique_share * 100.0,
                m * 100.0
            ));
        }
    }
    if let Some((k, share)) = policy.max_below {
        // Recompute from the bucket list when k is not one of the defaults.
        let got = h.below.iter().find(|b| b.k == k).map(|b| b.share);
        if let Some(got) = got {
            if got > share {
                v.push(format!(
                    "{:.4}% of rows are in groups smaller than {k}, policy allows {:.4}%",
                    got * 100.0,
                    share * 100.0
                ));
            }
        } else {
            v.push(format!(
                "policy refers to k = {k}, which is not one of the reported thresholds (2, 3, 5, 10, 20)"
            ));
        }
    }
    if policy.no_direct_identifiers && !report.direct_identifiers.is_empty() {
        v.push(format!(
            "direct identifiers present: {}",
            report.direct_identifiers.join(", ")
        ));
    }
    for d in &report.sensitive {
        if let Some(l) = policy.min_l {
            if d.distinct_l < l {
                v.push(format!(
                    "{}: distinct l-diversity is {}, policy requires at least {l}",
                    d.sensitive, d.distinct_l
                ));
            }
        }
        if let Some(t) = policy.max_t {
            if d.t_max > t {
                v.push(format!(
                    "{}: t-closeness is {:.3}, policy allows {t:.3}",
                    d.sensitive, d.t_max
                ));
            }
        }
    }
    if (policy.min_l.is_some() || policy.max_t.is_some()) && report.sensitive.is_empty() {
        v.push("policy sets l or t but no sensitive column was nominated".into());
    }
    report.policy = Some(PolicyOutcome {
        passed: v.is_empty(),
        violations: v,
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::{read_csv, CsvOptions};
    use crate::synth::{write_csv, Kind, SynthOptions};

    fn patients(rows: u64) -> Table {
        let mut v = Vec::new();
        write_csv(
            &mut v,
            &SynthOptions {
                kind: Kind::Patients,
                rows,
                population: rows * 20,
                seed: 3,
            },
        )
        .unwrap();
        read_csv(&v[..], &CsvOptions::default()).unwrap()
    }

    #[test]
    fn default_audit_of_synthetic_patients() {
        let t = patients(3000);
        let opts = AuditOptions {
            sensitive: vec!["diagnosis".into()],
            ..AuditOptions::default()
        };
        let r = audit(&t, "patients.csv", &opts).unwrap();
        assert_eq!(r.rows, 3000);
        assert_eq!(
            r.direct_identifiers,
            vec!["record_id".to_string(), "admitted_at".to_string()]
        );
        assert!(!r
            .headline
            .quasi_identifiers
            .contains(&"record_id".to_string()));
        assert!(!r
            .headline
            .quasi_identifiers
            .contains(&"diagnosis".to_string()));
        assert_eq!(r.headline.chosen_by, "default");
        assert!(r.headline.unique_share > 0.9);
        assert_eq!(r.headline.min_k, 1);
        assert_eq!(r.sensitive.len(), 1);
        assert_eq!(r.headline.what_if.len(), 3);
        // Estimated population uniqueness shrinks with the sampling fraction.
        let w = &r.headline.what_if;
        assert!(w[0].population_unique_share >= w[2].population_unique_share);
        let s = r.search.as_ref().unwrap();
        assert!(s.complete);
        assert!(!s.minimal.is_empty());
        let total: u64 = r.headline.class_sizes.iter().map(|b| b.rows).sum();
        assert_eq!(total, 3000);
        // The JSON carries no cell values: spot-check with a known value.
        let json = serde_json::to_string(&r).unwrap();
        let first_id = t.columns[0].render(0).unwrap();
        assert!(!json.contains(&first_id));
        assert!(!json.contains("retail"));
    }

    #[test]
    fn given_quasi_identifiers_and_policy() {
        let t = patients(3000);
        let opts = AuditOptions {
            qi: Some(vec!["sex".into(), "age".into()]),
            sensitive: vec!["diagnosis".into()],
            sampling_fraction: Some(0.05),
            ..AuditOptions::default()
        };
        let mut r = audit(&t, "x", &opts).unwrap();
        assert_eq!(
            r.headline.quasi_identifiers,
            vec!["age".to_string(), "sex".to_string()]
        );
        assert!(r.headline.what_if.is_empty());
        assert!((r.headline.population.sampling_fraction - 0.05).abs() < 1e-12);
        apply_policy(
            &mut r,
            &Policy {
                min_k: Some(1000),
                no_direct_identifiers: true,
                max_t: Some(0.0),
                ..Policy::default()
            },
        );
        let p = r.policy.unwrap();
        assert!(!p.passed);
        assert_eq!(p.violations.len(), 3);
        let mut ok = audit(&t, "x", &opts).unwrap();
        apply_policy(
            &mut ok,
            &Policy {
                min_k: Some(1),
                ..Policy::default()
            },
        );
        assert!(ok.policy.as_ref().unwrap().passed);
        let mut none = audit(&t, "x", &opts).unwrap();
        apply_policy(&mut none, &Policy::default());
        assert!(none.policy.is_none());
    }

    #[test]
    fn bad_arguments() {
        let t = patients(100);
        let bad = AuditOptions {
            qi: Some(vec!["nope".into()]),
            ..AuditOptions::default()
        };
        assert!(audit(&t, "x", &bad).unwrap_err().contains("nope"));
        let bad = AuditOptions {
            sampling_fraction: Some(1.5),
            ..AuditOptions::default()
        };
        assert!(audit(&t, "x", &bad).is_err());
        let bad = AuditOptions {
            population: Some(10.0),
            ..AuditOptions::default()
        };
        assert!(audit(&t, "x", &bad).is_err());
    }
}
