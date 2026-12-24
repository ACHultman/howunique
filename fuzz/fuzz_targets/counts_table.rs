#![no_main]
//! Bytes -> table of counts -> small-cell and totals checks.

use howunique_core::aggregate::check_cells;
use howunique_core::io::{read_csv, CsvOptions};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    if data.len() > 64 * 1024 {
        return;
    }
    let Ok(table) = read_csv(data, &CsvOptions::default()) else {
        return;
    };
    let width = table.columns.len();
    if width < 2 {
        return;
    }
    let count_col = width - 1;
    let dims: Vec<usize> = (0..count_col).collect();
    if let Ok(report) = check_cells(&table, &dims, count_col, 5) {
        serde_json::to_string(&report).expect("cells report must serialise as JSON");
    }
});
