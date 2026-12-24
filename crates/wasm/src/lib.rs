//! The browser build: CSV bytes in, a JSON report out.
//!
//! Nothing here can reach the network. The module imports no fetch, no
//! sockets and no storage; the only host functions it uses are the ones
//! wasm-bindgen needs for strings, and `crypto.getRandomValues` for hash seeds.

use howunique_core::audit::{apply_policy, audit, resolve, AuditOptions, Policy};
use howunique_core::detect::profile;
use howunique_core::generalise::{ladder, Ladder};
use howunique_core::io::{read_csv, CsvOptions};
use howunique_core::lattice::SearchOptions;
use howunique_core::remedy::{remedy, RemedyOptions};
use howunique_core::report;
use howunique_core::synth::{write_csv, Kind, SynthOptions};
use serde::Deserialize;
use wasm_bindgen::prelude::*;

/// Options accepted by [`audit_csv`] and [`fix_csv`], as JSON.
#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Options {
    pub name: String,
    pub qi: Vec<String>,
    pub sensitive: Vec<String>,
    pub sampling_fraction: Option<f64>,
    pub max_size: Option<usize>,
    pub min_k: Option<u32>,
    pub target_k: Option<u32>,
    pub max_suppression: Option<f64>,
}

fn error(message: &str) -> String {
    serde_json::json!({ "error": message }).to_string()
}

fn audit_inner(data: &[u8], options: &str) -> Result<String, String> {
    let o: Options = serde_json::from_str(options).map_err(|e| format!("bad options: {e}"))?;
    let table = read_csv(data, &CsvOptions::default())?;
    let opts = AuditOptions {
        qi: (!o.qi.is_empty()).then(|| o.qi.clone()),
        sensitive: o.sensitive.clone(),
        sampling_fraction: o.sampling_fraction,
        search: SearchOptions {
            max_size: o.max_size.unwrap_or(3).clamp(1, 5),
            max_evals: 1500,
            ..SearchOptions::default()
        },
        ..AuditOptions::default()
    };
    let name = if o.name.is_empty() {
        "dropped file"
    } else {
        &o.name
    };
    let mut rep = audit(&table, name, &opts)?;
    apply_policy(
        &mut rep,
        &Policy {
            min_k: o.min_k,
            ..Policy::default()
        },
    );
    let text = report::render_text(&rep);
    let mut v = serde_json::to_value(&rep).map_err(|e| e.to_string())?;
    v["text"] = serde_json::Value::String(text);
    Ok(v.to_string())
}

fn fix_inner(data: &[u8], options: &str) -> Result<String, String> {
    let o: Options = serde_json::from_str(options).map_err(|e| format!("bad options: {e}"))?;
    let table = read_csv(data, &CsvOptions::default())?;
    let qi = if o.qi.is_empty() {
        let rep = audit(
            &table,
            "",
            &AuditOptions {
                sensitive: o.sensitive.clone(),
                skip_search: true,
                ..AuditOptions::default()
            },
        )?;
        resolve(&table, &rep.headline.quasi_identifiers)?
    } else {
        resolve(&table, &o.qi)?
    };
    if qi.is_empty() {
        return Err("no quasi-identifier columns to work on".into());
    }
    let ladders: Vec<Ladder> = qi
        .iter()
        .map(|&c| {
            let p = profile(&table.columns[c], table.rows);
            ladder(&table.columns[c], c, &p.inference, p.distinct, table.rows)
        })
        .collect();
    let rem = remedy(
        &table,
        &ladders,
        &RemedyOptions {
            target_k: o.target_k.unwrap_or(5).max(2),
            max_suppression: o.max_suppression.unwrap_or(0.02).clamp(0.0, 0.5),
            max_evals: 300,
        },
    );
    let names: Vec<String> = qi.iter().map(|&c| table.columns[c].name.clone()).collect();
    let mut v = serde_json::to_value(&rem).map_err(|e| e.to_string())?;
    v["text"] = serde_json::Value::String(report::render_remedy_text(&rem, &names));
    v["quasi_identifiers"] = serde_json::json!(names);
    Ok(v.to_string())
}

/// Audit CSV bytes. Returns the report as JSON, or `{"error": "..."}`.
#[wasm_bindgen]
#[must_use]
pub fn audit_csv(data: &[u8], options: &str) -> String {
    audit_inner(data, options).unwrap_or_else(|e| error(&e))
}

/// Search for the cheapest generalisation reaching `target_k`. JSON out.
#[wasm_bindgen]
#[must_use]
pub fn fix_csv(data: &[u8], options: &str) -> String {
    fix_inner(data, options).unwrap_or_else(|e| error(&e))
}

/// Synthetic patients, generated in the page. No real people.
#[wasm_bindgen]
#[must_use]
pub fn demo_csv(rows: u32, seed: u32) -> String {
    let mut out = Vec::new();
    let rows = u64::from(rows.clamp(10, 200_000));
    let opts = SynthOptions {
        kind: Kind::Patients,
        rows,
        population: rows * 20,
        seed: u64::from(seed),
    };
    if write_csv(&mut out, &opts).is_err() {
        return String::new();
    }
    String::from_utf8(out).unwrap_or_default()
}

#[wasm_bindgen]
#[must_use]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_round_trip() {
        let csv = demo_csv(500, 7);
        let out = audit_csv(
            csv.as_bytes(),
            r#"{"name":"demo.csv","sensitive":["diagnosis"],"min_k":5}"#,
        );
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert!(v.get("error").is_none(), "{out}");
        assert_eq!(v["rows"], 500);
        assert!(v["text"].as_str().unwrap().contains("of rows are unique"));
        assert_eq!(v["policy"]["passed"], false);
        let fix = fix_csv(
            csv.as_bytes(),
            r#"{"qi":["age","sex","postcode"],"target_k":5}"#,
        );
        let f: serde_json::Value = serde_json::from_str(&fix).unwrap();
        assert!(f.get("error").is_none(), "{fix}");
        assert!(f["plan"].is_object());
    }

    #[test]
    fn errors_are_json() {
        let v: serde_json::Value =
            serde_json::from_str(&audit_csv(b"a,b\n1,2\n", "{nope")).unwrap();
        assert!(v["error"].as_str().unwrap().starts_with("bad options"));
        let v: serde_json::Value =
            serde_json::from_str(&audit_csv(b"a,b\n1,2\n", r#"{"qi":["zzz"]}"#)).unwrap();
        assert!(v["error"].is_string());
    }
}
