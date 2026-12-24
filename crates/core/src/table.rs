//! Columnar, dictionary-encoded storage built in one streaming pass.
//!
//! Every cell is trimmed and mapped to a small integer code through a
//! per-column dictionary. Codes are stored at the narrowest width that fits
//! (1, 2 or 4 bytes). A column that outgrows the dictionary cap is switched to
//! "wide" storage: 8 bytes per row holding either the parsed number or
//! timestamp, or a keyed 64-bit fingerprint of the text. Memory is therefore
//! linear in rows, at 1 to 8 bytes per cell, and the dictionaries are capped.

use crate::infer::{self, ColType};
use hashbrown::HashTable;

/// Code reserved for a missing value in dictionary columns.
pub const NULL_CODE: u32 = 0;
/// Symbol reserved for a missing value in wide columns.
pub const NULL_WIDE: u64 = u64::MAX;

/// Default cap on distinct values held in one column's dictionary.
pub const DEFAULT_DICT_CAP: usize = 1 << 22;

/// Dictionary codes at the narrowest width that fits.
#[derive(Debug, Clone)]
pub enum Codes {
    U8(Vec<u8>),
    U16(Vec<u16>),
    U32(Vec<u32>),
}

impl Default for Codes {
    fn default() -> Self {
        Codes::U8(Vec::new())
    }
}

