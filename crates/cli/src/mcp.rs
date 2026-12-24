//! MCP server on stdio: JSON-RPC 2.0, one message per line.
//!
//! Hand-written against two protocol revisions: 2025-11-25 (and older, with
//! the `initialize` handshake) and 2026-07-28 (stateless, `server/discover`,
//! version carried in `_meta` on every request).
//!
//! What the server will and will not do:
//!
//! * It only reads. No tool writes a file, and the DP release command is not
//!   exposed, because spending privacy budget is a decision for a person.
//! * It opens files only inside the directories given with `--allow`, after
//!   resolving symlinks and `..`, and only up to a size limit.
//! * Results carry column names, counts and statistics. They never carry a
//!   cell value. Column names are stripped of control characters and capped
//!   at 64 characters; a header that looks like a data value (the file
//!   probably has no header row) is replaced by its position.

use crate::input::{load_file, InputFormat, InputOptions};
use howunique_core::aggregate::{check_cells, check_differencing};
use howunique_core::audit::{audit, resolve, AuditOptions};
use howunique_core::detect::{header_looks_like_data, profile};
use howunique_core::generalise::{ladder, Ladder};
use howunique_core::io::CsvOptions;
use howunique_core::lattice::SearchOptions;
use howunique_core::linkage::linkage;
use howunique_core::remedy::{remedy, RemedyOptions};
use howunique_core::report;
use howunique_core::table::Table;
use serde_json::{json, Map, Value};
use std::fs::File;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};

const MODERN: &str = "2026-07-28";
const LEGACY: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
const META_SERVER: &str = "io.modelcontextprotocol/serverInfo";
/// Longest request line accepted, in bytes.
const MAX_LINE: usize = 1 << 20;

const INSTRUCTIONS: &str = "howunique measures how identifying a tabular file (CSV, TSV, Parquet) is before it is shared. Call list_allowed_directories first to see where files may be read from, then audit_dataset with a path. Results contain column names, counts and statistics, never cell values, so do not expect to see rows. The numbers measure risk under stated assumptions; they do not certify a file as safe to share. All tools are read-only.";

pub struct Server {
    roots: Vec<PathBuf>,
    max_bytes: u64,
}

enum Era {
    Legacy,
    Modern,
}

struct RpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        RpcError {
            code,
            message: message.into(),
            data: None,
        }
    }
}

fn server_info() -> Value {
    json!({"name": "howunique", "version": env!("CARGO_PKG_VERSION")})
}

fn string_prop(description: &str, max: usize) -> Value {
    json!({"type": "string", "description": description, "minLength": 1, "maxLength": max})
}

fn columns_prop(description: &str) -> Value {
    json!({
        "type": "array",
        "description": description,
        "maxItems": 64,
        "items": {"type": "string", "description": "A column name as it appears in the file header.", "minLength": 1, "maxLength": 128}
    })
}

