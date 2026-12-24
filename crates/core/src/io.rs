//! Streaming CSV and TSV input.

use crate::table::{BuildOptions, Table, TableBuilder};
use std::io::{BufRead, BufReader, Read};

#[derive(Debug, Clone)]
pub struct CsvOptions {
    /// Field delimiter; sniffed from the first lines when `None`.
    pub delimiter: Option<u8>,
    /// Treat the first record as data and name columns `column_1`, ...
    pub no_header: bool,
    pub build: BuildOptions,
    /// Stop with an error beyond this many rows.
    pub max_rows: usize,
}

impl Default for CsvOptions {
    fn default() -> Self {
        CsvOptions {
            delimiter: None,
            no_header: false,
            build: BuildOptions::default(),
            max_rows: u32::MAX as usize - 1,
        }
    }
}

/// Pick the delimiter that splits the first lines most consistently.
pub fn sniff_delimiter(head: &[u8]) -> u8 {
    let lines: Vec<&[u8]> = head
        .split(|&b| b == b'\n')
        .filter(|l| !l.is_empty())
        .take(20)
        .collect();
    // The last line may be cut off by the peek window.
    let usable = if lines.len() > 1 && !head.ends_with(b"\n") {
        &lines[..lines.len() - 1]
    } else {
        &lines[..]
    };
    let mut best = (b',', 0usize);
    for &cand in b",\t;|" {
        let counts: Vec<usize> = usable
            .iter()
            .map(|l| {
                let mut in_quotes = false;
                let mut n = 0;
                for &b in *l {
                    if b == b'"' {
                        in_quotes = !in_quotes;
                    } else if b == cand && !in_quotes {
                        n += 1;
                    }
                }
                n
            })
            .collect();
        let min = counts.iter().copied().min().unwrap_or(0);
        let max = counts.iter().copied().max().unwrap_or(0);
        // Prefer a delimiter present on every line with the same count.
        let score = if min == 0 {
            0
        } else if min == max {
            min * 2
        } else {
            min
        };
        if score > best.1 {
            best = (cand, score);
        }
    }
    best.0
}

const BATCH: usize = 1 << 15;

/// Read delimited text into a table, streaming.
pub fn read_csv<R: Read>(reader: R, opts: &CsvOptions) -> Result<Table, String> {
    let mut buf = BufReader::with_capacity(1 << 18, reader);
    let delimiter = if let Some(d) = opts.delimiter {
        d
    } else {
        let head = buf.fill_buf().map_err(|e| format!("read error: {e}"))?;
        sniff_delimiter(head)
    };
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .from_reader(buf);
    let mut first = csv::ByteRecord::new();
    let got = rdr.read_byte_record(&mut first).map_err(|e| {
        format!(
            "could not parse the input as delimited text: {}",
            e.kind_label()
        )
    })?;
    if !got {
        return Err("the input is empty".into());
    }
    let header: Vec<String> = if opts.no_header {
        (1..=first.len()).map(|i| format!("column_{i}")).collect()
    } else {
        first
            .iter()
            .map(|f| String::from_utf8_lossy(f).into_owned())
            .collect()
    };
    let mut builder = TableBuilder::new(&header, opts.build.clone());
    let mut batch: Vec<csv::ByteRecord> = Vec::with_capacity(BATCH);
    if opts.no_header {
        batch.push(first);
    }
    let mut pool: Vec<csv::ByteRecord> = Vec::new();
    loop {
        let mut rec = pool.pop().unwrap_or_default();
        let got = rdr.read_byte_record(&mut rec).map_err(|e| {
            format!(
                "could not parse the input as delimited text near record {}: {}",
                builder.rows() + batch.len() + 1,
                e.kind_label()
            )
        })?;
        if got {
            // A wholly blank line parses as one empty field; skip it.
            if !(rec.len() == 1 && rec.get(0).is_some_and(<[u8]>::is_empty)) {
                batch.push(rec);
            }
        }
        if batch.len() >= BATCH || !got {
            builder.push_batch(&batch);
            if builder.rows() > opts.max_rows {
                return Err(format!("more than {} rows", opts.max_rows));
            }
            pool.append(&mut batch);
        }
        if !got {
            break;
        }
    }
    Ok(builder.finish())
}

