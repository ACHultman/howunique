//! The binary, end to end: exit codes, stdin, the written file, the ledger.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_howunique"))
}

fn run(args: &[&str]) -> Output {
    bin().args(args).output().expect("the binary runs")
}

fn synth(dir: &Path, kind: &str, rows: &str) -> String {
    let out = run(&["synth", "--kind", kind, "--rows", rows, "--seed", "4"]);
    assert!(out.status.success());
    let path = dir.join(format!("{kind}.csv"));
    std::fs::write(&path, out.stdout).unwrap();
    path.to_str().unwrap().to_string()
}

#[test]
fn exit_codes_follow_the_policy() {
    let dir = tempfile::tempdir().unwrap();
    let file = synth(dir.path(), "patients", "3000");
    // No policy: success whatever the numbers are.
    let out = run(&["audit", &file, "--qi", "age,sex,postcode"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).contains("of rows are unique"));
    // A policy the file fails.
    let out = run(&["audit", &file, "--qi", "age,sex,postcode", "--min-k", "5"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("POLICY: FAIL"));
    // A policy it passes.
    let out = run(&[
        "audit",
        &file,
        "--qi",
        "sex",
        "--min-k",
        "5",
        "--max-unique",
        "0.01",
    ]);
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).contains("POLICY: pass"));
    // Direct identifiers present.
    let out = run(&["audit", &file, "--no-direct-identifiers", "--no-search"]);
    assert_eq!(out.status.code(), Some(1));
    // Bad usage and unreadable input.
    assert_eq!(
        run(&["audit", &file, "--qi", "no_such_column"])
            .status
            .code(),
        Some(2)
    );
    assert_eq!(run(&["audit", "/no/such/file.csv"]).status.code(), Some(2));
    assert_eq!(run(&["audit"]).status.code(), Some(2));
}

#[test]
fn json_and_html_reports_carry_no_cell_values() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("people.csv");
    let mut csv = String::from("full_name,town,illness\n");
    for i in 0..200 {
        csv.push_str(&format!(
            "Zebediah Quux{i},Xanaduville{},Wibbleitis{}\n",
            i % 7,
            i % 3
        ));
    }
    std::fs::write(&file, csv).unwrap();
    let html = dir.path().join("r.html");
    let out = run(&[
        "audit",
        file.to_str().unwrap(),
        "--sensitive",
        "illness",
        "--format",
        "json",
        "--html",
        html.to_str().unwrap(),
    ]);
    assert_eq!(out.status.code(), Some(0));
    let json = String::from_utf8(out.stdout).unwrap();
    let html = std::fs::read_to_string(html).unwrap();
    for text in [&json, &html] {
        for secret in ["Zebediah", "Quux", "Xanaduville", "Wibbleitis"] {
            assert!(!text.contains(secret), "{secret} leaked");
        }
        assert!(text.contains("full_name"));
    }
    let v: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(v["rows"], 200);
    assert_eq!(v["direct_identifiers"][0], "full_name");
    assert!(html.contains("default-src 'none'"));
    assert!(!html.contains("<script"));
}

#[test]
fn stdin_matches_a_file() {
    let dir = tempfile::tempdir().unwrap();
    let file = synth(dir.path(), "patients", "1500");
    let args = ["--qi", "age,sex", "--no-search", "--format", "json"];
    let from_file = run(&[&["audit", &file], &args[..]].concat());
    let mut child = bin()
        .args([&["audit", "-"], &args[..]].concat())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&std::fs::read(&file).unwrap())
        .unwrap();
    let from_stdin = child.wait_with_output().unwrap();
    let a: serde_json::Value = serde_json::from_slice(&from_file.stdout).unwrap();
    let b: serde_json::Value = serde_json::from_slice(&from_stdin.stdout).unwrap();
    assert_eq!(a["headline"], b["headline"]);
    assert_eq!(b["source"], "stdin");
}