impl Codes {
    pub fn len(&self) -> usize {
        match self {
            Codes::U8(v) => v.len(),
            Codes::U16(v) => v.len(),
            Codes::U32(v) => v.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    #[inline]
    pub fn get(&self, i: usize) -> u32 {
        match self {
            Codes::U8(v) => u32::from(v[i]),
            Codes::U16(v) => u32::from(v[i]),
            Codes::U32(v) => v[i],
        }
    }

    #[inline]
    pub fn push(&mut self, code: u32) {
        match self {
            Codes::U8(v) => {
                if let Ok(c) = u8::try_from(code) {
                    v.push(c);
                } else {
                    self.widen(code);
                    self.push(code);
                }
            }
            Codes::U16(v) => {
                if let Ok(c) = u16::try_from(code) {
                    v.push(c);
                } else {
                    self.widen(code);
                    self.push(code);
                }
            }
            Codes::U32(v) => v.push(code),
        }
    }

    fn widen(&mut self, need: u32) {
        let next = match self {
            Codes::U8(v) if u16::try_from(need).is_ok() => {
                Codes::U16(v.iter().map(|&c| u16::from(c)).collect())
            }
            Codes::U8(v) => Codes::U32(v.iter().map(|&c| u32::from(c)).collect()),
            Codes::U16(v) => Codes::U32(v.iter().map(|&c| u32::from(c)).collect()),
            Codes::U32(_) => return,
        };
        *self = next;
    }

    /// Build from a full-width vector, choosing the narrowest representation.
    pub fn from_u32(v: Vec<u32>, max_code: u32) -> Self {
        if u8::try_from(max_code).is_ok() {
            Codes::U8(v.into_iter().map(|c| c as u8).collect())
        } else if u16::try_from(max_code).is_ok() {
            Codes::U16(v.into_iter().map(|c| c as u16).collect())
        } else {
            Codes::U32(v)
        }
    }

    pub fn to_u32(&self) -> Vec<u32> {
        match self {
            Codes::U8(v) => v.iter().map(|&c| u32::from(c)).collect(),
            Codes::U16(v) => v.iter().map(|&c| u32::from(c)).collect(),
            Codes::U32(v) => v.clone(),
        }
    }

    pub fn bytes_per_row(&self) -> usize {
        match self {
            Codes::U8(_) => 1,
            Codes::U16(_) => 2,
            Codes::U32(_) => 4,
        }
    }

    pub fn gather(&self, rows: &[u32]) -> Codes {
        match self {
            Codes::U8(v) => Codes::U8(rows.iter().map(|&r| v[r as usize]).collect()),
            Codes::U16(v) => Codes::U16(rows.iter().map(|&r| v[r as usize]).collect()),
            Codes::U32(v) => Codes::U32(rows.iter().map(|&r| v[r as usize]).collect()),
        }
    }
}

/// Distinct values of one column, stored back to back in a single arena.
/// Entry 0 is the missing value.
#[derive(Debug, Clone)]
pub struct Dictionary {
    arena: Vec<u8>,
    ends: Vec<u32>,
    index: HashTable<u32>,
    hasher: ahash::RandomState,
}

impl Default for Dictionary {
    fn default() -> Self {
        Self::new()
    }
}

impl Dictionary {
    pub fn new() -> Self {
        Dictionary {
            arena: Vec::new(),
            ends: vec![0],
            index: HashTable::new(),
            hasher: ahash::RandomState::new(),
        }
    }

    /// Number of entries, including the reserved missing entry.
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.len() <= 1
    }

    /// Distinct non-missing values.
    pub fn distinct(&self) -> usize {
        self.ends.len() - 1
    }

    #[inline]
    pub fn get(&self, code: u32) -> &[u8] {
        let c = code as usize;
        if c == 0 {
            return &[];
        }
        let start = self.ends[c - 1] as usize;
        let end = self.ends[c] as usize;
        &self.arena[start..end]
    }

    /// Code for `value`, inserting it if new. Returns `None` when the arena
    /// would overflow its 32-bit offsets.
    #[inline]
    pub fn intern(&mut self, value: &[u8]) -> Option<u32> {
        let hash = self.hasher.hash_one(value);
        let arena = &self.arena;
        let ends = &self.ends;
        let lookup = |c: &u32| {
            let c = *c as usize;
            &arena[ends[c - 1] as usize..ends[c] as usize] == value
        };
        if let Some(&code) = self.index.find(hash, lookup) {
            return Some(code);
        }
        let new_end = self.arena.len().checked_add(value.len())?;
        let new_end32 = u32::try_from(new_end).ok()?;
        let code = u32::try_from(self.ends.len()).ok()?;
        self.arena.extend_from_slice(value);
        self.ends.push(new_end32);
        let hasher = &self.hasher;
        let arena = &self.arena;
        let ends = &self.ends;
        self.index.insert_unique(hash, code, |c| {
            let c = *c as usize;
            hasher.hash_one(&arena[ends[c - 1] as usize..ends[c] as usize])
        });
        Some(code)
    }

    pub fn lookup(&self, value: &[u8]) -> Option<u32> {
        let hash = self.hasher.hash_one(value);
        self.index
            .find(hash, |c| {
                let c = *c as usize;
                &self.arena[self.ends[c - 1] as usize..self.ends[c] as usize] == value
            })
            .copied()
    }

    pub fn heap_bytes(&self) -> usize {
        self.arena.capacity() + self.ends.capacity() * 4 + self.index.capacity() * 5
    }

    /// Iterate `(code, bytes)` over non-missing entries.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &[u8])> {
        (1..self.ends.len() as u32).map(move |c| (c, self.get(c)))
    }
}

/// What the 8 bytes of a wide column hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WideKind {
    /// Keyed 64-bit fingerprint of the trimmed text. Equality only.
    Hash,
    /// Biased `i64` (see [`bias`]).
    Int,
    /// Canonical `f64` bits.
    Float,
    /// Days since 1970-01-01 as a biased `i64`.
    Date,
    /// Milliseconds since 1970-01-01T00:00 (wall clock as written) as a biased `i64`.
    DateTime,
}

#[derive(Debug, Clone)]
pub enum ColData {
    Dict { codes: Codes, dict: Dictionary },
    Wide { kind: WideKind, vals: Vec<u64> },
}