/// Visit every data record of a delimited file in the same order, and with
/// the same skipping rules, as [`read_csv`]: row `i` here is row `i` of the
/// table. The callback gets the header first (`None` row index).
pub fn for_each_record<R: Read>(
    reader: R,
    opts: &CsvOptions,
    mut visit: impl FnMut(Option<usize>, &csv::ByteRecord) -> Result<(), String>,
) -> Result<(), String> {
    let mut buf = BufReader::with_capacity(1 << 18, reader);
    let delimiter = match opts.delimiter {
        Some(d) => d,
        None => sniff_delimiter(buf.fill_buf().map_err(|e| format!("read error: {e}"))?),
    };
    let mut rdr = csv::ReaderBuilder::new()
        .delimiter(delimiter)
        .has_headers(false)
        .flexible(true)
        .from_reader(buf);
    let mut rec = csv::ByteRecord::new();
    let mut first = true;
    let mut row = 0usize;
    loop {
        let got = rdr
            .read_byte_record(&mut rec)
            .map_err(|e| format!("could not parse the input: {}", e.kind_label()))?;
        if !got {
            return Ok(());
        }
        if first {
            first = false;
            if opts.no_header {
                let names: csv::ByteRecord =
                    (1..=rec.len()).map(|i| format!("column_{i}")).collect();
                visit(None, &names)?;
            } else {
                visit(None, &rec)?;
                continue;
            }
        } else if rec.len() == 1 && rec.get(0).is_some_and(<[u8]>::is_empty) {
            continue;
        }
        visit(Some(row), &rec)?;
        row += 1;
    }
}

trait KindLabel {
    fn kind_label(&self) -> String;
}

impl KindLabel for csv::Error {
    /// A description of a CSV error that never includes field contents.
    fn kind_label(&self) -> String {
        match self.kind() {
            csv::ErrorKind::Io(e) => format!("read error: {e}"),
            csv::ErrorKind::Utf8 { .. } => "invalid UTF-8".into(),
            csv::ErrorKind::UnequalLengths { .. } => "records of unequal length".into(),
            _ => "malformed record".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffing() {
        assert_eq!(sniff_delimiter(b"a,b,c\n1,2,3\n"), b',');
        assert_eq!(sniff_delimiter(b"a\tb\tc\n1\t2\t3\n"), b'\t');
        assert_eq!(sniff_delimiter(b"a;b;c\n1,5;2;3\n"), b';');
        assert_eq!(sniff_delimiter(b"a|b\n\"x,y,z\"|2\n"), b'|');
        assert_eq!(sniff_delimiter(b"single\nvalue\n"), b',');
        assert_eq!(sniff_delimiter(b""), b',');
    }

    #[test]
    fn reads_quoted_fields_and_blank_lines() {
        let data = b"name,note\n\"Doe, J\",\"said \"\"hi\"\"\"\n\nx,y\n";
        let t = read_csv(&data[..], &CsvOptions::default()).unwrap();
        assert_eq!(t.rows, 2);
        assert_eq!(t.columns.len(), 2);
        assert_eq!(t.columns[0].render(0).unwrap(), "Doe, J");
        assert_eq!(t.columns[1].render(0).unwrap(), "said \"hi\"");
    }

    #[test]
    fn no_header_and_bom_and_crlf() {
        let t = read_csv(
            &b"1,2\r\n3,4\r\n"[..],
            &CsvOptions {
                no_header: true,
                ..CsvOptions::default()
            },
        )
        .unwrap();
        assert_eq!(t.rows, 2);
        assert_eq!(t.columns[0].name, "column_1");
        let t = read_csv(&b"\xef\xbb\xbfa,b\n1,2\n"[..], &CsvOptions::default()).unwrap();
        assert_eq!(t.columns[0].name, "a");
        assert!(read_csv(&b""[..], &CsvOptions::default()).is_err());
    }

    #[test]
    fn record_visitor_matches_table_rows() {
        for (data, no_header) in [
            (&b"a,b\n1,2\n\n3,4\n\n"[..], false),
            (&b"1,2\n\n3,4\n"[..], true),
            (&b"a\n\n1\n"[..], false),
        ] {
            let opts = CsvOptions {
                no_header,
                ..CsvOptions::default()
            };
            let t = read_csv(data, &opts).unwrap();
            let mut rows = Vec::new();
            let mut header = None;
            for_each_record(data, &opts, |i, rec| {
                match i {
                    None => header = Some(rec.len()),
                    Some(i) => {
                        rows.push((i, String::from_utf8_lossy(rec.get(0).unwrap()).into_owned()));
                    }
                }
                Ok(())
            })
            .unwrap();
            assert_eq!(header, Some(t.columns.len()));
            assert_eq!(rows.len(), t.rows);
            for (i, v) in rows {
                assert_eq!(t.columns[0].render(i).unwrap(), v);
            }
        }
    }

    #[test]
    fn large_input_crosses_batches() {
        let mut data = String::from("a,b\n");
        for i in 0..100_000 {
            data.push_str(&format!("{},{}\n", i % 97, i));
        }
        let t = read_csv(data.as_bytes(), &CsvOptions::default()).unwrap();
        assert_eq!(t.rows, 100_000);
        assert_eq!(t.columns[0].radix(), Some(98));
        assert_eq!(t.columns[1].render(99_999).unwrap(), "99999");
    }
}
