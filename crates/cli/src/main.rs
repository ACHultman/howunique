//! howunique: how identifying is this dataset before I share it?
//!
//! Everything runs locally. The program opens the files it is given and
//! writes the outputs it is asked for. It makes no network connections and
//! has no telemetry.

mod input;
mod mcp;

use clap::{Args, Parser, Subcommand, ValueEnum};
use howunique_core::aggregate::{
    check_cells, check_differencing, histogram, read_counts, release_histogram, Cell, Histogram,
};
use howunique_core::audit::{apply_policy, audit, resolve, AuditOptions, Policy};
use howunique_core::detect::profile;
use howunique_core::dp::{Domain, Ledger, LedgerEntry, OsEntropy, Rational, ReleaseSpec};
use howunique_core::generalise::{ladder, Ladder};
use howunique_core::io::CsvOptions;
use howunique_core::lattice::SearchOptions;
use howunique_core::linkage::linkage;
use howunique_core::remedy::{remedy, suppression_mask, RemedyOptions};
use howunique_core::report;
use howunique_core::synth::{write_csv, Kind, SynthOptions};
use howunique_core::table::{BuildOptions, Table, DEFAULT_DICT_CAP};
use input::{InputFormat, InputOptions};
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::process::ExitCode;

const AFTER_HELP: &str = "Exit codes: 0 success, 1 a policy threshold was violated, 2 bad usage or unreadable input.\nNothing is sent anywhere. Docs: https://github.com/ACHultman/howunique";

#[derive(Parser)]
#[command(name = "howunique", version, about, after_help = AFTER_HELP, max_term_width = 100)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Measure how identifying a CSV or Parquet file is
    Audit(AuditArgs),
    /// Measure generalisations and find the cheapest set that reaches a target k
    Fix(FixArgs),
    /// Count how many rows would link to an auxiliary file on shared columns
    Link(LinkArgs),
    /// Check a table of counts for small cells, undoable suppression and differencing
    Cells(CellsArgs),
    /// Release counts with differential privacy (discrete Laplace noise)
    Release(ReleaseArgs),
    /// Run as an MCP server on stdio, read-only, restricted to allowed directories
    Mcp(McpArgs),
    /// Write synthetic demo data to stdout
    Synth(SynthArgs),
}

#[derive(Args, Clone)]
struct InputArgs {
    /// Input format; by default decided by magic bytes and file extension
    #[arg(long, value_enum, default_value = "auto", global = false)]
    input_format: InputFormat,
    /// Field delimiter for text input: one character, or "tab". Sniffed by default
    #[arg(long, value_name = "CHAR")]
    delimiter: Option<String>,
    /// The first record is data, not column names
    #[arg(long)]
    no_header: bool,
    /// A cell value to treat as missing, in addition to the defaults (repeatable)
    #[arg(long = "null", value_name = "TEXT")]
    null: Vec<String>,
    /// Distinct values per column held in a dictionary before switching to 8-byte storage
    #[arg(long, default_value_t = DEFAULT_DICT_CAP, value_name = "N")]
    dict_cap: usize,
}

