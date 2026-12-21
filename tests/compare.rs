use serde_json::{Value, json};
use std::fs;
use std::process::Command;
use tempfile::TempDir;

fn report(dir: &TempDir, name: &str, status: &str, target: &str, findings: &[Value]) -> String {
    let path = dir.path().join(name);
    let context = json!({"target":target,"features":[],"default_features":true,"packages":["fixture"],"target_kinds":["lib"]});
    let mut lines: Vec<String> = findings.iter().map(Value::to_string).collect();
    lines.push(json!({"schema_version":1,"type":"summary","status":status,"errors":0,"advisories":findings.len(),"diagnostics":0,"context":context}).to_string());
    fs::write(&path, lines.join("\n") + "\n").unwrap();
    path.to_string_lossy().to_string()
}

fn finding(owner: &str, path: &str, line_count: usize) -> Value {
    json!({"schema_version":1,"type":"finding","rule":"long-function","severity":"advisory","path":path,"line":4,"column":1,"message":"review","evidence":{"owner":owner,"start_line":4,"end_line":3+line_count,"line_count":line_count}})
}

fn compare(base: &str, candidate: &str, moves: &[&str]) -> (i32, Vec<Value>) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"));
    command.args(["compare", base, candidate, "--format", "ndjson"]);
    for moved in moves {
        command.args(["--move", moved]);
    }
    let output = command.output().unwrap();
    let records = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    (output.status.code().unwrap(), records)
}

#[test]
fn moved_function_pairs_only_with_explicit_mapping() {
    let dir = TempDir::new().unwrap();
    let base = report(
        &dir,
        "base.ndjson",
        "complete",
        "aarch64-apple-darwin",
        &[finding("fixture::old::run", "src/old.rs", 500)],
    );
    let candidate = report(
        &dir,
        "candidate.ndjson",
        "complete",
        "aarch64-apple-darwin",
        &[finding("fixture::new::run", "src/new.rs", 500)],
    );
    let (_, unmapped) = compare(&base, &candidate, &[]);
    assert_eq!(unmapped.last().unwrap()["added"], 1);
    assert_eq!(unmapped.last().unwrap()["removed"], 1);
    let (exit, mapped) = compare(&base, &candidate, &["fixture::old::run=fixture::new::run"]);
    assert_eq!(exit, 0);
    assert_eq!(mapped.last().unwrap()["persistent"], 1);
    let paired = mapped
        .iter()
        .find(|record| record["type"] == "comparison-finding")
        .unwrap();
    assert_eq!(paired["base_path"], "src/old.rs");
    assert_eq!(paired["candidate_path"], "src/new.rs");
    assert_eq!(paired["measurement_changed"], false);
}

#[test]
fn compare_rejects_partial_mismatched_and_duplicate_reports() {
    let dir = TempDir::new().unwrap();
    let base = report(
        &dir,
        "base.ndjson",
        "complete",
        "aarch64-apple-darwin",
        &[finding("fixture::run", "src/lib.rs", 60)],
    );
    let partial = report(
        &dir,
        "partial.ndjson",
        "partial",
        "aarch64-apple-darwin",
        &[],
    );
    let target = report(
        &dir,
        "target.ndjson",
        "complete",
        "x86_64-unknown-linux-gnu",
        &[],
    );
    let duplicate = report(
        &dir,
        "duplicate.ndjson",
        "complete",
        "aarch64-apple-darwin",
        &[
            finding("fixture::run", "src/lib.rs", 60),
            finding("fixture::run", "src/lib.rs", 61),
        ],
    );
    for path in [&partial, &target, &duplicate] {
        let (exit, records) = compare(&base, path, &[]);
        assert_eq!(exit, 2);
        assert_eq!(records[0]["type"], "diagnostic");
    }
}

#[test]
fn compare_separates_test_counts_and_changed_measurement() {
    let dir = TempDir::new().unwrap();
    let base = report(
        &dir,
        "base.ndjson",
        "complete",
        "aarch64-apple-darwin",
        &[finding("fixture::run", "src/lib.rs", 60)],
    );
    let candidate = report(
        &dir,
        "candidate.ndjson",
        "complete",
        "aarch64-apple-darwin",
        &[
            finding("fixture::run", "src/lib.rs", 70),
            finding("scenario::check", "tests/scenario.rs", 80),
        ],
    );
    let (exit, records) = compare(&base, &candidate, &[]);
    assert_eq!(exit, 0);
    assert!(
        records
            .iter()
            .any(|record| record["type"] == "comparison-count"
                && record["scope"] == "test"
                && record["candidate"] == 1)
    );
    assert!(
        records
            .iter()
            .any(|record| record["type"] == "comparison-finding"
                && record["status"] == "persistent"
                && record["measurement_changed"] == true)
    );
    assert_eq!(records.last().unwrap()["added"], 1);
}

