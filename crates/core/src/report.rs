//! Rendering: terminal text and a self-contained HTML page.
//!
//! Both lead with one number. Neither contains a cell value from the data;
//! column names do appear, and are escaped in the HTML.

use crate::aggregate::{CellsReport, DifferencingReport};
use crate::audit::Report;
use crate::classes::KeyKind;
use crate::detect::{ColumnProfile, Severity};
use crate::estimate::Model;
use crate::linkage::LinkageReport;
use crate::remedy::Remedy;
use std::fmt::Write as _;

/// `12345678` as `12,345,678`.
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// A share as a percentage with sensible precision.
pub fn pct(x: f64) -> String {
    let p = x * 100.0;
    if x <= 0.0 {
        "0%".into()
    } else if p < 0.01 {
        "<0.01%".into()
    } else if x < 1.0 && p >= 99.995 {
        ">99.99%".into()
    } else if p < 10.0 || (p >= 99.95 && x < 1.0) {
        format!("{p:.2}%")
    } else {
        format!("{p:.1}%")
    }
}

fn model_name(m: Model) -> &'static str {
    match m {
        Model::Census => "none: file treated as the population",
        Model::Pitman => "Pitman model",
        Model::Zayatz => "Zayatz",
    }
}

fn list(names: &[String], max: usize) -> String {
    if names.len() <= max {
        names.join(", ")
    } else {
        format!(
            "{}, and {} more",
            names[..max].join(", "),
            names.len() - max
        )
    }
}

fn flags(p: &ColumnProfile) -> String {
    let mut out: Vec<String> = Vec::new();
    for f in &p.findings {
        let s = match f.share {
            Some(share) if share < 0.995 => format!("{} ({})", f.kind.label(), pct(share)),
            _ => f.kind.label().to_string(),
        };
        out.push(s);
    }
    out.join("; ")
}

fn bar(share: f64, width: usize) -> String {
    let filled = (share * width as f64).round() as usize;
    let filled = if share > 0.0 { filled.max(1) } else { 0 }.min(width);
    format!("{}{}", "#".repeat(filled), ".".repeat(width - filled))
}