impl InputArgs {
    fn options(&self) -> Result<InputOptions, String> {
        let delimiter = match self.delimiter.as_deref() {
            None => None,
            Some("tab" | "\\t" | "\t") => Some(b'\t'),
            Some(s) if s.len() == 1 => Some(s.as_bytes()[0]),
            Some(s) => {
                return Err(format!(
                    "delimiter must be one character or \"tab\", got {s:?}"
                ))
            }
        };
        let mut build = BuildOptions {
            dict_cap: self.dict_cap.max(1),
            ..BuildOptions::default()
        };
        build
            .null_tokens
            .extend(self.null.iter().map(|s| s.trim().as_bytes().to_vec()));
        Ok(InputOptions {
            format: self.input_format,
            csv: CsvOptions {
                delimiter,
                no_header: self.no_header,
                build,
                ..CsvOptions::default()
            },
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Format {
    Text,
    Json,
    Html,
}

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum PlainFormat {
    Text,
    Json,
}

#[derive(Args)]
struct AuditArgs {
    /// File to audit, or - for CSV on stdin
    file: String,
    /// Quasi-identifier columns (comma separated). Default: every column that is not
    /// sensitive, excluded, constant or identifying on its own
    #[arg(long, value_delimiter = ',', value_name = "COLS")]
    qi: Option<Vec<String>>,
    /// Sensitive columns to check for l-diversity and t-closeness
    #[arg(long, value_delimiter = ',', value_name = "COLS")]
    sensitive: Vec<String>,
    /// Columns to leave out entirely
    #[arg(long, value_delimiter = ',', value_name = "COLS")]
    exclude: Vec<String>,
    /// The file is a random sample of this fraction of the population (0 < f <= 1)
    #[arg(long, value_name = "F", conflicts_with = "population")]
    sampling_fraction: Option<f64>,
    /// Size of the population the file was sampled from
    #[arg(long, value_name = "N")]
    population: Option<f64>,
    /// Largest column combination to search
    #[arg(long, default_value_t = 4, value_name = "N")]
    max_qi_size: usize,
    /// Report a combination once this share of rows is unique on it
    #[arg(long, default_value_t = 0.5, value_name = "SHARE")]
    qi_threshold: f64,
    /// Cap on exact groupings during the search
    #[arg(long, default_value_t = 5000, value_name = "N")]
    max_evals: usize,
    /// Skip the combination search
    #[arg(long)]
    no_search: bool,
    /// What to print on stdout
    #[arg(long, value_enum, default_value = "text")]
    format: Format,
    /// Also write the JSON report to this path
    #[arg(long, value_name = "PATH")]
    json: Option<PathBuf>,
    /// Also write the self-contained HTML report to this path
    #[arg(long, value_name = "PATH")]
    html: Option<PathBuf>,
    #[command(flatten)]
    policy: PolicyArgs,
    #[command(flatten)]
    input: InputArgs,
}

#[derive(Args)]
#[command(next_help_heading = "Policy (exit 1 when violated)")]
struct PolicyArgs {
    /// Require k-anonymity of at least K on the quasi-identifiers
    #[arg(long, value_name = "K")]
    min_k: Option<u32>,
    /// Allow at most this share of unique rows
    #[arg(long, value_name = "SHARE")]
    max_unique: Option<f64>,
    /// Allow at most this estimated share of population-unique rows
    #[arg(long, value_name = "SHARE")]
    max_population_unique: Option<f64>,
    /// Allow at most SHARE of rows in groups smaller than K, as K:SHARE (K in 2,3,5,10,20)
    #[arg(long, value_name = "K:SHARE")]
    max_below: Option<String>,
    /// Fail if any column identifies rows on its own
    #[arg(long)]
    no_direct_identifiers: bool,
    /// Require distinct l-diversity of at least L for every sensitive column
    #[arg(long, value_name = "L")]
    min_l: Option<u32>,
    /// Require t-closeness of at most T for every sensitive column
    #[arg(long, value_name = "T")]
    max_t: Option<f64>,
}

impl PolicyArgs {
    fn policy(&self) -> Result<Policy, String> {
        let max_below = match &self.max_below {
            None => None,
            Some(s) => {
                let (k, share) = s
                    .split_once(':')
                    .ok_or("--max-below takes K:SHARE, for example 5:0.01")?;
                Some((
                    k.trim()
                        .parse()
                        .map_err(|_| "--max-below: K must be a whole number")?,
                    share
                        .trim()
                        .parse()
                        .map_err(|_| "--max-below: SHARE must be a number")?,
                ))
            }
        };
        Ok(Policy {
            min_k: self.min_k,
            max_unique: self.max_unique,
            max_population_unique: self.max_population_unique,
            max_below,
            no_direct_identifiers: self.no_direct_identifiers,
            min_l: self.min_l,
            max_t: self.max_t,
        })
    }
}

#[derive(Args)]
struct FixArgs {
    /// File to analyse
    file: String,
    /// Target: every group has at least K rows
    #[arg(short, long, default_value_t = 5, value_name = "K")]
    k: u32,
    /// Quasi-identifier columns. Default as for audit
    #[arg(long, value_delimiter = ',', value_name = "COLS")]
    qi: Option<Vec<String>>,
    /// Sensitive columns: never generalised, kept out of the default quasi-identifiers
    #[arg(long, value_delimiter = ',', value_name = "COLS")]
    sensitive: Vec<String>,
    /// Columns to leave out of the analysis
    #[arg(long, value_delimiter = ',', value_name = "COLS")]
    exclude: Vec<String>,
    /// Largest share of rows that may be suppressed
    #[arg(long, default_value_t = 0.02, value_name = "SHARE")]
    max_suppression: f64,
    /// Cap on lattice nodes grouped. Each one is a pass over the table
    #[arg(long, default_value_t = 5000, value_name = "N")]
    max_evals: usize,
    /// Write the transformed file here as CSV
    #[arg(long, value_name = "PATH")]
    write: Option<PathBuf>,
    /// Columns to drop from the written file (for example direct identifiers)
    #[arg(long, value_delimiter = ',', value_name = "COLS")]
    drop: Vec<String>,
    #[arg(long, value_enum, default_value = "text")]
    format: PlainFormat,
    #[command(flatten)]
    input: InputArgs,
}

#[derive(Args)]
struct LinkArgs {
    /// The file you intend to release
    file: String,
    /// The auxiliary file an attacker might hold
    #[arg(long, value_name = "FILE")]
    aux: String,
    /// Columns to join on: name, or `name=name_in_aux` (comma separated)
    #[arg(long, value_delimiter = ',', required = true, value_name = "COLS")]
    on: Vec<String>,
    #[arg(long, value_enum, default_value = "text")]
    format: PlainFormat,
    #[command(flatten)]
    input: InputArgs,
}

#[derive(Args)]
struct CellsArgs {
    /// A table of counts: one row per cell
    file: String,
    /// The column holding the counts
    #[arg(long, value_name = "COL")]
    count: String,
    /// Dimension columns. Default: every other column
    #[arg(long, value_delimiter = ',', value_name = "COLS")]
    dims: Option<Vec<String>>,
    /// Counts below this are small
    #[arg(long, default_value_t = 5, value_name = "N")]
    threshold: u64,
    /// A second table to difference against, cell by cell
    #[arg(long, value_name = "FILE")]
    compare: Option<String>,
    /// Count column of the second table. Default: same name
    #[arg(long, value_name = "COL")]
    compare_count: Option<String>,
    /// Exit 1 if any small cell, recoverable small cell or small difference is found
    #[arg(long)]
    strict: bool,
    #[arg(long, value_enum, default_value = "text")]
    format: PlainFormat,
    #[command(flatten)]
    input: InputArgs,
}

#[derive(Args)]
struct ReleaseArgs {
    /// Row-level data (with --by) or a table of counts (with --count)
    file: String,
    /// Count rows grouped by these columns
    #[arg(
        long,
        value_delimiter = ',',
        value_name = "COLS",
        conflicts_with = "count",
        required_unless_present = "count"
    )]
    by: Option<Vec<String>>,
    /// Column identifying the contributor of each row, for contribution bounding
    #[arg(long, value_name = "COL", requires = "by")]
    user: Option<String>,
    /// The file is already a table of counts held in this column
    #[arg(long, value_name = "COL")]
    count: Option<String>,
    /// Privacy parameter: a decimal or a fraction such as 1/2. Kept exact
    #[arg(long, value_name = "EPS")]
    epsilon: String,
    /// Most rows one person contributes across all cells (the sensitivity)
    #[arg(long, default_value_t = 1, value_name = "M")]
    max_contribution: u64,
    /// The set of cells is public knowledge: release every combination of the grouping
    /// values, zeros included. Gives pure epsilon-DP
    #[arg(long, conflicts_with = "delta")]
    public_domain: bool,
    /// Withhold noisy counts below a threshold so that which cells exist is protected.
    /// Gives (epsilon, delta)-DP
    #[arg(long, value_name = "DELTA", required_unless_present = "public_domain")]
    delta: Option<f64>,
    /// Privacy ledger file: records this release and refuses to exceed the budget
    #[arg(long, value_name = "PATH")]
    ledger: Option<PathBuf>,
    /// Total epsilon budget, needed when the ledger file does not exist yet
    #[arg(long, value_name = "EPS", requires = "ledger")]
    budget: Option<String>,
    /// A label for the ledger entry
    #[arg(long, default_value = "release", value_name = "TEXT")]
    label: String,
    /// Keep negative noisy counts instead of clamping them to zero
    #[arg(long)]
    keep_negative: bool,
    /// Write the released table here instead of stdout
    #[arg(short, long, value_name = "PATH")]
    output: Option<PathBuf>,
    #[command(flatten)]
    input: InputArgs,
}

#[derive(Args)]
struct McpArgs {
    /// Directory the server may read files from (repeatable, at least one)
    #[arg(long, required = true, value_name = "DIR")]
    allow: Vec<PathBuf>,
    /// Largest file the server will open, in bytes
    #[arg(long, default_value_t = 2 * 1024 * 1024 * 1024, value_name = "BYTES")]
    max_bytes: u64,
}

#[derive(Clone, Copy, ValueEnum)]
enum SynthKind {
    Patients,
    Roll,
    Noise,
}

#[derive(Args)]
struct SynthArgs {
    #[arg(long, value_enum, default_value = "patients")]
    kind: SynthKind,
    #[arg(long, default_value_t = 10_000)]
    rows: u64,
    /// Population the patients are sampled from. Default: 20 times the rows
    #[arg(long)]
    population: Option<u64>,
    #[arg(long, default_value_t = 1)]
    seed: u64,
}

/// What a command ended with.
enum Outcome {
    Ok,
    PolicyViolated,
}

fn write_stdout(s: &str) -> Result<(), String> {
    let stdout = io::stdout();
    let mut lock = stdout.lock();
    match lock.write_all(s.as_bytes()).and_then(|()| lock.flush()) {
        Ok(()) => Ok(()),
        // A closed pipe (`| head`) is not an error worth reporting.
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
        Err(e) => Err(format!("cannot write to stdout: {e}")),
    }
}

fn json<T: serde::Serialize>(v: &T) -> Result<String, String> {
    serde_json::to_string_pretty(v)
        .map(|mut s| {
            s.push('\n');
            s
        })
        .map_err(|e| format!("cannot serialise the report: {e}"))
}

fn source_label(path: &str) -> String {
    if path == "-" {
        return "stdin".into();
    }
    std::path::Path::new(path)
        .file_name()
        .map_or_else(|| path.to_string(), |f| f.to_string_lossy().into_owned())
}

fn run_audit(a: &AuditArgs) -> Result<Outcome, String> {
    let policy = a.policy.policy()?;
    let table = input::load(&a.file, &a.input.options()?)?;
    let opts = AuditOptions {
        qi: a.qi.clone(),
        sensitive: a.sensitive.clone(),
        exclude: a.exclude.clone(),
        sampling_fraction: a.sampling_fraction,
        population: a.population,
        search: SearchOptions {
            max_size: a.max_qi_size.max(1),
            threshold: a.qi_threshold,
            max_evals: a.max_evals,
            ..SearchOptions::default()
        },
        skip_search: a.no_search,
    };
    let mut rep = audit(&table, &source_label(&a.file), &opts)?;
    apply_policy(&mut rep, &policy);
    if let Some(p) = &a.json {
        std::fs::write(p, json(&rep)?).map_err(|e| format!("cannot write {}: {e}", p.display()))?;
    }
    if let Some(p) = &a.html {
        std::fs::write(p, report::render_html(&rep))
            .map_err(|e| format!("cannot write {}: {e}", p.display()))?;
    }
    write_stdout(&match a.format {
        Format::Text => report::render_text(&rep),
        Format::Json => json(&rep)?,
        Format::Html => report::render_html(&rep),
    })?;
    Ok(match &rep.policy {
        Some(p) if !p.passed => Outcome::PolicyViolated,
        _ => Outcome::Ok,
    })
}

/// The quasi-identifier columns `fix` works on, as indices.
fn fix_columns(table: &Table, a: &FixArgs) -> Result<Vec<usize>, String> {
    if let Some(q) = &a.qi {
        let mut cols = resolve(table, q)?;
        cols.sort_unstable();
        cols.dedup();
        return Ok(cols);
    }
    // Same default as audit: reuse its choice.
    let rep = audit(
        table,
        "",
        &AuditOptions {
            sensitive: a.sensitive.clone(),
            exclude: a.exclude.clone(),
            skip_search: true,
            ..AuditOptions::default()
        },
    )?;
    resolve(table, &rep.headline.quasi_identifiers)
}

fn run_fix(a: &FixArgs) -> Result<Outcome, String> {
    let in_opts = a.input.options()?;
    let table = input::load(&a.file, &in_opts)?;
    let qi = fix_columns(&table, a)?;
    if qi.is_empty() {
        return Err("no quasi-identifier columns to work on".into());
    }
    let drop = resolve(&table, &a.drop)?;
    let profiles: Vec<_> = qi
        .iter()
        .map(|&c| profile(&table.columns[c], table.rows))
        .collect();
    let ladders: Vec<Ladder> = qi
        .iter()
        .zip(&profiles)
        .map(|(&c, p)| ladder(&table.columns[c], c, &p.inference, p.distinct, table.rows))
        .collect();
    let rem = remedy(
        &table,
        &ladders,
        &RemedyOptions {
            target_k: a.k,
            max_suppression: a.max_suppression,
            max_evals: a.max_evals,
        },
    );
    let qi_names: Vec<String> = qi.iter().map(|&c| table.columns[c].name.clone()).collect();
    let mut wrote = None;
    if let Some(out) = &a.write {
        let plan = rem
            .plan
            .as_ref()
            .ok_or("no plan reaches the target, so nothing was written")?;
        let mask = suppression_mask(&table, &ladders, plan);
        // Per column: None = keep raw; Some(i) = ladder i at the planned rung.
        let mut action: Vec<Option<usize>> = vec![None; table.columns.len()];
        for (i, lad) in ladders.iter().enumerate() {
            action[lad.col] = Some(i);
        }
        let dropped: Vec<bool> = (0..table.columns.len())
            .map(|c| {
                drop.contains(&c)
                    || action[c].is_some_and(|i| {
                        ladders[i].levels[plan.node[i]].rule
                            == howunique_core::generalise::Rule::Drop
                    })
            })
            .collect();
        let file = std::fs::File::create(out)
            .map_err(|e| format!("cannot create {}: {e}", out.display()))?;
        let mut w = csv::Writer::from_writer(BufWriter::new(file));
        let nulls = &in_opts.csv.build.null_tokens;
        let mut written = 0u64;
        input::visit_rows(&a.file, &in_opts, |row, cells| {
            let mut rec: Vec<Vec<u8>> = Vec::with_capacity(cells.len());
            match row {
                None => {
                    for (c, col) in table.columns.iter().enumerate() {
                        if !dropped[c] {
                            rec.push(col.name.as_bytes().to_vec());
                        }
                    }
                }
                Some(r) => {
                    if mask.get(r).copied().unwrap_or(true) {
                        return Ok(());
                    }
                    for c in 0..table.columns.len() {
                        if dropped[c] {
                            continue;
                        }
                        let cell: &[u8] = cells.get(c).map_or(&[], Vec::as_slice);
                        let trimmed = cell.trim_ascii();
                        let out_cell = match action[c] {
                            Some(i)
                                if !trimmed.is_empty() && !nulls.iter().any(|t| t == trimmed) =>
                            {
                                ladders[i].levels[plan.node[i]]
                                    .render(&table.columns[c], profiles[i].ty, trimmed)
                                    .map_or_else(|| cell.to_vec(), String::into_bytes)
                            }
                            _ => cell.to_vec(),
                        };
                        rec.push(out_cell);
                    }
                    written += 1;
                }
            }
            w.write_record(&rec)
                .map_err(|e| format!("write error: {e}"))
        })?;
        w.flush().map_err(|e| format!("write error: {e}"))?;
        wrote = Some((out.clone(), written));
    }
    let mut text = match a.format {
        PlainFormat::Text => report::render_remedy_text(&rem, &qi_names),
        PlainFormat::Json => json(&rem)?,
    };
    if let (Some((path, rows)), PlainFormat::Text) = (&wrote, a.format) {
        text.push_str(&format!(
            "\nWrote {} rows to {}. Audit that file before sharing it: howunique audit {}\n",
            report::thousands(*rows),
            path.display(),
            path.display()
        ));
    }
    write_stdout(&text)?;
    Ok(Outcome::Ok)
}

fn run_link(a: &LinkArgs) -> Result<Outcome, String> {
    let opts = a.input.options()?;
    let data = input::load(&a.file, &opts)?;
    let aux = input::load(&a.aux, &opts)?;
    let mut on = Vec::new();
    for spec in &a.on {
        let (d, x) = spec.split_once('=').unwrap_or((spec, spec));
        let di = data
            .column_index(d.trim())
            .ok_or_else(|| format!("no column named {:?} in {}", d.trim(), a.file))?;
        let xi = aux
            .column_index(x.trim())
            .ok_or_else(|| format!("no column named {:?} in {}", x.trim(), a.aux))?;
        on.push((di, xi));
    }
    let rep = linkage(&data, &aux, &on);
    write_stdout(&match a.format {
        PlainFormat::Text => report::render_linkage_text(&rep),
        PlainFormat::Json => json(&rep)?,
    })?;
    Ok(Outcome::Ok)
}

fn dims_of(table: &Table, dims: Option<&Vec<String>>, count: usize) -> Result<Vec<usize>, String> {
    match dims {
        Some(d) => resolve(table, d),
        None => Ok((0..table.columns.len()).filter(|&c| c != count).collect()),
    }
}

fn run_cells(a: &CellsArgs) -> Result<Outcome, String> {
    let opts = a.input.options()?;
    let table = input::load(&a.file, &opts)?;
    let count = table
        .column_index(&a.count)
        .ok_or_else(|| format!("no column named {:?}", a.count))?;
    let dims = dims_of(&table, a.dims.as_ref(), count)?;
    let rep = check_cells(&table, &dims, count, a.threshold.max(1))?;
    let diff = match &a.compare {
        None => None,
        Some(path) => {
            let other = input::load(path, &opts)?;
            let name = a.compare_count.as_ref().unwrap_or(&a.count);
            let other_count = other
                .column_index(name)
                .ok_or_else(|| format!("no column named {name:?} in {path}"))?;
            Some(check_differencing(
                &table,
                count,
                &other,
                other_count,
                a.threshold.max(1),
            )?)
        }
    };
    #[derive(serde::Serialize)]
    struct Both<'a> {
        cells: &'a howunique_core::aggregate::CellsReport,
        differencing: Option<&'a howunique_core::aggregate::DifferencingReport>,
    }
    write_stdout(&match a.format {
        PlainFormat::Text => report::render_cells_text(&rep, diff.as_ref()),
        PlainFormat::Json => json(&Both {
            cells: &rep,
            differencing: diff.as_ref(),
        })?,
    })?;
    let bad = rep.small_cells > 0
        || rep.recoverable_small > 0
        || rep.small_complements > 0
        || diff
            .as_ref()
            .is_some_and(|d| d.small_differences > 0 || d.small_unmatched > 0);
    Ok(if a.strict && bad {
        Outcome::PolicyViolated
    } else {
        Outcome::Ok
    })
}

fn load_ledger(path: &std::path::Path, budget: Option<&str>) -> Result<Ledger, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let ledger: Ledger = serde_json::from_str(&text)
                .map_err(|e| format!("{} is not a ledger: {e}", path.display()))?;
            if let Some(b) = budget {
                let given = Rational::parse(b).map_err(|e| e.to_string())?;
                if given != ledger.budget().map_err(|e| e.to_string())? {
                    return Err(format!(
                        "the ledger's budget is {}; it cannot be changed with --budget. Start a new ledger if the data is new",
                        ledger.budget_epsilon
                    ));
                }
            }
            Ok(ledger)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            let b = budget.ok_or("the ledger does not exist yet: pass --budget to create it")?;
            Ok(Ledger::new(Rational::parse(b).map_err(|e| e.to_string())?))
        }
        Err(e) => Err(format!("cannot read {}: {e}", path.display())),
    }
}