#[test]
fn malformed_missing_and_repeated_summaries_are_rejected() {
    let dir = TempDir::new().unwrap();
    let base = report(&dir, "base.ndjson", "complete", "aarch64-apple-darwin", &[]);
    let valid = fs::read_to_string(&base).unwrap();
    for (name, content) in [
        ("malformed.ndjson", "{bad json\n".to_string()),
        ("missing.ndjson", "".to_string()),
        ("repeated.ndjson", format!("{valid}{valid}")),
    ] {
        let path = dir.path().join(name);
        fs::write(&path, content).unwrap();
        let (exit, records) = compare(&base, &path.to_string_lossy(), &[]);
        assert_eq!(exit, 2);
        assert_eq!(records[0]["code"], "comparison-input");
    }
}

#[test]
fn split_test_reports_count_maximum_and_cumulative_flagged_lines() {
    let dir = TempDir::new().unwrap();
    let base = report(
        &dir,
        "base.ndjson",
        "complete",
        "aarch64-apple-darwin",
        &[finding("scenario::one", "tests/scenario.rs", 3000)],
    );
    let candidate = report(
        &dir,
        "candidate.ndjson",
        "complete",
        "aarch64-apple-darwin",
        &[
            finding("scenario::a", "tests/a.rs", 1200),
            finding("scenario::b", "tests/b.rs", 1100),
            finding("scenario::c", "tests/c.rs", 900),
        ],
    );
    let (exit, records) = compare(&base, &candidate, &[]);
    assert_eq!(exit, 0);
    let size = records
        .iter()
        .find(|record| record["type"] == "comparison-size" && record["scope"] == "test")
        .unwrap();
    assert_eq!(size["base_max_flagged_function_lines"], 3000);
    assert_eq!(size["candidate_max_flagged_function_lines"], 1200);
    assert_eq!(size["base_cumulative_flagged_function_lines"], 3000);
    assert_eq!(size["candidate_cumulative_flagged_function_lines"], 3200);
}

fn write_structured_report(dir: &TempDir, name: &str, structure: Value) -> String {
    let context = json!({"target":"aarch64-apple-darwin","features":[],"default_features":true,"packages":["fixture"],"target_kinds":["lib"]});
    let path = dir.path().join(name);
    let summary = json!({"schema_version":1,"type":"summary","status":"complete","errors":0,"advisories":0,"diagnostics":0,"context":context,"structure":structure});
    fs::write(&path, format!("{summary}\n")).unwrap();
    path.to_string_lossy().to_string()
}

#[test]
fn compare_emits_structural_deltas_when_snapshots_present() {
    let dir = TempDir::new().unwrap();
    let base = write_structured_report(
        &dir,
        "base.ndjson",
        json!({
            "crate_dependencies": ["fixture->serde(normal)"],
            "module_edges": ["lib|fixture::a->fixture::b"],
            "module_coupling": {"fixture::a": {"fan_in": 0, "fan_out": 1}, "fixture::b": {"fan_in": 1, "fan_out": 0}},
            "unsafe_sites": 0,
            "allow_attributes": 1,
            "module_pub_items": {"fixture::a": 2}
        }),
    );
    let cand = write_structured_report(
        &dir,
        "cand.ndjson",
        json!({
            "crate_dependencies": ["fixture->serde(normal)", "fixture->reqwest(normal)"],
            "module_edges": ["lib|fixture::a->fixture::b", "lib|fixture::a->fixture::c"],
            "module_coupling": {"fixture::a": {"fan_in": 0, "fan_out": 2}, "fixture::b": {"fan_in": 1, "fan_out": 0}, "fixture::c": {"fan_in": 1, "fan_out": 0}},
            "unsafe_sites": 2,
            "allow_attributes": 3,
            "module_pub_items": {"fixture::a": 5}
        }),
    );
    let (exit, records) = compare(&base, &cand, &[]);
    assert_eq!(exit, 0);
    let structure = records
        .iter()
        .find(|r| r["type"] == "comparison-structure")
        .expect("comparison-structure record");
    assert_eq!(
        structure["added_crate_dependencies"],
        json!(["fixture->reqwest(normal)"])
    );
    assert_eq!(
        structure["added_module_edges"],
        json!(["lib|fixture::a->fixture::c"])
    );
    assert_eq!(structure["base_unsafe_sites"], 0);
    assert_eq!(structure["candidate_unsafe_sites"], 2);
    assert_eq!(structure["base_allow_attributes"], 1);
    assert_eq!(structure["candidate_allow_attributes"], 3);
    assert_eq!(
        structure["coupling_changes"]["fixture::a"]["candidate_fan_out"],
        2
    );
    assert_eq!(structure["pub_item_changes"]["fixture::a"]["candidate"], 5);
}