#[derive(Debug, Clone)]
pub struct Column {
    pub name: String,
    pub data: ColData,
    /// Missing cells.
    pub nulls: u64,
    /// Cells that failed to parse after a switch to typed wide storage.
    pub invalid: u64,
    /// Values kept from before a switch to wide storage, for pattern detection.
    pub sample: Option<Dictionary>,
}

impl Column {
    pub fn len(&self) -> usize {
        match &self.data {
            ColData::Dict { codes, .. } => codes.len(),
            ColData::Wide { vals, .. } => vals.len(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn is_wide(&self) -> bool {
        matches!(self.data, ColData::Wide { .. })
    }

    /// Size of the symbol alphabet including the missing symbol, when known
    /// without counting (dictionary columns only).
    pub fn radix(&self) -> Option<u64> {
        match &self.data {
            ColData::Dict { dict, .. } => Some(dict.len() as u64),
            ColData::Wide { .. } => None,
        }
    }

    pub fn heap_bytes(&self) -> usize {
        match &self.data {
            ColData::Dict { codes, dict } => {
                codes.len() * codes.bytes_per_row() + dict.heap_bytes()
            }
            ColData::Wide { vals, .. } => vals.len() * 8,
        }
    }

    /// The symbol for row `i`: a dictionary code or the wide value.
    #[inline]
    pub fn symbol(&self, i: usize) -> u64 {
        match &self.data {
            ColData::Dict { codes, .. } => u64::from(codes.get(i)),
            ColData::Wide { vals, .. } => vals[i],
        }
    }

    pub fn gather(&self, rows: &[u32]) -> Column {
        let data = match &self.data {
            ColData::Dict { codes, dict } => ColData::Dict {
                codes: codes.gather(rows),
                dict: dict.clone(),
            },
            ColData::Wide { kind, vals } => ColData::Wide {
                kind: *kind,
                vals: rows.iter().map(|&r| vals[r as usize]).collect(),
            },
        };
        Column {
            name: self.name.clone(),
            data,
            nulls: 0,
            invalid: 0,
            sample: None,
        }
    }

    /// The text of row `i`, if the column still holds it. `None` for a
    /// missing value and for fingerprinted text.
    pub fn render(&self, i: usize) -> Option<String> {
        match &self.data {
            ColData::Dict { codes, dict } => {
                let c = codes.get(i);
                (c != NULL_CODE).then(|| String::from_utf8_lossy(dict.get(c)).into_owned())
            }
            ColData::Wide { kind, vals } => {
                let s = vals[i];
                if s == NULL_WIDE {
                    return None;
                }
                match kind {
                    WideKind::Hash => None,
                    WideKind::Int => Some(unbias(s).to_string()),
                    WideKind::Float => Some(f64::from_bits(s).to_string()),
                    WideKind::Date => {
                        let (y, m, d) = infer::civil_from_days(unbias(s));
                        Some(format!("{y:04}-{m:02}-{d:02}"))
                    }
                    WideKind::DateTime => {
                        let ms = unbias(s);
                        let (y, m, d) = infer::civil_from_days(ms.div_euclid(86_400_000));
                        let r = ms.rem_euclid(86_400_000);
                        Some(format!(
                            "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}",
                            r / 3_600_000,
                            r % 3_600_000 / 60_000,
                            r % 60_000 / 1000
                        ))
                    }
                }
            }
        }
    }

    /// A dictionary column from already-encoded parts.
    pub fn from_dict(name: String, codes: Vec<u32>, dict: Dictionary) -> Column {
        let max = dict.len().saturating_sub(1) as u32;
        let nulls = codes.iter().filter(|&&c| c == NULL_CODE).count() as u64;
        Column {
            name,
            data: ColData::Dict {
                codes: Codes::from_u32(codes, max),
                dict,
            },
            nulls,
            invalid: 0,
            sample: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Table {
    pub columns: Vec<Column>,
    pub rows: usize,
    /// Records whose field count differed from the header.
    pub ragged_rows: u64,
}

/// Make a column name safe to show to a reader who should not see data:
/// control characters removed, length capped.
pub fn sanitise_name(name: &str) -> String {
    let cleaned: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
    cleaned.trim().to_string()
}

impl Table {
    /// Rename columns for output to a party that must not see cell values.
    /// Names are cleaned with [`sanitise_name`]; a name for which `suspect`
    /// returns true (it looks like a data value, so the file probably has no
    /// header row) is replaced by its position. Returns how many were replaced.
    pub fn redact_names(&mut self, suspect: impl Fn(&str) -> bool) -> usize {
        let mut replaced = 0;
        let mut seen = std::collections::HashSet::new();
        for (i, col) in self.columns.iter_mut().enumerate() {
            let mut name = sanitise_name(&col.name);
            if name.is_empty() || suspect(&name) {
                name = format!("column_{}", i + 1);
                replaced += 1;
            }
            while !seen.insert(name.clone()) {
                name = format!("{name}_{}", i + 1);
            }
            col.name = name;
        }
        replaced
    }

    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns
            .iter()
            .position(|c| c.name == name)
            .or_else(|| {
                let lower = name.to_ascii_lowercase();
                self.columns
                    .iter()
                    .position(|c| c.name.to_ascii_lowercase() == lower)
            })
    }

    pub fn heap_bytes(&self) -> usize {
        self.columns.iter().map(Column::heap_bytes).sum()
    }

    /// The rows at `rows`, in that order, sharing dictionaries by clone.
    pub fn gather(&self, rows: &[u32]) -> Table {
        Table {
            columns: self.columns.iter().map(|c| c.gather(rows)).collect(),
            rows: rows.len(),
            ragged_rows: 0,
        }
    }
}

/// Options for building a table.
#[derive(Debug, Clone)]
pub struct BuildOptions {
    pub dict_cap: usize,
    /// Cell values (after trimming) treated as missing.
    pub null_tokens: Vec<Vec<u8>>,
}

impl Default for BuildOptions {
    fn default() -> Self {
        BuildOptions {
            dict_cap: DEFAULT_DICT_CAP,
            null_tokens: ["", "NA", "N/A", "n/a", "null", "NULL", "NaN", "nan", "?"]
                .iter()
                .map(|s| s.as_bytes().to_vec())
                .collect(),
        }
    }
}

struct ColBuilder {
    name: String,
    data: ColData,
    nulls: u64,
    invalid: u64,
    sample: Option<Dictionary>,
}

/// One keyed hasher for the whole process, so that fingerprints of the same
/// text agree across columns and across files (needed for linkage). The key is
/// random per run: fingerprints mean nothing outside the process.
static FINGERPRINT: std::sync::LazyLock<ahash::RandomState> =
    std::sync::LazyLock::new(ahash::RandomState::new);

/// Keyed 64-bit fingerprint of a byte string, never equal to [`NULL_WIDE`].
pub fn fingerprint(value: &[u8]) -> u64 {
    let h = FINGERPRINT.hash_one(value);
    if h == NULL_WIDE {
        0
    } else {
        h
    }
}

#[inline]
fn trim(mut b: &[u8]) -> &[u8] {
    while let [first, rest @ ..] = b {
        if first.is_ascii_whitespace() {
            b = rest;
        } else {
            break;
        }
    }
    while let [rest @ .., last] = b {
        if last.is_ascii_whitespace() {
            b = rest;
        } else {
            break;
        }
    }
    b
}

/// Store a signed value so that unsigned order matches signed order and the
/// missing sentinel (`u64::MAX`, which would be `i64::MAX`) stays free.
#[inline]
pub fn bias(x: i64) -> u64 {
    (x as u64) ^ (1 << 63)
}

/// Inverse of [`bias`].
#[inline]
pub fn unbias(s: u64) -> i64 {
    (s ^ (1 << 63)) as i64
}

/// Encode a typed value for wide storage. `None` when it does not parse.
pub fn wide_encode(kind: WideKind, value: &[u8]) -> Option<u64> {
    let v = match kind {
        WideKind::Hash => fingerprint(value),
        WideKind::Int => bias(infer::parse_int(value)?),
        WideKind::Float => {
            let f = infer::parse_float(value)?;
            let f = if f == 0.0 { 0.0 } else { f };
            f.to_bits()
        }
        WideKind::Date => bias(infer::parse_date(value)?),
        WideKind::DateTime => bias(infer::parse_datetime(value)?.0),
    };
    Some(v)
}

impl ColBuilder {
    fn new(name: String) -> Self {
        ColBuilder {
            name,
            data: ColData::Dict {
                codes: Codes::default(),
                dict: Dictionary::new(),
            },
            nulls: 0,
            invalid: 0,
            sample: None,
        }
    }

    #[inline]
    fn push(&mut self, raw: &[u8], opts: &BuildOptions) {
        let v = trim(raw);
        let is_null = v.is_empty() || opts.null_tokens.iter().any(|t| t.as_slice() == v);
        if is_null {
            self.nulls += 1;
        }
        // `true` when the current row still has to be stored after a spill.
        let pending = match &mut self.data {
            ColData::Dict { codes, dict } => {
                if is_null {
                    codes.push(NULL_CODE);
                    return;
                }
                match dict.intern(v) {
                    Some(code) => {
                        codes.push(code);
                        if dict.distinct() <= opts.dict_cap {
                            return;
                        }
                        false
                    }
                    // The arena is full: this value was not stored.
                    None => true,
                }
            }
            ColData::Wide { vals, .. } => {
                if is_null {
                    vals.push(NULL_WIDE);
                } else {
                    self.push_wide(v);
                }
                return;
            }
        };
        self.spill();
        if pending {
            self.push_wide(v);
        }
    }

    fn push_wide(&mut self, v: &[u8]) {
        if let ColData::Wide { kind, vals } = &mut self.data {
            if let Some(x) = wide_encode(*kind, v) {
                vals.push(x);
            } else {
                self.invalid += 1;
                vals.push(NULL_WIDE);
            }
        }
    }

    /// Convert dictionary storage to wide storage.
    fn spill(&mut self) {
        let ColData::Dict { codes, dict } = std::mem::replace(
            &mut self.data,
            ColData::Wide {
                kind: WideKind::Hash,
                vals: Vec::new(),
            },
        ) else {
            return;
        };
        let kind = match infer::infer_dictionary(&dict).ty {
            ColType::Int => WideKind::Int,
            ColType::Float => WideKind::Float,
            ColType::Date => WideKind::Date,
            ColType::DateTime => WideKind::DateTime,
            _ => WideKind::Hash,
        };
        let table: Vec<u64> = (0..dict.len() as u32)
            .map(|c| {
                if c == NULL_CODE {
                    NULL_WIDE
                } else {
                    wide_encode(kind, dict.get(c)).unwrap_or(NULL_WIDE)
                }
            })
            .collect();
        let n = codes.len();
        let mut vals = Vec::with_capacity(n + n / 4);
        for i in 0..n {
            vals.push(table[codes.get(i) as usize]);
        }
        self.data = ColData::Wide { kind, vals };
        self.sample = Some(dict);
    }

    fn finish(self) -> Column {
        Column {
            name: self.name,
            data: self.data,
            nulls: self.nulls,
            invalid: self.invalid,
            sample: self.sample,
        }
    }
}

/// Streaming builder: feed header then records.
pub struct TableBuilder {
    cols: Vec<ColBuilder>,
    rows: usize,
    ragged: u64,
    opts: BuildOptions,
}

impl TableBuilder {
    pub fn new<S: AsRef<str>>(header: &[S], opts: BuildOptions) -> Self {
        let mut seen = std::collections::HashMap::<String, usize>::new();
        let cols = header
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let mut name = h.as_ref().trim().trim_start_matches('\u{feff}').to_string();
                if name.is_empty() {
                    name = format!("column_{}", i + 1);
                }
                let count = seen.entry(name.clone()).or_insert(0);
                *count += 1;
                if *count > 1 {
                    name = format!("{name}_{count}");
                }
                ColBuilder::new(name)
            })
            .collect();
        TableBuilder {
            cols,
            rows: 0,
            ragged: 0,
            opts,
        }
    }

    pub fn width(&self) -> usize {
        self.cols.len()
    }

    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Push one record. Missing trailing fields are treated as missing values;
    /// surplus fields are ignored. Either way the record is counted as ragged.
    pub fn push_record<'a, I>(&mut self, fields: I)
    where
        I: IntoIterator<Item = &'a [u8]>,
    {
        let mut it = fields.into_iter();
        let mut got = 0usize;
        for col in &mut self.cols {
            if let Some(f) = it.next() {
                got += 1;
                col.push(f, &self.opts);
            } else {
                col.push(b"", &self.opts);
            }
        }
        if got < self.cols.len() || it.next().is_some() {
            self.ragged += 1;
        }
        self.rows += 1;
    }

    /// Push a batch of CSV records, encoding columns in parallel when the
    /// `parallel` feature is on.
    pub fn push_batch(&mut self, batch: &[csv::ByteRecord]) {
        let width = self.cols.len();
        self.ragged += batch.iter().filter(|r| r.len() != width).count() as u64;
        let opts = &self.opts;
        let work = |(j, col): (usize, &mut ColBuilder)| {
            for rec in batch {
                col.push(rec.get(j).unwrap_or(b""), opts);
            }
        };
        #[cfg(feature = "parallel")]
        {
            use rayon::prelude::*;
            if batch.len() >= 4096 {
                self.cols.par_iter_mut().enumerate().for_each(work);
            } else {
                self.cols.iter_mut().enumerate().for_each(work);
            }
        }
        #[cfg(not(feature = "parallel"))]
        self.cols.iter_mut().enumerate().for_each(work);
        self.rows += batch.len();
    }

    /// Push `rows` rows column by column. `fill(column, sink)` must call
    /// `sink` exactly `rows` times, once per cell in row order. Columns are
    /// filled in parallel when the `parallel` feature is on.
    pub fn push_column_batch<F>(&mut self, rows: usize, fill: F)
    where
        F: Fn(usize, &mut dyn FnMut(&[u8])) + Sync,
    {
        let opts = &self.opts;
        let work = |(j, col): (usize, &mut ColBuilder)| {
            let mut pushed = 0usize;
            fill(j, &mut |cell: &[u8]| {
                if pushed < rows {
                    col.push(cell, opts);
                    pushed += 1;
                }
            });
            // Keep columns the same length even if the caller under-fills.
            while pushed < rows {
                col.push(b"", opts);
                pushed += 1;
            }
        };
        #[cfg(feature = "parallel")]
        {
            use rayon::prelude::*;
            self.cols.par_iter_mut().enumerate().for_each(work);
        }
        #[cfg(not(feature = "parallel"))]
        self.cols.iter_mut().enumerate().for_each(work);
        self.rows += rows;
    }

    pub fn finish(self) -> Table {
        Table {
            columns: self.cols.into_iter().map(ColBuilder::finish).collect(),
            rows: self.rows,
            ragged_rows: self.ragged,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(rows: &[&[&str]], header: &[&str], cap: usize) -> Table {
        let mut b = TableBuilder::new(
            header,
            BuildOptions {
                dict_cap: cap,
                ..BuildOptions::default()
            },
        );
        for r in rows {
            b.push_record(r.iter().map(|s| s.as_bytes()));
        }
        b.finish()
    }

    #[test]
    fn interning_and_nulls() {
        let t = build(
            &[&["a", " 1 "], &["b", ""], &["a", "NA"], &["a", "1"]],
            &["x", "y"],
            100,
        );
        assert_eq!(t.rows, 4);
        assert_eq!(t.columns[0].symbol(0), t.columns[0].symbol(2));
        assert_ne!(t.columns[0].symbol(0), t.columns[0].symbol(1));
        assert_eq!(t.columns[1].nulls, 2);
        assert_eq!(t.columns[1].symbol(0), t.columns[1].symbol(3));
        assert_eq!(t.columns[1].symbol(1), u64::from(NULL_CODE));
    }

    #[test]
    fn widening_keeps_codes() {
        let mut c = Codes::default();
        for i in 0..70_000u32 {
            c.push(i);
        }
        assert!(matches!(c, Codes::U32(_)));
        for i in (0..70_000usize).step_by(977) {
            assert_eq!(c.get(i), i as u32);
        }
    }

    #[test]
    fn spill_to_int_preserves_equality() {
        let vals: Vec<String> = (0..50).map(|i| (i % 37).to_string()).collect();
        let rows: Vec<Vec<&str>> = vals.iter().map(|v| vec![v.as_str()]).collect();
        let rows_ref: Vec<&[&str]> = rows.iter().map(Vec::as_slice).collect();
        let t = build(&rows_ref, &["n"], 10);
        let col = &t.columns[0];
        assert!(matches!(
            col.data,
            ColData::Wide {
                kind: WideKind::Int,
                ..
            }
        ));
        assert_eq!(col.len(), 50);
        for i in 0..50 {
            assert_eq!(unbias(col.symbol(i)), (i % 37) as i64);
        }
    }

    #[test]
    fn spill_to_hash_preserves_equality() {
        let vals: Vec<String> = (0..60).map(|i| format!("id-{}", i % 41)).collect();
        let rows: Vec<Vec<&str>> = vals.iter().map(|v| vec![v.as_str()]).collect();
        let rows_ref: Vec<&[&str]> = rows.iter().map(Vec::as_slice).collect();
        let t = build(&rows_ref, &["id"], 8);
        let col = &t.columns[0];
        assert!(col.is_wide());
        assert_eq!(col.len(), 60);
        for i in 0..60 {
            for j in 0..60 {
                assert_eq!(col.symbol(i) == col.symbol(j), i % 41 == j % 41);
            }
        }
    }

    #[test]
    fn column_batches_and_redaction() {
        let mut b = TableBuilder::new(&["a", "b"], BuildOptions::default());
        b.push_column_batch(3, |j, sink| {
            for i in 0..3 {
                sink(format!("{j}-{i}").as_bytes());
            }
        });
        // Under-filling pads with missing values.
        b.push_column_batch(2, |_, sink| sink(b"x"));
        let mut t = b.finish();
        assert_eq!(t.rows, 5);
        assert_eq!(t.columns[1].render(2).unwrap(), "1-2");
        assert_eq!(t.columns[0].render(3).unwrap(), "x");
        assert!(t.columns[0].render(4).is_none());
        t.columns[0].name = "evil\u{7}\nname".replace("\\u{7}", "\u{7}");
        t.columns[1].name = "42".into();
        let n = t.redact_names(|s| s.parse::<f64>().is_ok());
        assert_eq!(n, 1);
        assert_eq!(t.columns[1].name, "column_2");
        assert!(!t.columns[0].name.chars().any(char::is_control));
        assert_eq!(sanitise_name(&"x".repeat(200)).len(), 64);
    }

    #[test]
    fn ragged_rows_are_counted() {
        let t = build(&[&["a"], &["a", "b", "c"], &["a", "b"]], &["x", "y"], 10);
        assert_eq!(t.ragged_rows, 2);
        assert_eq!(t.rows, 3);
    }

    #[test]
    fn duplicate_and_empty_headers_are_renamed() {
        let b = TableBuilder::new(&["a", "a", ""], BuildOptions::default());
        let t = b.finish();
        let names: Vec<_> = t.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["a", "a_2", "column_3"]);
    }
}