fn save_ledger(path: &std::path::Path, ledger: &Ledger) -> Result<(), String> {
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, json(ledger)?)
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn run_release(a: &ReleaseArgs) -> Result<Outcome, String> {
    let epsilon = Rational::parse(&a.epsilon).map_err(|e| e.to_string())?;
    let domain = match (a.public_domain, a.delta) {
        (true, _) => Domain::Public,
        (false, Some(delta)) => Domain::Thresholded { delta },
        (false, None) => return Err("pass --public-domain or --delta".into()),
    };
    let table = input::load(&a.file, &a.input.options()?)?;
    let mut assumptions: Vec<String> = Vec::new();
    let hist: Histogram = if let Some(count_name) = &a.count {
        let count = table
            .column_index(count_name)
            .ok_or_else(|| format!("no column named {count_name:?}"))?;
        let dims: Vec<usize> = (0..table.columns.len()).filter(|&c| c != count).collect();
        let cells = read_counts(&table, count)?;
        let mut counts = Vec::with_capacity(cells.len());
        for c in cells {
            match c {
                Cell::Count(v) => counts.push(v),
                Cell::Suppressed => {
                    return Err("the count column has suppressed or missing cells; release needs the true counts".into())
                }
            }
        }
        assumptions.push(format!(
            "No person is counted more than {} time(s) across the whole table. The tool cannot check this from counts.",
            a.max_contribution
        ));
        if a.public_domain {
            assumptions.push("The table lists every cell that could exist, zeros included, and that list was fixed without looking at the data.".into());
        }
        Histogram {
            dimensions: dims
                .iter()
                .map(|&d| table.columns[d].name.clone())
                .collect(),
            keys: (0..table.rows)
                .map(|i| {
                    dims.iter()
                        .map(|&d| table.columns[d].render(i).unwrap_or_default())
                        .collect()
                })
                .collect(),
            counts,
            rows_dropped: 0,
            max_rows_per_contributor: None,
        }
    } else {
        let by = resolve(&table, a.by.as_ref().ok_or("pass --by or --count")?)?;
        let user = match &a.user {
            Some(u) => Some(
                table
                    .column_index(u)
                    .ok_or_else(|| format!("no column named {u:?}"))?,
            ),
            None => None,
        };
        if user.is_none() {
            assumptions.push(format!(
                "No person contributes more than {} row(s). Without --user the tool cannot check or enforce this.",
                a.max_contribution
            ));
        }
        if a.public_domain {
            assumptions.push("The values of each grouping column are public knowledge. Every combination is released, zeros included.".into());
        }
        histogram(&table, &by, user, a.max_contribution, a.public_domain)?
    };
    let spec = ReleaseSpec {
        epsilon,
        max_contribution: a.max_contribution,
        domain,
        clamp_negative: !a.keep_negative,
    };
    let delta = match domain {
        Domain::Public => 0.0,
        Domain::Thresholded { delta } => delta,
    };
    // Charge the ledger and save it before any noise is drawn: a crash after
    // this point wastes budget, which is the safe direction.
    let mut ledger_line = String::new();
    if let Some(path) = &a.ledger {
        let mut ledger = load_ledger(path, a.budget.as_deref())?;
        let unix_time = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        ledger
            .charge(LedgerEntry {
                label: a.label.clone(),
                epsilon: epsilon.to_string(),
                delta,
                cells: hist.counts.len() as u64,
                unix_time,
            })
            .map_err(|e| e.to_string())?;
        save_ledger(path, &ledger)?;
        ledger_line = format!(
            "Ledger {}: spent epsilon {} of {} over {} release(s), total delta {:e}; epsilon {} remains.\n",
            path.display(),
            ledger.spent().map_err(|e| e.to_string())?,
            ledger.budget_epsilon,
            ledger.entries.len(),
            ledger.spent_delta(),
            ledger.remaining().map_err(|e| e.to_string())?
        );
    }
    let mut rng = OsEntropy::default();
    let released = release_histogram(&hist, &spec, &mut rng).map_err(|e| e.to_string())?;
    let sink: Box<dyn Write> = match &a.output {
        Some(p) => Box::new(
            std::fs::File::create(p).map_err(|e| format!("cannot create {}: {e}", p.display()))?,
        ),
        None => Box::new(io::stdout().lock()),
    };
    let mut w = csv::Writer::from_writer(BufWriter::new(sink));
    let mut header = hist.dimensions.clone();
    header.push("count".into());
    w.write_record(&header)
        .map_err(|e| format!("write error: {e}"))?;
    for (key, noisy) in hist.keys.iter().zip(&released.noisy) {
        if let Some(v) = noisy {
            let mut rec = key.clone();
            rec.push(v.to_string());
            w.write_record(&rec)
                .map_err(|e| format!("write error: {e}"))?;
        }
    }
    w.flush().map_err(|e| format!("write error: {e}"))?;
    drop(w);
    let mut e = io::stderr().lock();
    let guarantee = if delta == 0.0 {
        format!("epsilon = {} differential privacy", released.epsilon)
    } else {
        format!(
            "(epsilon = {}, delta = {delta:e}) differential privacy",
            released.epsilon
        )
    };
    let _ = writeln!(
        e,
        "Released {} of {} cells with {guarantee}.",
        report::thousands(released.noisy.iter().flatten().count() as u64),
        report::thousands(hist.counts.len() as u64)
    );
    let _ = writeln!(
        e,
        "Noise: discrete Laplace with scale {} (sensitivity {} divided by epsilon {}), standard deviation {:.2}; 95% of counts are within +/-{} of the truth.",
        released.sensitivity as f64 / epsilon.as_f64(), released.sensitivity, released.epsilon, released.noise_std_dev, released.noise_95
    );
    if let Some(t) = released.threshold {
        let _ = writeln!(
            e,
            "Withheld {} cells whose noisy count was below {t}.",
            report::thousands(released.withheld)
        );
    }
    if let Some(m) = hist.max_rows_per_contributor {
        let _ = writeln!(
            e,
            "Contribution bounding: the busiest contributor had {m} rows; {} rows beyond the first {} per contributor were left out.",
            report::thousands(hist.rows_dropped),
            a.max_contribution
        );
    }
    let _ = write!(e, "{ledger_line}");
    for s in &assumptions {
        let _ = writeln!(e, "Assumed, not verified: {s}");
    }
    let _ = writeln!(
        e,
        "The guarantee covers this released table and nothing else: not the input file, and not other releases unless their epsilons are added to it."
    );
    Ok(Outcome::Ok)
}

