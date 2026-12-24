# Fuzzing

I fuzz the parts of `howunique-core` that read untrusted bytes. The targets
use cargo-fuzz (libFuzzer) and need a nightly toolchain. This crate has its
own `[workspace]` table, so the main workspace does not build it.

## Running

From the repository root:

```sh
cargo install cargo-fuzz
cargo +nightly fuzz run csv_reader fuzz/corpus/csv_reader fuzz/seeds/csv_reader -- \
    -max_total_time=120 -max_len=65536 -timeout=10
```

The first directory is the working corpus, which libFuzzer grows and which git
ignores. The second holds the hand-written seeds, which are committed. All
seed data is synthetic.

To reproduce or shrink a crash:

```sh
cargo +nightly fuzz run infer_parsers fuzz/artifacts/infer_parsers/crash-<hash>
cargo +nightly fuzz tmin infer_parsers fuzz/artifacts/infer_parsers/crash-<hash>
```

The library is built without the `parallel` feature so runs are single
threaded and repeatable. Add `--features parallel` to fuzz the rayon paths.

## Targets

Every target requires that nothing panics. The extra checks are:

| Target | Input | Checks |
| --- | --- | --- |
| `csv_reader` | up to 64 KiB | `io::read_csv` with default options. On success every column has `table.rows` rows and the first 64 rows render. Then `audit::audit` with `max_evals: 50`; if it succeeds the report serialises to JSON and `report::render_text` and `render_html` return. |
| `infer_parsers` | any bytes | `infer::parse_int`, `parse_float` (never NaN), `parse_date`, `parse_datetime` and `detect::classify_value`. A parsed date agrees with `days_from_civil` and inverts through `civil_from_days`. A parsed datetime lies within its own date, allowing one leap second. `civil_from_days` and `days_from_civil` invert each other on any 32 bit day number. |
| `rational` | UTF-8 text | `dp::Rational::parse`. On success the denominator is not zero, `as_f64` is finite and positive unless the value is zero, `parse(to_string())` gives the same value, and `checked_add` and `checked_sub` agree: `(r + r) - r == r` and `r - r == 0`. |
| `counts_table` | up to 64 KiB | `read_csv`, then `aggregate::check_cells` with the last column as the count, the others as dimensions and a threshold of 5. An error is fine. A report must serialise to JSON. |
| `generalise` | up to 16 KiB | `read_csv`, then for every column `detect::profile` and `generalise::ladder`. Every level's `column()` keeps the row count. Then `remedy::remedy` over all ladders with `max_evals: 30`. |

## Results

Run of 2026-12-24 on macOS arm64 (18 cores), rustc 1.103.0-nightly (9431e4e32
2026-12-23), cargo-fuzz 0.13.2, AddressSanitizer on, debug assertions on.
Each target ran for 120 seconds with `-max_len=65536 -timeout=10 -fork=1`,
all five at the same time.

| Target | Executions | Exec/s | Coverage (cov / ft) | Corpus | Crashes | Timeouts | OOMs |
| --- | ---: | ---: | --- | ---: | ---: | ---: | ---: |
| `csv_reader` | 91,345 | 714 | 9197 / 31499 | 1238 | 0 | 0 | 0 |
| `infer_parsers` | 4,660,630 | 37,285 | 3765 / 11781 | 257 | 0 | 0 | 0 |
| `rational` | 8,407,105 | 68,350 | 264 / 753 | 238 | 0 | 0 | 0 |
| `counts_table` | 495,747 | 3,998 | 1960 / 7562 | 861 | 0 | 0 | 0 |
| `generalise` | 55,174 | 431 | 7756 / 28948 | 779 | 0 | 0 | 0 |

Exec/s is executions divided by wall time. Coverage counts include the
dependencies (csv, regex, serde_json), not only this crate.

No panic, timeout or out-of-memory was found in the library.

One thing came up. My first version of `infer_parsers` asserted that a parsed
datetime falls on the same day as its date part, and that failed six times in
its first 120 seconds (6,185,765 executions), always for the same reason:
`parse_datetime` accepts a seconds field of 60, so `2024-03-01T23:59:60`
returns the same value as `2024-03-02T00:00:00`. The code allows leap seconds
on purpose, so I relaxed the assertion to allow one extra second, kept the
input as the seed `seeds/infer_parsers/leap_second`, and ran the target
again. The table shows that second run. At that point `:60` was accepted in
any minute, not only at 23:59. That has since been fixed: a seconds field of
60 is accepted only at 23:59.

Two minutes per target is a smoke test, not assurance. Coverage was still
rising slowly on `csv_reader` and `generalise` when the runs ended.

After that fix and a fix to free-text detection, I ran all five targets again
for 60 seconds each, one at a time, on the same machine and toolchain:
csv_reader 52,137 executions, infer_parsers 4,677,937, rational 6,474,206,
counts_table 307,891, generalise 17,382. No crashes, timeouts or
out-of-memory errors.