#[test]
fn the_written_file_reaches_the_target() {
    let dir = tempfile::tempdir().unwrap();
    let file = synth(dir.path(), "patients", "4000");
    let out_path = dir.path().join("fixed.csv");
    let out = run(&[
        "fix",
        &file,
        "--qi",
        "age,sex,postcode",
        "-k",
        "5",
        "--drop",
        "record_id,admitted_at",
        "--write",
        out_path.to_str().unwrap(),
    ]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let written = std::fs::read_to_string(&out_path).unwrap();
    let header = written.lines().next().unwrap();
    assert!(!header.contains("record_id") && !header.contains("admitted_at"));
    // Whatever survived of the quasi-identifiers now meets k = 5.
    let qi: Vec<&str> = ["age", "sex", "postcode"]
        .into_iter()
        .filter(|c| header.split(',').any(|h| h == *c))
        .collect();
    assert_ne!(qi, [] as [&str; 0]);
    let check = run(&[
        "audit",
        out_path.to_str().unwrap(),
        "--qi",
        &qi.join(","),
        "--min-k",
        "5",
        "--no-search",
    ]);
    assert_eq!(
        check.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&check.stdout)
    );
    // At most 2% of rows were suppressed.
    assert!(written.lines().count() > 3920);
    // Writing needs a real file to read twice.
    let refused = bin()
        .args([
            "fix",
            "-",
            "--qi",
            "age",
            "--write",
            out_path.to_str().unwrap(),
        ])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert_eq!(refused.status.code(), Some(2));
}

#[test]
fn the_ledger_refuses_to_overspend() {
    let dir = tempfile::tempdir().unwrap();
    let file = synth(dir.path(), "noise", "5000");
    let ledger = dir.path().join("ledger.json");
    let ledger = ledger.to_str().unwrap();
    let out = dir.path().join("out.csv");
    let out = out.to_str().unwrap();
    let release = |eps: &str, extra: &[&str]| {
        let mut args = vec![
            "release",
            &file,
            "--by",
            "area,category",
            "--epsilon",
            eps,
            "--public-domain",
            "--ledger",
            ledger,
            "-o",
            out,
        ];
        args.extend_from_slice(extra);
        run(&args)
    };
    // No budget given and no ledger yet.
    assert_eq!(release("1/2", &[]).status.code(), Some(2));
    assert_eq!(release("1/2", &["--budget", "1"]).status.code(), Some(0));
    let table = std::fs::read_to_string(out).unwrap();
    assert!(table.starts_with("area,category,count\n"));
    assert!(table.lines().count() > 100);
    assert_eq!(release("1/2", &[]).status.code(), Some(0));
    // The third would take the total to 1.1.
    let over = release("1/10", &[]);
    assert_eq!(over.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&over.stderr).contains("budget exceeded"));
    // The budget cannot be raised from the command line.
    assert_eq!(release("1/10", &["--budget", "5"]).status.code(), Some(2));
    let saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(ledger).unwrap()).unwrap();
    assert_eq!(saved["entries"].as_array().unwrap().len(), 2);
    // Neither domain flag given.
    assert_eq!(
        run(&["release", &file, "--by", "area", "--epsilon", "1"])
            .status
            .code(),
        Some(2)
    );
    // A nonsense epsilon.
    assert_eq!(
        run(&[
            "release",
            &file,
            "--by",
            "area",
            "--epsilon",
            "-1",
            "--public-domain"
        ])
        .status
        .code(),
        Some(2)
    );
}

#[test]
fn cells_strict_and_link() {
    let dir = tempfile::tempdir().unwrap();
    let a = dir.path().join("a.csv");
    let b = dir.path().join("b.csv");
    std::fs::write(
        &a,
        "area,kind,n\nNorth,music,40\nNorth,dogs,30\nSouth,music,25\nSouth,dogs,50\n",
    )
    .unwrap();
    std::fs::write(
        &b,
        "area,kind,n\nNorth,music,41\nNorth,dogs,30\nSouth,music,25\nSouth,dogs,50\n",
    )
    .unwrap();
    let (a, b) = (a.to_str().unwrap(), b.to_str().unwrap());
    assert_eq!(
        run(&["cells", a, "--count", "n", "--strict"]).status.code(),
        Some(0)
    );
    let diff = run(&["cells", a, "--count", "n", "--compare", b, "--strict"]);
    assert_eq!(diff.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&diff.stdout).contains("1 differ by exactly 1"));

    let patients = synth(dir.path(), "patients", "500");
    let roll = synth(dir.path(), "roll", "10000");
    let out = run(&[
        "link",
        &patients,
        "--aux",
        &roll,
        "--on",
        "postcode,birth_date,sex",
        "--format",
        "json",
    ]);
    assert_eq!(out.status.code(), Some(0));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["rows"], 500);
    assert!(v["single_candidate_rows"].as_u64().unwrap() > 400);
}