/// The terminal report.
pub fn render_text(r: &Report) -> String {
    let mut o = String::new();
    let h = &r.headline;
    let _ = writeln!(
        o,
        "howunique {}  {}  {} rows, {} columns\n",
        r.version,
        r.source,
        thousands(r.rows),
        r.column_count
    );
    let _ = writeln!(
        o,
        "  {} of rows are unique  ({} of {})",
        pct(h.unique_share),
        thousands(h.unique_rows),
        thousands(r.rows)
    );
    let _ = writeln!(
        o,
        "  on {} quasi-identifier column{}{}: {}",
        h.quasi_identifiers.len(),
        if h.quasi_identifiers.len() == 1 {
            ""
        } else {
            "s"
        },
        if h.chosen_by == "default" {
            " (default choice)"
        } else {
            ""
        },
        list(&h.quasi_identifiers, 12)
    );
    let below5 = h.below.iter().find(|b| b.k == 5).map_or(0.0, |b| b.share);
    let _ = writeln!(
        o,
        "  k = {}. {} of rows are in groups smaller than 5. The median row shares its combination with {} other{}.",
        h.min_k,
        pct(below5),
        h.median_class_size.saturating_sub(1),
        if h.median_class_size == 2 { "" } else { "s" }
    );
    let p = &h.population;
    if p.sampling_fraction < 1.0 {
        let _ = writeln!(
            o,
            "\n  As a {} sample of {} people: an estimated {} of the population is unique on these columns ({}).",
            pct(p.sampling_fraction),
            thousands(p.population_size.round() as u64),
            pct(p.population_unique_share),
            model_name(p.model)
        );
        let _ = writeln!(
            o,
            "  About {} of this file's unique rows are unique in the population too.",
            pct(p.share_of_sample_uniques_population_unique)
        );
        if let (Some(f), Some(z)) = (&p.pitman, p.zayatz_population_uniques) {
            let (a, b) = (
                f.population_uniques / p.population_size,
                z / p.population_size,
            );
            let _ = writeln!(
                o,
                "  The two estimators: Pitman {}, Zayatz {}.{}",
                pct(a),
                pct(b),
                if a.max(b) > 1.5 * a.min(b) && (a - b).abs() > 0.01 {
                    " They disagree: read this as a range, not a number."
                } else {
                    ""
                }
            );
        }
        if let Some(t) = p.skinner_elliot_theta {
            let _ = writeln!(
                o,
                "  A unique match on these columns is the right person with probability {:.3}{} (Skinner-Elliot).",
                t,
                p.skinner_elliot_se.map_or(String::new(), |se| format!(" +/- {:.3}", 1.96 * se))
            );
        }
    } else if !h.what_if.is_empty() {
        let _ = writeln!(
            o,
            "\n  That is the population figure only if this file is everyone. If it is a sample, estimated population uniqueness is:"
        );
        for w in &h.what_if {
            let _ = writeln!(
                o,
                "    {:>4} sample  {:>7}  ({})",
                pct(w.sampling_fraction),
                pct(w.population_unique_share),
                model_name(w.model)
            );
        }
        let _ = writeln!(
            o,
            "  Pass --sampling-fraction or --population to state which."
        );
    }

    let _ = writeln!(o, "\nIDENTIFYING ON THEIR OWN");
    if r.direct_identifiers.is_empty() {
        let _ = writeln!(
            o,
            "  No column was flagged by pattern, name or cardinality."
        );
    } else {
        for name in &r.direct_identifiers {
            if let Some(c) = r.columns.iter().find(|c| &c.name == name) {
                let _ = writeln!(o, "  {:<24} {}", c.name, flags(c));
            }
        }
        let _ = writeln!(o, "  Remove or replace these before anything else.");
    }

    if let Some(s) = &r.search {
        let _ = writeln!(
            o,
            "\nSMALLEST SETS THAT MAKE AT LEAST {} OF ROWS UNIQUE",
            pct(s.threshold)
        );
        if s.minimal.is_empty() {
            let _ = writeln!(o, "  None with up to {} columns.", s.max_size);
        }
        for c in s.minimal.iter().take(10) {
            let _ = writeln!(
                o,
                "  {:>7} unique  k={:<3} {}",
                pct(c.unique_share),
                c.min_k,
                c.names.join(" + ")
            );
        }
        if s.minimal.len() > 10 {
            let _ = writeln!(
                o,
                "  ... and {} more (see the JSON report)",
                s.minimal.len() - 10
            );
        }
        let _ = writeln!(
            o,
            "\nMOST IDENTIFYING SETS COUNTED, BY SIZE (supersets of the sets above are skipped)"
        );
        for (i, level) in s.top_by_size.iter().enumerate() {
            if let Some(c) = level.first() {
                let _ = writeln!(
                    o,
                    "  {} col{}  {:>7} unique  {:>7} in groups <5   {}",
                    i + 1,
                    if i == 0 { " " } else { "s" },
                    pct(c.unique_share),
                    pct(c.share_below_5),
                    c.names.join(" + ")
                );
            }
        }
        let _ = writeln!(
            o,
            "  Searched {} columns up to size {}: {} sets counted exactly; skipped {} as supersets of a result, {} by the cardinality bound{}.{}",
            s.candidates,
            s.max_size,
            thousands(s.evaluated),
            thousands(s.skipped_superset),
            thousands(s.skipped_by_bound),
            s.screen_sample_rows.map_or(String::new(), |m| format!(
                ", {} by a {}-row sample screen",
                thousands(s.skipped_by_sample),
                thousands(m)
            )),
            if s.complete { "" } else { " The evaluation cap stopped the search early." }
        );
    }

    let _ = writeln!(o, "\nGROUP SIZES ON THE QUASI-IDENTIFIERS");
    for b in &h.class_sizes {
        if b.rows == 0 {
            continue;
        }
        let _ = writeln!(
            o,
            "  {:>6}  {}  {:>7}  {} rows in {} group{}",
            b.label,
            bar(b.share, 30),
            pct(b.share),
            thousands(b.rows),
            thousands(b.classes),
            if b.classes == 1 { "" } else { "s" }
        );
    }
    if h.keys == KeyKind::Hashed {
        let _ = writeln!(o, "  (grouped on 64-bit fingerprints; see notes)");
    }

    for d in &r.sensitive {
        let _ = writeln!(o, "\nSENSITIVE COLUMN: {}", d.sensitive);
        let _ = writeln!(
            o,
            "  l-diversity: distinct l = {}, entropy l = {:.2}. {} of rows sit in a group where everyone has the same value{}.",
            d.distinct_l,
            d.entropy_l,
            pct(d.homogeneous_row_share),
            if d.homogeneous_rows_k2 > 0 {
                format!(" ({} of them in groups of two or more)", thousands(d.homogeneous_rows_k2))
            } else {
                String::new()
            }
        );
        let _ = writeln!(
            o,
            "  t-closeness: t = {:.3} (largest group distance), {:.3} on average, {} ground distance.",
            d.t_max,
            d.t_mean,
            match d.distance {
                crate::diversity::GroundDistance::Equal => "equal",
                crate::diversity::GroundDistance::Ordered => "ordered",
            }
        );
    }
    if !r.possibly_sensitive.is_empty() {
        let _ = writeln!(
            o,
            "\n  Columns whose names suggest sensitive content: {}. Nominate them with --sensitive.",
            list(&r.possibly_sensitive, 8)
        );
    }

    let _ = writeln!(o, "\nCOLUMNS");
    let w = r
        .columns
        .iter()
        .map(|c| c.name.chars().count())
        .max()
        .unwrap_or(4)
        .clamp(4, 28);
    let _ = writeln!(
        o,
        "  {:<w$}  {:<9} {:>10} {:>8} {:>6}  flags",
        "name", "type", "distinct", "unique", "bits"
    );
    for c in &r.columns {
        let name: String = c.name.chars().take(w).collect();
        let _ = writeln!(
            o,
            "  {:<w$}  {:<9} {:>10} {:>8} {:>6.1}  {}",
            name,
            c.ty.label(),
            thousands(c.distinct),
            pct(c.unique_share),
            c.entropy_bits,
            flags(c)
        );
    }
    let _ = writeln!(
        o,
        "  bits: entropy of the column. Telling {} rows apart takes {:.1} bits.",
        thousands(r.rows),
        (r.rows.max(2) as f64).log2()
    );

    if !r.notes.is_empty() {
        let _ = writeln!(o, "\nNOTES");
        for n in &r.notes {
            let _ = writeln!(o, "  - {n}");
        }
    }
    if let Some(p) = &r.policy {
        let _ = writeln!(o, "\nPOLICY: {}", if p.passed { "pass" } else { "FAIL" });
        for v in &p.violations {
            let _ = writeln!(o, "  - {v}");
        }
    }
    let _ = writeln!(
        o,
        "\nThis measures risk under the stated assumptions. It does not certify the file as safe:\nk-anonymity is a property of one table, not a guarantee against an attacker with other data."
    );
    o
}