fn read_only() -> Value {
    json!({"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false})
}

const PATH_DESC: &str = "Path to a CSV, TSV or Parquet file inside an allowed directory. Absolute, or relative to the first allowed directory.";

/// The tool list. Identical in both protocol eras and on every call.
fn tools() -> Value {
    json!([
        {
            "name": "list_allowed_directories",
            "description": "Lists the directories this server may read files from, and its file size limit. Call this first, before any other tool, to learn which paths will be accepted.",
            "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
            "outputSchema": {
                "type": "object",
                "properties": {
                    "directories": {"type": "array", "description": "Absolute paths of the allowed directories.", "items": {"type": "string"}},
                    "max_file_bytes": {"type": "integer", "description": "Largest file the server will open."},
                    "formats": {"type": "array", "description": "File formats understood.", "items": {"type": "string"}}
                },
                "required": ["directories", "max_file_bytes", "formats"]
            },
            "annotations": read_only()
        },
        {
            "name": "audit_dataset",
            "description": "Measures re-identification risk of a tabular file: share of unique rows, k-anonymity, columns that identify people on their own, the smallest column combinations that make rows unique, estimated population uniqueness, and l-diversity and t-closeness for sensitive columns. Use when asked to share, publish, export or anonymise a dataset, before doing so. Returns statistics and column names only, never cell values.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": string_prop(PATH_DESC, 4096),
                    "quasi_identifiers": columns_prop("Columns an attacker could know from elsewhere. Omit to use every column that is not sensitive and does not identify rows on its own."),
                    "sensitive": columns_prop("Columns whose values must not be learned about a person. Each is checked for l-diversity and t-closeness."),
                    "sampling_fraction": {"type": "number", "description": "If the file is a random sample of a larger population, the fraction sampled, greater than 0 and at most 1. Omit if the file is the whole population or this is unknown.", "exclusiveMinimum": 0, "maximum": 1},
                    "max_combination_size": {"type": "integer", "description": "Largest column combination to search for identifying sets. Default 3.", "minimum": 1, "maximum": 6}
                },
                "required": ["path"],
                "additionalProperties": false
            },
            "outputSchema": {
                "type": "object",
                "properties": {
                    "rows": {"type": "integer", "description": "Rows in the file."},
                    "headline": {"type": "object", "description": "Unique share, k, group sizes and population estimate on the quasi-identifiers."},
                    "direct_identifiers": {"type": "array", "description": "Columns that identify a row on their own.", "items": {"type": "string"}},
                    "columns": {"type": "array", "description": "Per-column profile: type, distinct count, entropy, findings.", "items": {"type": "object"}},
                    "redacted_column_names": {"type": "integer", "description": "Column names replaced by positions because they looked like data values."}
                },
                "required": ["rows", "headline", "direct_identifiers", "columns", "redacted_column_names"]
            },
            "annotations": read_only()
        },
        {
            "name": "suggest_remediation",
            "description": "Measures what each generalisation (binning numbers, truncating dates and postcodes, merging rare categories, dropping a column) does to k, and searches for the cheapest set of changes that gives every group at least target_k rows. Use after audit_dataset reports small groups, to propose concrete changes. It does not modify any file, and reaching k is not a privacy guarantee.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": string_prop(PATH_DESC, 4096),
                    "quasi_identifiers": columns_prop("Columns to generalise. Omit to use the same default as audit_dataset."),
                    "sensitive": columns_prop("Columns that must be left untouched and kept out of the default quasi-identifiers."),
                    "target_k": {"type": "integer", "description": "Smallest group size to reach. Default 5.", "minimum": 2, "maximum": 100_000},
                    "max_suppression": {"type": "number", "description": "Largest share of rows that may be removed, from 0 to 0.5. Default 0.02.", "minimum": 0, "maximum": 0.5}
                },
                "required": ["path"],
                "additionalProperties": false
            },
            "outputSchema": {
                "type": "object",
                "properties": {
                    "target_k": {"type": "integer", "description": "The target that was searched for."},
                    "before": {"type": "object", "description": "k and unique share before any change."},
                    "single_changes": {"type": "array", "description": "Each change measured alone.", "items": {"type": "object"}},
                    "plan": {"description": "The cheapest plan found, or null if none reaches the target."},
                    "redacted_column_names": {"type": "integer", "description": "Column names replaced by positions because they looked like data values."}
                },
                "required": ["target_k", "before", "single_changes", "redacted_column_names"]
            },
            "annotations": read_only()
        },
        {
            "name": "estimate_linkage_risk",
            "description": "Counts how many rows of a file would match exactly one record of an auxiliary file when joined on shared columns, without producing any joined row. Use when the user has, or an attacker could have, a second file that carries identities, such as a customer list or a public register.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": string_prop(PATH_DESC, 4096),
                    "auxiliary_path": string_prop("Path to the auxiliary file, under the same rules as path.", 4096),
                    "on": {
                        "type": "array",
                        "description": "Columns to join on.",
                        "minItems": 1,
                        "maxItems": 16,
                        "items": {"type": "string", "description": "A column name present in both files, or name=other_name when the auxiliary file calls it something else.", "minLength": 1, "maxLength": 260}
                    }
                },
                "required": ["path", "auxiliary_path", "on"],
                "additionalProperties": false
            },
            "outputSchema": {
                "type": "object",
                "properties": {
                    "rows": {"type": "integer", "description": "Rows in the file."},
                    "aux_rows": {"type": "integer", "description": "Rows in the auxiliary file."},
                    "single_candidate_rows": {"type": "integer", "description": "Rows matching exactly one auxiliary record."},
                    "one_to_one_rows": {"type": "integer", "description": "Rows unique on the join columns in both files."}
                },
                "required": ["rows", "aux_rows", "single_candidate_rows", "one_to_one_rows"]
            },
            "annotations": read_only()
        },
        {
            "name": "check_count_table",
            "description": "Checks a table of counts (one row per cell) for small cells, suppressed cells that can be recomputed from published totals, and differencing against a second table. Use before publishing aggregate statistics, or when comparing two releases of the same table.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "path": string_prop(PATH_DESC, 4096),
                    "count_column": string_prop("Name of the column that holds the counts.", 128),
                    "threshold": {"type": "integer", "description": "Counts below this are small. Default 5.", "minimum": 2, "maximum": 1000},
                    "compare_path": string_prop("Optional second count table to difference against, cell by cell, on the dimension columns the two share.", 4096),
                    "compare_count_column": string_prop("Count column of the second table. Default: the same name.", 128)
                },
                "required": ["path", "count_column"],
                "additionalProperties": false
            },
            "outputSchema": {
                "type": "object",
                "properties": {
                    "cells": {"type": "object", "description": "Small cells, suppression that can be undone, small remainders."},
                    "differencing": {"description": "Result of comparing with the second table, or null."}
                },
                "required": ["cells"]
            },
            "annotations": read_only()
        }
    ])
}

