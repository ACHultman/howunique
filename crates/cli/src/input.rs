//! Loading files into tables, and writing a transformed copy.

use howunique_core::io::{for_each_record, read_csv, CsvOptions};
use howunique_core::table::{Table, TableBuilder};
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub enum InputFormat {
    Auto,
    Csv,
    Parquet,
}

#[derive(Debug, Clone)]
pub struct InputOptions {
    pub format: InputFormat,
    pub csv: CsvOptions,
}

fn is_parquet(path: &Path, file: &mut File, format: InputFormat) -> io::Result<bool> {
    match format {
        InputFormat::Csv => Ok(false),
        InputFormat::Parquet => Ok(true),
        InputFormat::Auto => {
            let mut magic = [0u8; 4];
            let n = file.read(&mut magic)?;
            file.seek(SeekFrom::Start(0))?;
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase);
            Ok((n == 4 && &magic == b"PAR1")
                || matches!(ext.as_deref(), Some("parquet" | "pq" | "parq")))
        }
    }
}

/// Load an already-open file.
pub fn load_file(path: &Path, mut file: File, opts: &InputOptions) -> Result<Table, String> {
    let parquet =
        is_parquet(path, &mut file, opts.format).map_err(|e| format!("read error: {e}"))?;
    if parquet {
        return load_parquet(file, opts);
    }
    read_csv(file, &opts.csv)
}

/// Load from a path, or from stdin when the path is `-`.
pub fn load(path: &str, opts: &InputOptions) -> Result<Table, String> {
    if path == "-" {
        if opts.format == InputFormat::Parquet {
            return Err("Parquet needs a seekable file; it cannot be read from stdin".into());
        }
        return read_csv(io::stdin().lock(), &opts.csv);
    }
    let p = Path::new(path);
    let file = File::open(p).map_err(|e| format!("cannot open {path}: {e}"))?;
    load_file(p, file, opts)
}

#[cfg(feature = "parquet")]
fn load_parquet(file: File, opts: &InputOptions) -> Result<Table, String> {
    use arrow_array::Array;
    use arrow_cast::display::{ArrayFormatter, FormatOptions};
    use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
    use std::fmt::Write as _;

    let builder = ParquetRecordBatchReaderBuilder::try_new(file)
        .map_err(|e| format!("not a readable Parquet file: {e}"))?;
    let schema = builder.schema().clone();
    let header: Vec<String> = schema.fields().iter().map(|f| f.name().clone()).collect();
    let reader = builder
        .with_batch_size(1 << 15)
        .build()
        .map_err(|e| format!("not a readable Parquet file: {e}"))?;
    let mut table = TableBuilder::new(&header, opts.csv.build.clone());
    let fmt_opts = FormatOptions::default().with_null("");
    for batch in reader {
        let batch = batch.map_err(|e| format!("Parquet read error: {e}"))?;
        let rows = batch.num_rows();
        // Check every column can be rendered before the parallel fill.
        for c in batch.columns() {
            ArrayFormatter::try_new(c.as_ref(), &fmt_opts)
                .map_err(|e| format!("unsupported Parquet column type: {e}"))?;
        }
        let cols = batch.columns();
        table.push_column_batch(rows, |j, sink| {
            let Ok(formatter) = ArrayFormatter::try_new(cols[j].as_ref(), &fmt_opts) else {
                return;
            };
            let mut buf = String::new();
            for i in 0..rows {
                buf.clear();
                if cols[j].is_null(i) || write!(buf, "{}", formatter.value(i)).is_err() {
                    sink(b"");
                } else {
                    sink(buf.as_bytes());
                }
            }
        });
        if table.rows() > opts.csv.max_rows {
            return Err(format!("more than {} rows", opts.csv.max_rows));
        }
    }
    Ok(table.finish())
}

#[cfg(not(feature = "parquet"))]
fn load_parquet(_file: File, _opts: &InputOptions) -> Result<Table, String> {
    Err("this build has no Parquet support (built without the `parquet` feature)".into())
}

/// Visit header and rows of a file as text cells, in table row order.
pub fn visit_rows(
    path: &str,
    opts: &InputOptions,
    mut visit: impl FnMut(Option<usize>, &[Vec<u8>]) -> Result<(), String>,
) -> Result<(), String> {
    if path == "-" {
        return Err(
            "writing a transformed copy needs a file path: stdin cannot be read twice".into(),
        );
    }
    let p = Path::new(path);
    let mut file = File::open(p).map_err(|e| format!("cannot open {path}: {e}"))?;
    if is_parquet(p, &mut file, opts.format).map_err(|e| format!("read error: {e}"))? {
        return visit_parquet(file, &mut visit);
    }
    let mut cells: Vec<Vec<u8>> = Vec::new();
    for_each_record(file, &opts.csv, |i, rec| {
        cells.clear();
        cells.extend(rec.iter().map(<[u8]>::to_vec));
        visit(i, &cells)
    })
}

#[cfg(feature = "parquet")]
fn visit_parquet(
    file: File,
    visit: &mut impl FnMut(Option<usize>, &[Vec<u8>]) -> Result<(), String>,
) -> Result<(), String> {
    use arrow_array::Array;
    use arrow_cast::display::{ArrayFormatter, FormatOptions};
    use parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
    use std::io::Write as _;

    let builder = ParquetRecordBatchReaderBuilder::try_new(file)
        .map_err(|e| format!("not a readable Parquet file: {e}"))?;
    let header: Vec<Vec<u8>> = builder
        .schema()
        .fields()
        .iter()
        .map(|f| f.name().as_bytes().to_vec())
        .collect();
    visit(None, &header)?;
    let reader = builder
        .build()
        .map_err(|e| format!("not a readable Parquet file: {e}"))?;
    let fmt_opts = FormatOptions::default().with_null("");
    let mut row = 0usize;
    let mut cells: Vec<Vec<u8>> = vec![Vec::new(); header.len()];
    for batch in reader {
        let batch = batch.map_err(|e| format!("Parquet read error: {e}"))?;
        let formatters: Result<Vec<_>, _> = batch
            .columns()
            .iter()
            .map(|c| ArrayFormatter::try_new(c.as_ref(), &fmt_opts))
            .collect();
        let formatters = formatters.map_err(|e| format!("unsupported Parquet column type: {e}"))?;
        for i in 0..batch.num_rows() {
            for (j, cell) in cells.iter_mut().enumerate() {
                cell.clear();
                if !batch.column(j).is_null(i) {
                    let _ = write!(cell, "{}", formatters[j].value(i));
                }
            }
            visit(Some(row), &cells)?;
            row += 1;
        }
    }
    Ok(())
}

#[cfg(not(feature = "parquet"))]
fn visit_parquet(
    _file: File,
    _visit: &mut impl FnMut(Option<usize>, &[Vec<u8>]) -> Result<(), String>,
) -> Result<(), String> {
    Err("this build has no Parquet support".into())
}