/// The terminal report for `fix`.
pub fn render_remedy_text(r: &Remedy, qi: &[String]) -> String {
    let mut o = String::new();
    let w = r
        .single_changes
        .iter()
        .map(|c| c.column.chars().count())
        .max()
        .unwrap_or(6)
        .clamp(6, 32);
    let _ = writeln!(
        o,
        "Target: every group of at least {} rows on {} (suppressing at most {} of rows)\n",
        r.target_k,
        list(qi, 12),
        pct(r.max_suppression)
    );
    let _ = writeln!(
        o,
        "Now: k = {}, {} of rows unique, {} in groups smaller than {}.",
        r.before.min_k,
        pct(r.before.unique_share),
        pct(r.before.share_below_target),
        r.target_k
    );
    match &r.plan {
        None => {
            let _ = writeln!(
                o,
                "\nNo plan reaches the target within the suppression budget."
            );
        }
        Some(p) => {
            let _ = writeln!(
                o,
                "\nCHEAPEST PLAN FOUND{}",
                if p.proven_optimal {
                    " (proven cheapest in the lattice)"
                } else {
                    " (search capped: not proven cheapest)"
                }
            );
            if p.changes.is_empty() && p.suppressed_rows == 0 {
                let _ = writeln!(o, "  Nothing to change: the target is already met.");
            }
            for c in &p.changes {
                let _ = writeln!(o, "  {:<w$} {:<52} loss {:.3}", c.column, c.change, c.ncp);
            }
            if p.suppressed_rows > 0 {
                let _ = writeln!(
                    o,
                    "  then suppress {} rows ({}) still in groups smaller than {}",
                    thousands(p.suppressed_rows),
                    pct(p.suppressed_share),
                    p.target_k
                );
            }
            let _ = writeln!(
                o,
                "  Result: k = {}. Information loss {:.3} on a 0 to 1 scale (generalisation {:.3}).",
                p.k_after_suppression, p.loss, p.generalisation_loss
            );
        }
    }
    let _ = writeln!(
        o,
        "  Searched {} of {} lattice nodes.",
        thousands(r.nodes_evaluated),
        if r.lattice_nodes < 1e15 {
            thousands(r.lattice_nodes as u64)
        } else {
            format!("{:.1e}", r.lattice_nodes)
        }
    );
    let _ = writeln!(o, "\nEACH CHANGE ON ITS OWN (measured)");
    let _ = writeln!(
        o,
        "  {:<w$} {:<52} {:>6} {:>4} {:>9} {:>9}",
        "column",
        "change",
        "loss",
        "k",
        "unique",
        format!("<{}", r.target_k)
    );
    for s in r.single_changes.iter().take(25) {
        let _ = writeln!(
            o,
            "  {:<w$} {:<52} {:>6.3} {:>4} {:>9} {:>9}",
            s.column,
            s.change,
            s.ncp,
            s.after.min_k,
            pct(s.after.unique_share),
            pct(s.after.share_below_target)
        );
    }
    if r.single_changes.len() > 25 {
        let _ = writeln!(
            o,
            "  ... {} more in the JSON report",
            r.single_changes.len() - 25
        );
    }
    let _ = writeln!(
        o,
        "\nReaching k is not a privacy guarantee. It bounds one attack (matching on these columns) on this one table."
    );
    o
}