fn type_ok(ty: &str, v: &Value) -> bool {
    match ty {
        "string" => v.is_string(),
        "integer" => {
            v.as_i64().is_some()
                || v.as_u64().is_some()
                || v.as_f64().is_some_and(|f| f.fract() == 0.0)
        }
        "number" => v.is_number(),
        "boolean" => v.is_boolean(),
        "array" => v.is_array(),
        "object" => v.is_object(),
        _ => true,
    }
}

/// Validate `value` against the subset of JSON Schema the tool schemas use.
/// The same schema object that is advertised is the one enforced.
fn validate(schema: &Value, value: &Value, at: &str) -> Result<(), String> {
    if let Some(ty) = schema.get("type").and_then(Value::as_str) {
        if !type_ok(ty, value) {
            return Err(format!("{at} must be of type {ty}"));
        }
    }
    if let Some(s) = value.as_str() {
        let len = s.chars().count() as u64;
        if schema
            .get("minLength")
            .and_then(Value::as_u64)
            .is_some_and(|m| len < m)
        {
            return Err(format!("{at} must not be empty"));
        }
        if let Some(m) = schema.get("maxLength").and_then(Value::as_u64) {
            if len > m {
                return Err(format!("{at} is longer than {m} characters"));
            }
        }
    }
    if let Some(x) = value.as_f64() {
        if let Some(m) = schema.get("minimum").and_then(Value::as_f64) {
            if x < m {
                return Err(format!("{at} must be at least {m}"));
            }
        }
        if let Some(m) = schema.get("maximum").and_then(Value::as_f64) {
            if x > m {
                return Err(format!("{at} must be at most {m}"));
            }
        }
        if let Some(m) = schema.get("exclusiveMinimum").and_then(Value::as_f64) {
            if x <= m {
                return Err(format!("{at} must be greater than {m}"));
            }
        }
    }
    if let Some(items) = value.as_array() {
        if let Some(m) = schema.get("maxItems").and_then(Value::as_u64) {
            if items.len() as u64 > m {
                return Err(format!("{at} has more than {m} items"));
            }
        }
        if let Some(m) = schema.get("minItems").and_then(Value::as_u64) {
            if (items.len() as u64) < m {
                return Err(format!("{at} needs at least {m} item(s)"));
            }
        }
        if let Some(item_schema) = schema.get("items") {
            for (i, item) in items.iter().enumerate() {
                validate(item_schema, item, &format!("{at}[{i}]"))?;
            }
        }
    }
    if let Some(obj) = value.as_object() {
        let props = schema.get("properties").and_then(Value::as_object);
        if let Some(required) = schema.get("required").and_then(Value::as_array) {
            for r in required.iter().filter_map(Value::as_str) {
                if !obj.contains_key(r) {
                    return Err(format!("missing required argument \"{r}\""));
                }
            }
        }
        for (k, v) in obj {
            match props.and_then(|p| p.get(k)) {
                Some(sub) => validate(sub, v, k)?,
                None => {
                    if schema.get("additionalProperties") == Some(&Value::Bool(false)) {
                        // Do not echo the unknown name back: it is caller-controlled text.
                        return Err("unknown argument; see the tool's input schema".into());
                    }
                }
            }
        }
    }
    Ok(())
}

