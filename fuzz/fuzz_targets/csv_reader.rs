#![no_main]
//! Bytes -> table -> audit -> report renderers.

use howunique_core::audit::{audit, AuditOptions};
use howunique_core::io::{read_csv, CsvOptions};
use howunique_core::lattice::SearchOptions;
use howunique_core::report::{render_html, render_text};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.len() > 64 * 1024 {
        return;
    }
    let Ok(table) = read_csv(data, &CsvOptions::default()) else {
        return;
    };
    for (i, col) in table.columns.iter().enumerate() {
        assert_eq!(
            col.len(),
            table.rows,
            "column {i} has {} rows, table has {}",
            col.len(),
            table.rows
        );
        for r in 0..table.rows.min(64) {
            let _ = col.render(r);
        }
        if table.rows > 0 {
            let _ = col.render(table.rows - 1);
        }
    }
    let opts = AuditOptions {
        search: SearchOptions {
            max_evals: 50,
            ..Default::default()
        },
        ..Default::default()
    };
    if let Ok(report) = audit(&table, "fuzz", &opts) {
        serde_json::to_string(&report).expect("report must serialise as JSON");
        let _ = render_text(&report);
        let _ = render_html(&report);
    }
});