pub fn render_linkage_text(r: &LinkageReport) -> String {
    let mut o = String::new();
    let on: Vec<String> =
        r.on.iter()
            .map(|(a, b)| {
                if a == b {
                    a.clone()
                } else {
                    format!("{a}={b}")
                }
            })
            .collect();
    let _ = writeln!(
        o,
        "Joining {} rows to an auxiliary file of {} rows on {}\n",
        thousands(r.rows),
        thousands(r.aux_rows),
        on.join(", ")
    );
    let _ = writeln!(
        o,
        "  {} of rows ({}) match exactly one auxiliary record",
        pct(r.single_candidate_share),
        thousands(r.single_candidate_rows)
    );
    let _ = writeln!(
        o,
        "  {} ({}) are one-to-one: unique on these columns in both files",
        pct(r.one_to_one_share),
        thousands(r.one_to_one_rows)
    );
    let _ = writeln!(
        o,
        "  {} rows match 2 to 5 records; {} match at least one; {} had a missing key",
        thousands(r.few_candidate_rows),
        thousands(r.matched_rows),
        thousands(r.rows_with_missing_key)
    );
    let _ = writeln!(
        o,
        "  Expected correct links if everyone in the file is in the auxiliary file and ties are guessed: {:.0} ({})",
        r.expected_correct_links,
        pct(r.expected_correct_share)
    );
    let _ = writeln!(
        o,
        "\nThese are counts. No joined row was produced. A single match is the right person only if the\nauxiliary file covers everyone the row could be and both files record the columns the same way."
    );
    o
}