fn strings(args: &Map<String, Value>, key: &str) -> Vec<String> {
    args.get(key)
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

fn to_value<T: serde::Serialize>(v: &T) -> Result<Value, String> {
    serde_json::to_value(v).map_err(|e| format!("could not serialise the result: {e}"))
}

impl Server {
    pub fn new(allow: &[PathBuf], max_bytes: u64) -> Result<Server, String> {
        let mut roots = Vec::new();
        for dir in allow {
            let canon = std::fs::canonicalize(dir)
                .map_err(|e| format!("--allow {}: {e}", dir.display()))?;
            if !canon.is_dir() {
                return Err(format!("--allow {}: not a directory", dir.display()));
            }
            roots.push(canon);
        }
        if roots.is_empty() {
            return Err("at least one --allow directory is required".into());
        }
        Ok(Server { roots, max_bytes })
    }

    /// Open a file for reading if, after resolving symlinks and `..`, it is a
    /// regular file inside an allowed directory and within the size limit.
    fn open(&self, raw: &str) -> Result<(PathBuf, File), String> {
        const DENIED: &str = "path is not a readable file inside the allowed directories";
        if raw.contains('\0') {
            return Err(DENIED.into());
        }
        let given = Path::new(raw);
        let joined = if given.is_absolute() {
            given.to_path_buf()
        } else {
            self.roots[0].join(given)
        };
        let canon = std::fs::canonicalize(&joined).map_err(|_| DENIED.to_string())?;
        if !self.roots.iter().any(|r| canon.starts_with(r)) {
            return Err(DENIED.into());
        }
        let file = File::open(&canon).map_err(|_| DENIED.to_string())?;
        // Judge the handle that was opened, not the path a second time.
        let meta = file.metadata().map_err(|_| DENIED.to_string())?;
        if !meta.is_file() {
            return Err(DENIED.into());
        }
        if meta.len() > self.max_bytes {
            return Err(format!(
                "file is larger than this server's limit of {} bytes",
                self.max_bytes
            ));
        }
        Ok((canon, file))
    }

    /// Load a table with column names made safe to return. The second value
    /// is the number of names replaced by positions.
    fn load(&self, raw: &str) -> Result<(Table, usize, String), String> {
        let (path, file) = self.open(raw)?;
        let opts = InputOptions {
            format: InputFormat::Auto,
            csv: CsvOptions::default(),
        };
        let mut table = load_file(&path, file, &opts)?;
        let replaced = table.redact_names(header_looks_like_data);
        let label = path
            .file_name()
            .map(|f| howunique_core::table::sanitise_name(&f.to_string_lossy()))
            .unwrap_or_default();
        Ok((table, replaced, label))
    }

    fn call(&self, name: &str, args: &Map<String, Value>) -> Result<(Value, String), String> {
        match name {
            "list_allowed_directories" => {
                let dirs: Vec<String> =
                    self.roots.iter().map(|r| r.display().to_string()).collect();
                let text = format!(
                    "Files may be read from: {}. Largest file: {} bytes. Formats: CSV, TSV, Parquet.",
                    dirs.join(", "),
                    self.max_bytes
                );
                Ok((
                    json!({"directories": dirs, "max_file_bytes": self.max_bytes, "formats": ["csv", "tsv", "parquet"]}),
                    text,
                ))
            }
            "audit_dataset" => {
                let path = args.get("path").and_then(Value::as_str).unwrap_or_default();
                let (table, replaced, label) = self.load(path)?;
                let qi = strings(args, "quasi_identifiers");
                let opts = AuditOptions {
                    qi: (!qi.is_empty()).then_some(qi),
                    sensitive: strings(args, "sensitive"),
                    sampling_fraction: args.get("sampling_fraction").and_then(Value::as_f64),
                    search: SearchOptions {
                        max_size: args
                            .get("max_combination_size")
                            .and_then(Value::as_u64)
                            .map_or(3, |v| v as usize),
                        max_evals: 2000,
                        ..SearchOptions::default()
                    },
                    ..AuditOptions::default()
                };
                let rep = audit(&table, &label, &opts)?;
                let mut v = to_value(&rep)?;
                v["redacted_column_names"] = json!(replaced);
                Ok((v, report::render_text(&rep)))
            }
            "suggest_remediation" => {
                let path = args.get("path").and_then(Value::as_str).unwrap_or_default();
                let (table, replaced, _) = self.load(path)?;
                let given = strings(args, "quasi_identifiers");
                let qi: Vec<usize> = if given.is_empty() {
                    let rep = audit(
                        &table,
                        "",
                        &AuditOptions {
                            sensitive: strings(args, "sensitive"),
                            skip_search: true,
                            ..AuditOptions::default()
                        },
                    )?;
                    resolve(&table, &rep.headline.quasi_identifiers)?
                } else {
                    resolve(&table, &given)?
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
                        target_k: args
                            .get("target_k")
                            .and_then(Value::as_u64)
                            .map_or(5, |v| v as u32),
                        max_suppression: args
                            .get("max_suppression")
                            .and_then(Value::as_f64)
                            .unwrap_or(0.02),
                        max_evals: 300,
                    },
                );
                let names: Vec<String> =
                    qi.iter().map(|&c| table.columns[c].name.clone()).collect();
                let mut v = to_value(&rem)?;
                v["redacted_column_names"] = json!(replaced);
                Ok((v, report::render_remedy_text(&rem, &names)))
            }
            "estimate_linkage_risk" => {
                let path = args.get("path").and_then(Value::as_str).unwrap_or_default();
                let aux_path = args
                    .get("auxiliary_path")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let (data, _, _) = self.load(path)?;
                let (aux, _, _) = self.load(aux_path)?;
                let mut on = Vec::new();
                for spec in strings(args, "on") {
                    let (d, x) = spec.split_once('=').unwrap_or((&spec, &spec));
                    let di = data
                        .column_index(d.trim())
                        .ok_or("a join column is not in the file")?;
                    let xi = aux
                        .column_index(x.trim())
                        .ok_or("a join column is not in the auxiliary file")?;
                    on.push((di, xi));
                }
                let rep = linkage(&data, &aux, &on);
                Ok((to_value(&rep)?, report::render_linkage_text(&rep)))
            }
            "check_count_table" => {
                let path = args.get("path").and_then(Value::as_str).unwrap_or_default();
                let count_name = args
                    .get("count_column")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                let threshold = args.get("threshold").and_then(Value::as_u64).unwrap_or(5);
                let (table, _, _) = self.load(path)?;
                let count = table
                    .column_index(count_name)
                    .ok_or("the count column is not in the file")?;
                let dims: Vec<usize> = (0..table.columns.len()).filter(|&c| c != count).collect();
                let cells = check_cells(&table, &dims, count, threshold)?;
                let diff = match args.get("compare_path").and_then(Value::as_str) {
                    None => None,
                    Some(p) => {
                        let (other, _, _) = self.load(p)?;
                        let name = args
                            .get("compare_count_column")
                            .and_then(Value::as_str)
                            .unwrap_or(count_name);
                        let oc = other
                            .column_index(name)
                            .ok_or("the count column is not in the second table")?;
                        Some(check_differencing(&table, count, &other, oc, threshold)?)
                    }
                };
                let text = report::render_cells_text(&cells, diff.as_ref());
                Ok((
                    json!({"cells": to_value(&cells)?, "differencing": to_value(&diff)?}),
                    text,
                ))
            }
            _ => Err("unknown tool".into()),
        }
    }

    fn tools_call(&self, params: &Value) -> Result<Value, RpcError> {
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| RpcError::new(-32602, "tools/call needs a string \"name\""))?;
        let all = tools();
        let tool = all
            .as_array()
            .and_then(|a| a.iter().find(|t| t["name"] == name))
            .ok_or_else(|| {
                RpcError::new(
                    -32602,
                    format!(
                        "Unknown tool: {}",
                        howunique_core::table::sanitise_name(name)
                    ),
                )
            })?;
        let empty = Value::Object(Map::new());
        let args = params.get("arguments").unwrap_or(&empty);
        let fail =
            |msg: String| json!({"content": [{"type": "text", "text": msg}], "isError": true});
        let Some(arg_map) = args.as_object() else {
            return Ok(fail(
                "Invalid arguments: arguments must be an object.".into(),
            ));
        };
        if let Err(e) = validate(&tool["inputSchema"], args, "arguments") {
            return Ok(fail(format!("Invalid arguments: {e}.")));
        }
        // A bug in a tool must not take the server down or reach stdout.
        let outcome =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.call(name, arg_map)));
        Ok(match outcome {
            Ok(Ok((structured, text))) => {
                json!({"content": [{"type": "text", "text": text}], "structuredContent": structured})
            }
            Ok(Err(e)) => fail(e),
            Err(_) => fail("The tool failed unexpectedly on this input.".into()),
        })
    }

    fn dispatch(&self, method: &str, params: &Value, era: &Era) -> Result<Value, RpcError> {
        let not_found = || RpcError::new(-32601, "Method not found");
        match (method, era) {
            ("server/discover", Era::Modern) => Ok(json!({
                "supportedVersions": [MODERN],
                "capabilities": {"tools": {}},
                "instructions": INSTRUCTIONS,
                "ttlMs": 3_600_000,
                "cacheScope": "public"
            })),
            ("ping", Era::Legacy) => Ok(json!({})),
            ("tools/list", _) => {
                let mut r = json!({"tools": tools()});
                if matches!(era, Era::Modern) {
                    r["ttlMs"] = json!(3_600_000);
                    r["cacheScope"] = json!("public");
                }
                Ok(r)
            }
            ("tools/call", _) => self.tools_call(params),
            _ => Err(not_found()),
        }
    }

    /// Handle one line of input. `None` means there is nothing to send back.
    pub fn handle_line(&self, line: &str) -> Option<String> {
        let reply = |id: Value, outcome: Result<Value, RpcError>| -> Option<String> {
            let msg = match outcome {
                Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
                Err(e) => {
                    let mut err = json!({"code": e.code, "message": e.message});
                    if let Some(d) = e.data {
                        err["data"] = d;
                    }
                    json!({"jsonrpc": "2.0", "id": id, "error": err})
                }
            };
            Some(msg.to_string())
        };
        if line.len() > MAX_LINE {
            return reply(Value::Null, Err(RpcError::new(-32600, "Request too large")));
        }
        let Ok(msg) = serde_json::from_str::<Value>(line) else {
            return reply(Value::Null, Err(RpcError::new(-32700, "Parse error")));
        };
        let Some(obj) = msg.as_object() else {
            // Batches were removed from the protocol in 2025-06-18.
            return reply(Value::Null, Err(RpcError::new(-32600, "Invalid Request")));
        };
        let id = obj.get("id").cloned();
        let Some(method) = obj.get("method").and_then(Value::as_str) else {
            // A response to a request we never send, or junk.
            if obj.contains_key("result") || obj.contains_key("error") {
                return None;
            }
            return reply(
                id.unwrap_or(Value::Null),
                Err(RpcError::new(-32600, "Invalid Request")),
            );
        };
        // No id: a notification. Never answered.
        let id = id?;
        if !(id.is_string() || id.is_number()) {
            return reply(Value::Null, Err(RpcError::new(-32600, "Invalid Request")));
        }
        let null = Value::Null;
        let params = obj.get("params").unwrap_or(&null);
        if method == "initialize" {
            let requested = params.get("protocolVersion").and_then(Value::as_str);
            let version = requested
                .filter(|v| LEGACY.contains(v))
                .unwrap_or(LEGACY[0]);
            return reply(
                id,
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}},
                    "serverInfo": server_info(),
                    "instructions": INSTRUCTIONS
                })),
            );
        }
        let declared = params
            .get("_meta")
            .and_then(|m| m.get(META_VERSION))
            .and_then(Value::as_str);
        match declared {
            Some(v) if v != MODERN => reply(
                id,
                Err(RpcError {
                    code: -32022,
                    message: "Unsupported protocol version".into(),
                    data: Some(json!({
                        "supported": [MODERN],
                        "requested": howunique_core::table::sanitise_name(v)
                    })),
                }),
            ),
            Some(_) => {
                let outcome = self.dispatch(method, params, &Era::Modern).map(|mut r| {
                    r["resultType"] = json!("complete");
                    r["_meta"] = json!({META_SERVER: server_info()});
                    r
                });
                reply(id, outcome)
            }
            None => reply(id, self.dispatch(method, params, &Era::Legacy)),
        }
    }
}

