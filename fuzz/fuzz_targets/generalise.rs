#![no_main]
//! Bytes -> table -> generalisation ladders -> remediation search.

use howunique_core::detect::profile;
use howunique_core::generalise::{ladder, Ladder};
use howunique_core::io::{read_csv, CsvOptions};
use howunique_core::remedy::{remedy, RemedyOptions};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.len() > 16 * 1024 {
        return;
    }
    let Ok(table) = read_csv(data, &CsvOptions::default()) else {
        return;
    };
    let rows = table.rows;
    let mut ladders: Vec<Ladder> = Vec::with_capacity(table.columns.len());
    for (idx, col) in table.columns.iter().enumerate() {
        let p = profile(col, rows);
        let l = ladder(col, idx, &p.inference, p.distinct, rows);
        for level in &l.levels {
            if let Some(c) = level.column(col) {
                assert_eq!(c.len(), rows, "generalised column changed length");
            }
        }
        ladders.push(l);
    }
    let opts = RemedyOptions {
        max_evals: 30,
        ..Default::default()
    };
    let _ = remedy(&table, &ladders, &opts);
});