pub fn render_cells_text(r: &CellsReport, diff: Option<&DifferencingReport>) -> String {
    let mut o = String::new();
    let _ = writeln!(
        o,
        "{} cells over {}; count column {}\n",
        thousands(r.cells),
        list(&r.dimensions, 10),
        r.count_column
    );
    let _ = writeln!(
        o,
        "  {} published cells are below {} ({} people in them). Smallest non-zero count: {}.",
        thousands(r.small_cells),
        r.threshold,
        thousands(r.rows_in_small_cells),
        r.smallest_nonzero
            .map_or("none".to_string(), |v| v.to_string())
    );
    let _ = writeln!(
        o,
        "  Suppressed cells: {}. Zero cells: {}.",
        thousands(r.suppressed_cells),
        thousands(r.zero_cells)
    );
    if r.dimensions_with_totals.is_empty() {
        let _ = writeln!(
            o,
            "  No total rows found, so suppression cannot be undone from this table alone."
        );
    } else {
        let _ = writeln!(
            o,
            "  Totals are published along {}. {} suppressed cells can be recomputed exactly by subtraction; {} of those are below {}.",
            list(&r.dimensions_with_totals, 6),
            thousands(r.recoverable_suppressed),
            thousands(r.recoverable_small),
            r.threshold
        );
        let _ = writeln!(
            o,
            "  {} published cells leave a remainder of 1 to {} when subtracted from their total.",
            thousands(r.small_complements),
            r.threshold - 1
        );
        if r.inconsistent_totals > 0 {
            let _ = writeln!(
                o,
                "  {} totals do not equal the sum of their parts (rounding, or missing categories).",
                thousands(r.inconsistent_totals)
            );
        }
    }
    if r.duplicate_keys > 0 {
        let _ = writeln!(
            o,
            "  {} rows repeat an earlier row's dimension values.",
            thousands(r.duplicate_keys)
        );
    }
    if let Some(d) = diff {
        let _ = writeln!(
            o,
            "\nDIFFERENCING against the second table, on {}",
            list(&d.shared_dimensions, 10)
        );
        let _ = writeln!(
            o,
            "  {} of {} shared cells differ by 1 to {}; {} differ by exactly 1.",
            thousands(d.small_differences),
            thousands(d.cells_compared),
            d.threshold - 1,
            thousands(d.differences_of_one)
        );
        let _ = writeln!(
            o,
            "  {} small cells appear in only one of the two tables.",
            thousands(d.small_unmatched)
        );
    }
    let _ = writeln!(
        o,
        "\nA small difference between two releases describes the few people who changed. Thresholds on each\ntable do not stop that; noise calibrated to one person's contribution does (howunique release)."
    );
    o
}

/// Escape text for HTML element content and attribute values.
pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c.is_control() && c != '\n' => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