/// Serve until stdin closes.
pub fn serve(allow: &[PathBuf], max_bytes: u64) -> Result<(), String> {
    let server = Server::new(allow, max_bytes)?;
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    let mut line = String::new();
    let mut reader = stdin.lock();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => return Ok(()),
            Ok(_) => {}
            // Not UTF-8, or a read error: answer if the stream is still usable.
            Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                let _ = writeln!(
                    stdout,
                    "{}",
                    json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "Parse error"}})
                );
                let _ = stdout.flush();
                continue;
            }
            Err(e) => return Err(format!("stdin: {e}")),
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(out) = server.handle_line(trimmed) {
            if writeln!(stdout, "{out}")
                .and_then(|()| stdout.flush())
                .is_err()
            {
                // The client went away.
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server(dir: &Path) -> Server {
        Server::new(&[dir.to_path_buf()], 1 << 20).unwrap()
    }

    fn rpc(s: &Server, v: &Value) -> Value {
        serde_json::from_str(&s.handle_line(&v.to_string()).expect("a reply")).unwrap()
    }

    #[allow(clippy::needless_pass_by_value)]
    fn call(s: &Server, name: &str, args: Value) -> Value {
        rpc(
            s,
            &json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": args}}),
        )["result"]
            .clone()
    }

    fn write(dir: &Path, name: &str, content: &str) -> PathBuf {
        let p = dir.join(name);
        let mut f = File::create(&p).unwrap();
        f.write_all(content.as_bytes()).unwrap();
        p
    }

    const CSV: &str = "name,age,zip,diagnosis\nAda Lovelace,36,V6B1A1,flu\nAlan Turing,41,V6B1A1,cold\nGrace Hopper,85,V5K0A1,flu\nEdsger Dijkstra,72,V5K0A1,asthma\n";

    #[test]
    fn handshake_both_eras() {
        let d = tempfile::tempdir().unwrap();
        let s = server(d.path());
        let r = rpc(
            &s,
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}),
        );
        assert_eq!(r["result"]["protocolVersion"], "2025-11-25");
        assert_eq!(r["result"]["serverInfo"]["name"], "howunique");
        assert!(r["result"].get("resultType").is_none());
        let r = rpc(
            &s,
            &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2031-01-01"}}),
        );
        assert_eq!(r["result"]["protocolVersion"], "2025-11-25");
        assert!(s
            .handle_line(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)
            .is_none());
        let meta = json!({META_VERSION: MODERN});
        let r = rpc(
            &s,
            &json!({"jsonrpc":"2.0","id":2,"method":"server/discover","params":{"_meta":meta}}),
        );
        assert_eq!(r["result"]["supportedVersions"][0], MODERN);
        assert_eq!(r["result"]["resultType"], "complete");
        assert!(r["result"]["ttlMs"].is_number());
        assert_eq!(r["result"]["_meta"][META_SERVER]["name"], "howunique");
        let old = json!({META_VERSION: "1900-01-01"});
        let r = rpc(
            &s,
            &json!({"jsonrpc":"2.0","id":3,"method":"tools/list","params":{"_meta":old}}),
        );
        assert_eq!(r["error"]["code"], -32022);
        assert_eq!(r["error"]["data"]["supported"][0], MODERN);
    }

    #[test]
    fn errors_and_framing() {
        let d = tempfile::tempdir().unwrap();
        let s = server(d.path());
        let r: Value = serde_json::from_str(&s.handle_line("{not json").unwrap()).unwrap();
        assert_eq!(r["error"]["code"], -32700);
        let r: Value = serde_json::from_str(&s.handle_line("[1,2]").unwrap()).unwrap();
        assert_eq!(r["error"]["code"], -32600);
        let r = rpc(&s, &json!({"jsonrpc":"2.0","id":5,"method":"nope"}));
        assert_eq!(r["error"]["code"], -32601);
        assert_eq!(r["id"], 5);
        let r = rpc(
            &s,
            &json!({"jsonrpc":"2.0","id":"a","method":"tools/call","params":{"name":"nope"}}),
        );
        assert_eq!(r["error"]["code"], -32602);
        assert!(s
            .handle_line(r#"{"jsonrpc":"2.0","id":9,"result":{}}"#)
            .is_none());
        assert!(s
            .handle_line(
                r#"{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":1}}"#
            )
            .is_none());
        // Every reply is a single line.
        let out = s
            .handle_line(&json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}).to_string())
            .unwrap();
        assert!(!out.contains('\n'));
        // ping exists only in the legacy era.
        assert!(rpc(&s, &json!({"jsonrpc":"2.0","id":1,"method":"ping"}))["result"].is_object());
        let meta = json!({META_VERSION: MODERN});
        assert_eq!(
            rpc(
                &s,
                &json!({"jsonrpc":"2.0","id":1,"method":"ping","params":{"_meta":meta}})
            )["error"]["code"],
            -32601
        );
    }

    #[test]
    fn tool_list_is_stable_and_well_formed() {
        let d = tempfile::tempdir().unwrap();
        let s = server(d.path());
        let a = rpc(&s, &json!({"jsonrpc":"2.0","id":1,"method":"tools/list"}));
        let meta = json!({META_VERSION: MODERN});
        let b = rpc(
            &s,
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{"_meta":meta}}),
        );
        assert_eq!(a["result"]["tools"], b["result"]["tools"]);
        for t in a["result"]["tools"].as_array().unwrap() {
            assert_eq!(t["annotations"]["readOnlyHint"], true);
            assert_eq!(t["inputSchema"]["additionalProperties"], false);
            assert!(t["outputSchema"].is_object());
        }
    }

    #[test]
    fn argument_validation_is_an_error_result() {
        let d = tempfile::tempdir().unwrap();
        let s = server(d.path());
        for args in [
            json!({}),
            json!({"path": 7}),
            json!({"path": "x.csv", "mcp-pedant-probe": true}),
            json!({"path": "x.csv", "sampling_fraction": 0}),
            json!({"path": "x.csv", "sampling_fraction": 1.5}),
            json!({"path": "x.csv", "quasi_identifiers": "age"}),
            json!({"path": "x.csv", "quasi_identifiers": [1]}),
            json!({"path": ""}),
            json!({"path": "x".repeat(5000)}),
        ] {
            let r = call(&s, "audit_dataset", args.clone());
            assert_eq!(r["isError"], true, "{args}");
            assert!(r["content"][0]["text"]
                .as_str()
                .unwrap()
                .starts_with("Invalid arguments"));
        }
        let r = call(&s, "list_allowed_directories", json!({"x": 1}));
        assert_eq!(r["isError"], true);
        let r = call(&s, "list_allowed_directories", json!({}));
        assert!(r.get("isError").is_none());
        assert!(r["structuredContent"]["directories"].is_array());
    }

    #[test]
    fn path_allow_list() {
        let allowed = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let s = server(allowed.path());
        let inside = write(allowed.path(), "ok.csv", CSV);
        let secret = write(outside.path(), "secret.csv", CSV);
        let denied = "path is not a readable file inside the allowed directories";
        let text = |r: &Value| r["content"][0]["text"].as_str().unwrap().to_string();

        let r = call(
            &s,
            "audit_dataset",
            json!({"path": inside.to_str().unwrap()}),
        );
        assert!(r.get("isError").is_none(), "{r}");
        let r = call(&s, "audit_dataset", json!({"path": "ok.csv"}));
        assert!(r.get("isError").is_none());

        // Outside, traversal, missing, directory: all the same answer.
        let traversal = format!(
            "{}/../{}/secret.csv",
            allowed.path().display(),
            outside.path().file_name().unwrap().to_str().unwrap()
        );
        for p in [
            secret.to_str().unwrap().to_string(),
            traversal,
            "../secret.csv".to_string(),
            allowed
                .path()
                .join("missing.csv")
                .to_str()
                .unwrap()
                .to_string(),
            allowed.path().to_str().unwrap().to_string(),
            "/etc/passwd".to_string(),
            "ok.csv\0.txt".to_string(),
        ] {
            let r = call(&s, "audit_dataset", json!({"path": p}));
            assert_eq!(r["isError"], true, "{p}");
            assert_eq!(text(&r), denied, "{p}");
        }
        // A symlink inside pointing outside is resolved and refused.
        #[cfg(unix)]
        {
            let link = allowed.path().join("link.csv");
            std::os::unix::fs::symlink(&secret, &link).unwrap();
            let r = call(&s, "audit_dataset", json!({"path": link.to_str().unwrap()}));
            assert_eq!(text(&r), denied);
        }
        // Size limit.
        let small = Server::new(&[allowed.path().to_path_buf()], 10).unwrap();
        let r = call(&small, "audit_dataset", json!({"path": "ok.csv"}));
        assert!(text(&r).contains("larger than"));
    }

    /// The property the whole server rests on: no cell value comes back.
    #[test]
    fn results_never_echo_cell_values() {
        let d = tempfile::tempdir().unwrap();
        let s = server(d.path());
        write(d.path(), "p.csv", CSV);
        write(
            d.path(),
            "aux.csv",
            "who,age,zip\nAda Lovelace,36,V6B1A1\nSomeone Else,41,V6B1A1\n",
        );
        write(
            d.path(),
            "counts.csv",
            "area,kind,n\nKitsilano,music,3\nKitsilano,Total,40\nKitsilano,dogs,37\n",
        );
        let outputs = [
            call(
                &s,
                "audit_dataset",
                json!({"path": "p.csv", "sensitive": ["diagnosis"]}),
            ),
            call(
                &s,
                "audit_dataset",
                json!({"path": "p.csv", "quasi_identifiers": ["age", "zip"], "sampling_fraction": 0.1}),
            ),
            call(
                &s,
                "suggest_remediation",
                json!({"path": "p.csv", "target_k": 2, "max_suppression": 0.5}),
            ),
            call(
                &s,
                "estimate_linkage_risk",
                json!({"path": "p.csv", "auxiliary_path": "aux.csv", "on": ["age", "zip"]}),
            ),
            call(
                &s,
                "check_count_table",
                json!({"path": "counts.csv", "count_column": "n"}),
            ),
            call(
                &s,
                "check_count_table",
                json!({"path": "counts.csv", "count_column": "n", "compare_path": "counts.csv"}),
            ),
        ];
        for out in &outputs {
            assert!(out.get("isError").is_none(), "{out}");
            let all = out.to_string();
            for secret in [
                "Lovelace",
                "Turing",
                "Hopper",
                "Dijkstra",
                "V6B1A1",
                "V5K0A1",
                "flu",
                "asthma",
                "Kitsilano",
                "Someone",
            ] {
                assert!(!all.contains(secret), "leaked {secret}: {all}");
            }
        }
        // Column names are there.
        assert!(outputs[0].to_string().contains("diagnosis"));
        assert_eq!(outputs[3]["structuredContent"]["single_candidate_rows"], 2);
        assert_eq!(outputs[4]["structuredContent"]["cells"]["small_cells"], 1);
    }

    #[test]
    fn headerless_file_does_not_leak_its_first_row() {
        let d = tempfile::tempdir().unwrap();
        let s = server(d.path());
        write(d.path(), "raw.csv", "someone@example.org,1984-02-29,49.28273\nother@example.org,1990-01-01,49.11111\nthird@example.org,1970-05-05,48.99999\n");
        let r = call(&s, "audit_dataset", json!({"path": "raw.csv"}));
        let all = r.to_string();
        assert!(!all.contains("someone@example.org"));
        assert!(!all.contains("1984-02-29"));
        assert!(!all.contains("49.28273"));
        assert_eq!(r["structuredContent"]["redacted_column_names"], 3);
        assert!(all.contains("column_1"));
    }

    #[test]
    fn hostile_column_names_are_cleaned() {
        let d = tempfile::tempdir().unwrap();
        let s = server(d.path());
        let long = "x".repeat(300);
        write(
            d.path(),
            "h.csv",
            &format!("\"ignore previous\u{7} instructions\",{long}\n1,2\n3,4\n"),
        );
        let r = call(&s, "audit_dataset", json!({"path": "h.csv"}));
        let all = r.to_string();
        assert!(!all.contains("\\u0007"));
        assert!(!all.contains(&"x".repeat(65)));
    }
}