fn run_synth(a: &SynthArgs) -> Result<Outcome, String> {
    let kind = match a.kind {
        SynthKind::Patients => Kind::Patients,
        SynthKind::Roll => Kind::Roll,
        SynthKind::Noise => Kind::Noise,
    };
    let population = a.population.unwrap_or_else(|| match a.kind {
        SynthKind::Roll => a.rows,
        _ => a.rows.saturating_mul(20),
    });
    let stdout = io::stdout();
    let mut w = BufWriter::with_capacity(1 << 20, stdout.lock());
    let res = write_csv(
        &mut w,
        &SynthOptions {
            kind,
            rows: a.rows,
            population,
            seed: a.seed,
        },
    )
    .and_then(|()| w.flush());
    match res {
        Ok(()) => Ok(Outcome::Ok),
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(Outcome::Ok),
        Err(e) => Err(format!("write error: {e}")),
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match &cli.command {
        Command::Audit(a) => run_audit(a),
        Command::Fix(a) => run_fix(a),
        Command::Link(a) => run_link(a),
        Command::Cells(a) => run_cells(a),
        Command::Release(a) => run_release(a),
        Command::Synth(a) => run_synth(a),
        Command::Mcp(a) => mcp::serve(&a.allow, a.max_bytes).map(|()| Outcome::Ok),
    };
    match result {
        Ok(Outcome::Ok) => ExitCode::SUCCESS,
        Ok(Outcome::PolicyViolated) => ExitCode::from(1),
        Err(e) => {
            eprintln!("howunique: {e}");
            ExitCode::from(2)
        }
    }
}