const CSS: &str = "
:root{color-scheme:light dark;--fg:#1a1a1a;--bg:#fdfdfc;--mut:#666;--line:#ddd;--bad:#b3261e;--warn:#8a5a00;--ok:#1b6e3a;--bar:#3b5b8c}
@media(prefers-color-scheme:dark){:root{--fg:#e8e6e3;--bg:#161616;--mut:#999;--line:#333;--bad:#ff8a80;--warn:#e0b050;--ok:#7bd49a;--bar:#7fa3d9}}
*{box-sizing:border-box}body{font:15px/1.5 system-ui,-apple-system,Segoe UI,sans-serif;color:var(--fg);background:var(--bg);max-width:980px;margin:0 auto;padding:28px 20px 60px}
h1{font-size:15px;font-weight:600;color:var(--mut);margin:0 0 18px}h2{font-size:13px;letter-spacing:.06em;text-transform:uppercase;color:var(--mut);margin:34px 0 8px;border-bottom:1px solid var(--line);padding-bottom:4px}
.big{font-size:54px;font-weight:700;line-height:1.05;margin:0}.big small{font-size:18px;font-weight:400;color:var(--mut)}
.lead{font-size:17px;margin:6px 0 0}.mut{color:var(--mut)}.bad{color:var(--bad)}.ok{color:var(--ok)}
table{border-collapse:collapse;width:100%;font-size:14px}th,td{text-align:left;padding:5px 10px 5px 0;border-bottom:1px solid var(--line);vertical-align:top}th{font-weight:600;color:var(--mut);font-size:12px}
td.n,th.n{text-align:right;font-variant-numeric:tabular-nums;white-space:nowrap}
code{font:13px ui-monospace,Menlo,Consolas,monospace}
.row{display:grid;grid-template-columns:60px 1fr 150px;gap:10px;align-items:center;margin:3px 0;font-size:14px}.track{background:var(--line);height:14px;border-radius:2px;overflow:hidden}.fill{background:var(--bar);height:100%}
.tag{display:inline-block;font-size:12px;border:1px solid var(--line);border-radius:3px;padding:0 5px;margin:1px 3px 1px 0}.tag.d{border-color:var(--bad);color:var(--bad)}.tag.q{border-color:var(--warn);color:var(--warn)}
ul{padding-left:20px;margin:6px 0}footer{margin-top:40px;font-size:13px;color:var(--mut)}
";

fn tags(p: &ColumnProfile) -> String {
    let mut o = String::new();
    for f in &p.findings {
        let class = match f.severity {
            Severity::Direct => "tag d",
            Severity::Quasi => "tag q",
            Severity::Note => "tag",
        };
        let share = match f.share {
            Some(s) if s < 0.995 => format!(" {}", pct(s)),
            _ => String::new(),
        };
        let _ = write!(
            o,
            "<span class=\"{class}\">{}{}</span>",
            esc(f.kind.label()),
            share
        );
    }
    o
}

/// A self-contained HTML report: no scripts, no external requests.
pub fn render_html(r: &Report) -> String {
    let h = &r.headline;
    let mut o = String::new();
    let _ = write!(
        o,
        "<!doctype html>\n<html lang=\"en\"><head><meta charset=\"utf-8\">\n<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action 'none'\">\n<meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<meta name=\"referrer\" content=\"no-referrer\">\n<title>howunique: {}</title>\n<style>{}</style></head><body>\n",
        esc(&r.source),
        CSS
    );
    let _ = writeln!(
        o,
        "<h1>howunique {} &middot; {} &middot; {} rows, {} columns</h1>",
        esc(r.version),
        esc(&r.source),
        thousands(r.rows),
        r.column_count
    );
    let _ = writeln!(
        o,
        "<p class=\"big\">{} <small>of rows are unique</small></p>",
        pct(h.unique_share)
    );
    let below5 = h.below.iter().find(|b| b.k == 5).map_or(0.0, |b| b.share);
    let _ = writeln!(
        o,
        "<p class=\"lead\">{} of {} rows share their combination of {} quasi-identifier{} with nobody. k&nbsp;=&nbsp;{}; {} of rows are in groups smaller than 5.</p>",
        thousands(h.unique_rows),
        thousands(r.rows),
        h.quasi_identifiers.len(),
        if h.quasi_identifiers.len() == 1 { "" } else { "s" },
        h.min_k,
        pct(below5)
    );
    let _ = writeln!(
        o,
        "<p class=\"mut\">Quasi-identifiers{}: {}</p>",
        if h.chosen_by == "default" {
            " (default choice)"
        } else {
            ""
        },
        h.quasi_identifiers
            .iter()
            .map(|n| format!("<code>{}</code>", esc(n)))
            .collect::<Vec<_>>()
            .join(", ")
    );

    o.push_str("<h2>Population uniqueness</h2>\n");
    let p = &h.population;
    if p.sampling_fraction < 1.0 {
        let _ = writeln!(
            o,
            "<p>Read as a {} sample of {} people, an estimated <strong>{}</strong> of the population is unique on these columns ({}). About {} of this file's unique rows are unique in the population too.</p>",
            pct(p.sampling_fraction),
            thousands(p.population_size.round() as u64),
            pct(p.population_unique_share),
            model_name(p.model),
            pct(p.share_of_sample_uniques_population_unique)
        );
        o.push_str("<table><tr><th>Estimator</th><th class=\"n\">Population uniques</th><th class=\"n\">Share</th></tr>\n");
        if let Some(f) = &p.pitman {
            let _ = writeln!(
                o,
                "<tr><td>Pitman model (Hoshino 2001), &alpha; = {:.4}, &theta; = {:.2}{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td></tr>",
                f.alpha,
                f.theta,
                if f.converged { "" } else { ", did not converge" },
                thousands(f.population_uniques.round() as u64),
                pct(f.population_uniques / p.population_size)
            );
        }
        if let Some(z) = p.zayatz_population_uniques {
            let _ = writeln!(
                o,
                "<tr><td>Zayatz (1991)</td><td class=\"n\">{}</td><td class=\"n\">{}</td></tr>",
                thousands(z.round() as u64),
                pct(z / p.population_size)
            );
        }
        o.push_str("</table>\n");
        if let Some(t) = p.skinner_elliot_theta {
            let _ = writeln!(
                o,
                "<p>A unique match on these columns is the right person with probability {:.3}{} (Skinner and Elliot 2002).</p>",
                t,
                p.skinner_elliot_se.map_or(String::new(), |se| format!(" &plusmn; {:.3}", 1.96 * se))
            );
        }
    } else if h.what_if.is_empty() {
        o.push_str("<p>The file was treated as the whole population, so the figure above is the population figure.</p>\n");
    } else {
        o.push_str("<p>The figure above is the population figure only if this file is everyone. If it is a sample, fewer rows are unique in the population:</p>\n<table><tr><th>If the file is a</th><th class=\"n\">Estimated population uniqueness</th><th>Estimator</th></tr>\n");
        for w in &h.what_if {
            let _ = writeln!(
                o,
                "<tr><td>{} sample</td><td class=\"n\">{}</td><td>{}</td></tr>",
                pct(w.sampling_fraction),
                pct(w.population_unique_share),
                model_name(w.model)
            );
        }
        o.push_str("</table>\n");
    }

    o.push_str("<h2>Identifying on their own</h2>\n");
    if r.direct_identifiers.is_empty() {
        o.push_str("<p>No column was flagged by pattern, name or cardinality.</p>\n");
    } else {
        o.push_str("<table><tr><th>Column</th><th>Why</th></tr>\n");
        for name in &r.direct_identifiers {
            if let Some(c) = r.columns.iter().find(|c| &c.name == name) {
                let _ = writeln!(
                    o,
                    "<tr><td><code>{}</code></td><td>{}</td></tr>",
                    esc(&c.name),
                    tags(c)
                );
            }
        }
        o.push_str("</table>\n<p class=\"mut\">These were left out of the quasi-identifier set. Remove or replace them first.</p>\n");
    }

    if let Some(s) = &r.search {
        let _ = writeln!(
            o,
            "<h2>Smallest sets that make at least {} of rows unique</h2>",
            pct(s.threshold)
        );
        if s.minimal.is_empty() {
            let _ = writeln!(o, "<p>None with up to {} columns.</p>", s.max_size);
        } else {
            o.push_str("<table><tr><th>Columns</th><th class=\"n\">Unique</th><th class=\"n\">k</th><th class=\"n\">In groups &lt;5</th></tr>\n");
            for c in s.minimal.iter().take(25) {
                let _ = writeln!(
                    o,
                    "<tr><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td></tr>",
                    c.names.iter().map(|n| format!("<code>{}</code>", esc(n))).collect::<Vec<_>>().join(" + "),
                    pct(c.unique_share),
                    c.min_k,
                    pct(c.share_below_5)
                );
            }
            o.push_str("</table>\n");
        }
        o.push_str("<h2>Most identifying sets counted, by size (supersets of the sets above are skipped)</h2>\n<table><tr><th class=\"n\">Size</th><th>Columns</th><th class=\"n\">Unique</th><th class=\"n\">In groups &lt;5</th></tr>\n");
        for (i, level) in s.top_by_size.iter().enumerate() {
            if let Some(c) = level.first() {
                let _ = writeln!(
                    o,
                    "<tr><td class=\"n\">{}</td><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td></tr>",
                    i + 1,
                    c.names.iter().map(|n| format!("<code>{}</code>", esc(n))).collect::<Vec<_>>().join(" + "),
                    pct(c.unique_share),
                    pct(c.share_below_5)
                );
            }
        }
        let _ = writeln!(
            o,
            "</table>\n<p class=\"mut\">Searched {} columns up to size {}. {} sets counted exactly; {} skipped as supersets of a result, {} by the cardinality bound{}.{}</p>",
            s.candidates,
            s.max_size,
            thousands(s.evaluated),
            thousands(s.skipped_superset),
            thousands(s.skipped_by_bound),
            s.screen_sample_rows.map_or(String::new(), |m| format!(
                ", {} by a {}-row sample screen",
                thousands(s.skipped_by_sample),
                thousands(m)
            )),
            if s.complete { "" } else { " The evaluation cap stopped the search early." }
        );
    }

    o.push_str("<h2>Group sizes on the quasi-identifiers</h2>\n");
    for b in &h.class_sizes {
        if b.rows == 0 {
            continue;
        }
        let _ = writeln!(
            o,
            "<div class=\"row\"><span>{}</span><div class=\"track\"><div class=\"fill\" style=\"width:{:.2}%\"></div></div><span class=\"mut\">{} &middot; {} rows</span></div>",
            esc(&b.label),
            (b.share * 100.0).clamp(0.0, 100.0),
            pct(b.share),
            thousands(b.rows)
        );
    }

    for d in &r.sensitive {
        let _ = writeln!(
            o,
            "<h2>Sensitive column: <code>{}</code></h2>",
            esc(&d.sensitive)
        );
        let _ = writeln!(
            o,
            "<table><tr><th>Measure</th><th class=\"n\">Value</th><th>Meaning</th></tr>\n<tr><td>Distinct l-diversity</td><td class=\"n\">{}</td><td>Fewest distinct values in any group</td></tr>\n<tr><td>Entropy l-diversity</td><td class=\"n\">{:.2}</td><td>exp of the lowest group entropy</td></tr>\n<tr><td>Rows in single-value groups</td><td class=\"n\">{}</td><td>Their value is disclosed to anyone who can place them in the group</td></tr>\n<tr><td>t-closeness</td><td class=\"n\">{:.3}</td><td>Largest distance between a group's distribution and the table's ({} ground distance); mean {:.3}</td></tr></table>",
            d.distinct_l,
            d.entropy_l,
            pct(d.homogeneous_row_share),
            d.t_max,
            match d.distance {
                crate::diversity::GroundDistance::Equal => "equal",
                crate::diversity::GroundDistance::Ordered => "ordered",
            },
            d.t_mean
        );
    }

    o.push_str("<h2>Columns</h2>\n<table><tr><th>Name</th><th>Type</th><th class=\"n\">Distinct</th><th class=\"n\">Missing</th><th class=\"n\">Unique</th><th class=\"n\">Entropy (bits)</th><th>Flags</th></tr>\n");
    for c in &r.columns {
        let _ = writeln!(
            o,
            "<tr><td><code>{}</code></td><td>{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{}</td><td class=\"n\">{:.1}</td><td>{}</td></tr>",
            esc(&c.name),
            c.ty.label(),
            thousands(c.distinct),
            thousands(c.missing),
            pct(c.unique_share),
            c.entropy_bits,
            tags(c)
        );
    }
    let _ = writeln!(
        o,
        "</table>\n<p class=\"mut\">Telling {} rows apart takes {:.1} bits.</p>",
        thousands(r.rows),
        (r.rows.max(2) as f64).log2()
    );

    if !r.notes.is_empty() {
        o.push_str("<h2>Notes</h2>\n<ul>\n");
        for n in &r.notes {
            let _ = writeln!(o, "<li>{}</li>", esc(n));
        }
        o.push_str("</ul>\n");
    }
    if let Some(p) = &r.policy {
        let _ = writeln!(
            o,
            "<h2>Policy</h2>\n<p class=\"{}\"><strong>{}</strong></p>",
            if p.passed { "ok" } else { "bad" },
            if p.passed { "Pass" } else { "Fail" }
        );
        if !p.violations.is_empty() {
            o.push_str("<ul>\n");
            for v in &p.violations {
                let _ = writeln!(o, "<li>{}</li>", esc(v));
            }
            o.push_str("</ul>\n");
        }
    }
    o.push_str("<footer>This report measures risk under the stated assumptions. It does not certify the file as safe. k-anonymity is a property of one table and one set of columns; it says nothing about an attacker who knows other things. The report contains column names and statistics, and no values from the data.</footer>\n</body></html>\n");
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::{apply_policy, audit, AuditOptions, Policy};
    use crate::io::{read_csv, CsvOptions};

    #[test]
    fn formatting() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(999), "999");
        assert_eq!(thousands(1000), "1,000");
        assert_eq!(thousands(12_345_678), "12,345,678");
        assert_eq!(pct(0.0), "0%");
        assert_eq!(pct(0.00001), "<0.01%");
        assert_eq!(pct(0.0123), "1.23%");
        assert_eq!(pct(0.368), "36.8%");
        assert_eq!(pct(1.0), "100.0%");
        assert_eq!(pct(0.9999), "99.99%");
        assert_eq!(pct(0.99999), ">99.99%");
        assert_eq!(
            esc("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
    }

    #[test]
    fn html_escapes_hostile_column_names_and_has_no_script() {
        let csv =
            "\"<script>alert(1)</script>\",\"a\"\" onload=\"\"x\",plain\n1,2,3\n4,5,6\n1,5,3\n";
        let t = read_csv(csv.as_bytes(), &CsvOptions::default()).unwrap();
        let mut r = audit(&t, "<img src=x>.csv", &AuditOptions::default()).unwrap();
        apply_policy(
            &mut r,
            &Policy {
                min_k: Some(5),
                ..Policy::default()
            },
        );
        let html = render_html(&r);
        assert!(!html.contains("<script"));
        assert!(!html.contains("<img"));
        assert!(html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(!html.contains("a\" onload"));
        assert!(html.contains("default-src 'none'"));
        assert!(!html.contains("http://") && !html.contains("https://"));
        let text = render_text(&r);
        assert!(text.contains("POLICY: FAIL"));
        assert!(text.contains("of rows are unique"));
    }
}
