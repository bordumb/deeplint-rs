use serde_json::{Value, json};
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn project(source: &str, config: &str) -> TempDir {
    let dir = TempDir::new().expect("temporary project");
    fs::create_dir_all(dir.path().join("src")).expect("source directory");
    fs::write(dir.path().join("Cargo.toml"), "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[features]\nextra = []\n").expect("manifest");
    fs::write(dir.path().join("src/lib.rs"), source).expect("source");
    fs::write(dir.path().join("deeplint.toml"), config).expect("configuration");
    dir
}

fn run(root: &Path) -> (i32, Vec<Value>) {
    let output = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .current_dir(root)
        .args(["check", "--format", "ndjson"])
        .output()
        .expect("run binary");
    let records = String::from_utf8(output.stdout)
        .expect("utf8 output")
        .lines()
        .map(|line| serde_json::from_str(line).expect("JSON record"))
        .collect();
    (output.status.code().expect("exit status"), records)
}

fn findings<'a>(records: &'a [Value], rule: &str) -> Vec<&'a Value> {
    records
        .iter()
        .filter(|r| r["type"] == "finding" && r["rule"] == rule)
        .collect()
}

#[test]
fn cycle_and_policy_have_resolved_sites() {
    let fixture = project(
        "mod a { use crate::b::value; pub fn run() { let _ = value(); } }\nmod b { use crate::a::run; pub fn value() -> u8 { 1 } }\n",
        "[[module_policies]]\nname = \"domain boundary\"\nmodules = [\"fixture::a\"]\nforbidden = [\"fixture::b\"]\n",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 1);
    let policy = findings(&records, "forbidden-module-use");
    assert_eq!(policy.len(), 1);
    assert_eq!(policy[0]["line"], 1);
    assert_eq!(policy[0]["evidence"]["to_module"], "fixture::b");
    let cycle = findings(&records, "module-use-cycle");
    assert_eq!(cycle.len(), 1);
    assert_eq!(cycle[0]["evidence"]["edges"].as_array().unwrap().len(), 2);
}

#[test]
fn disabled_feature_does_not_create_import_edge() {
    let fixture = project(
        "mod a { #[cfg(feature = \"extra\")] use crate::b::value; }\nmod b { use crate::a::run; pub fn value() {} }\n",
        "",
    );
    let (_, records) = run(fixture.path());
    assert!(findings(&records, "module-use-cycle").is_empty());
}

#[test]
fn enabled_feature_activates_import_edge() {
    let fixture = project(
        "mod a { #[cfg(feature = \"extra\")] use crate::b::value; pub fn run() {} }\nmod b { use crate::a::run; pub fn value() {} }\n",
        "",
    );
    let output = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .current_dir(fixture.path())
        .args(["check", "--format", "ndjson", "--feature", "extra"])
        .output()
        .unwrap();
    let records: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(findings(&records, "module-use-cycle").len(), 1);
}

#[test]
fn requested_target_controls_cfg_edges() {
    let source = "mod a { #[cfg(target_os = \"linux\")] use crate::b::value; pub fn run() {} }\nmod b { use crate::a::run; pub fn value() {} }\n";
    let fixture = project(source, "");
    let output = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .current_dir(fixture.path())
        .args([
            "check",
            "--format",
            "ndjson",
            "--target",
            "x86_64-unknown-linux-gnu",
        ])
        .output()
        .unwrap();
    let records: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(findings(&records, "module-use-cycle").len(), 1);
    assert_eq!(
        records.last().unwrap()["context"]["target"],
        "x86_64-unknown-linux-gnu"
    );
}

#[test]
fn invalid_severity_names_allowed_choices() {
    let fixture = project(
        "pub fn call() {}\n",
        "[rules]\nlong-function = \"warning\"\n",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 2);
    let diagnostic = records
        .iter()
        .find(|r| r["code"] == "invalid-severity")
        .unwrap();
    assert!(diagnostic["message"].as_str().unwrap().contains("advisory"));
    assert!(diagnostic["message"].as_str().unwrap().contains("warning"));
}

#[test]
fn empty_selection_and_invalid_target_are_input_errors() {
    let fixture = project("pub fn call() {}\n", "");
    fs::create_dir_all(fixture.path().join("empty")).unwrap();
    let binary = env!("CARGO_BIN_EXE_deeplint-rs");
    let empty = Command::new(binary)
        .current_dir(fixture.path())
        .args(["check", "empty", "--format", "ndjson"])
        .output()
        .unwrap();
    assert_eq!(empty.status.code(), Some(2));
    assert!(
        String::from_utf8(empty.stdout)
            .unwrap()
            .contains("empty-selection")
    );
    let invalid = Command::new(binary)
        .current_dir(fixture.path())
        .args(["check", "--target", "invalid-target", "--format", "ndjson"])
        .output()
        .unwrap();
    assert_eq!(invalid.status.code(), Some(2));
    assert!(
        String::from_utf8(invalid.stdout)
            .unwrap()
            .contains("invalid-target")
    );
}

#[test]
fn missing_manifest_still_has_ndjson_summary() {
    let empty = TempDir::new().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .current_dir(empty.path())
        .args(["check", "--format", "ndjson"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    let records: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(records[0]["code"], "no-manifest");
    assert_eq!(records.last().unwrap()["type"], "summary");
}

#[test]
fn missing_module_keeps_findings_from_readable_source() {
    let fixture = project(
        "mod absent;\npub fn broken() -> Result<(), String> { Err(format!(\"bad\")) }\n",
        "",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 2);
    assert_eq!(findings(&records, "error-string-erasure").len(), 1);
    assert!(records.iter().any(|record| record["code"] == "source-read"));
}

#[test]
fn unknown_cfg_is_reported_as_unavailable() {
    let fixture = project(
        "#[cfg(special_build)] pub fn hidden() {}\npub fn visible() {}\n",
        "",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 2);
    assert!(
        records
            .iter()
            .any(|record| record["code"] == "cfg-unavailable")
    );
}

#[test]
fn severity_off_and_per_file_ignore_remove_findings() {
    let source = "pub fn broken() -> Result<(), String> { Err(format!(\"bad\")) }\n";
    let disabled = project(source, "[rules]\nerror-string-erasure = \"off\"\n");
    let (exit, records) = run(disabled.path());
    assert_eq!(exit, 0);
    assert!(findings(&records, "error-string-erasure").is_empty());
    let ignored = project(
        source,
        "[per_file_ignores]\n\"src/*.rs\" = [\"error-string-erasure\"]\n",
    );
    let (exit, records) = run(ignored.path());
    assert_eq!(exit, 0);
    assert!(findings(&records, "error-string-erasure").is_empty());
}

#[test]
fn macro_gap_and_readable_finding_are_both_reported() {
    let fixture = project(
        "mod other;\npub fn broken() -> Result<(), String> { Err(format!(\"bad\")) }\nmake_items!();\n",
        "",
    );
    fs::write(fixture.path().join("src/other.rs"), "pub fn invalid( {\n").unwrap();
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 2);
    assert_eq!(findings(&records, "error-string-erasure").len(), 1);
    assert!(records.iter().any(|r| r["code"] == "source-parse"));
    assert!(records.iter().any(|r| r["code"] == "macro-unavailable"));
    assert_eq!(records.last().unwrap()["status"], "partial");
}

#[test]
fn severity_and_parse_failure_preserve_partial_success() {
    let fixture = project(
        "pub fn broken() -> Result<(), String> { Err(format!(\"bad\")) }\n",
        "[rules]\nerror-string-erasure = \"error\"\n",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 1);
    assert_eq!(findings(&records, "error-string-erasure").len(), 1);
    fs::write(fixture.path().join("src/lib.rs"), "fn invalid( {\n").unwrap();
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 2);
    assert_eq!(records.last().unwrap()["status"], "partial");
}

#[test]
fn pass_through_requires_exact_parameters() {
    let fixture = project(
        "pub fn target(x: u8) -> u8 { x }\npub fn wrapper(x: u8) -> u8 { target(x) }\npub fn transformed(x: u8) -> u8 { target(x + 1) }\n",
        "",
    );
    let (_, records) = run(fixture.path());
    let wrappers = findings(&records, "pass-through-wrapper");
    assert_eq!(wrappers.len(), 1);
    assert!(
        wrappers[0]["evidence"]["owner"]
            .as_str()
            .unwrap()
            .ends_with("wrapper")
    );
}

#[test]
fn unknown_call_is_not_a_resolved_wrapper() {
    let fixture = project("pub fn wrapper(x: u8) -> u8 { missing(x) }\n", "");
    let (_, records) = run(fixture.path());
    assert!(findings(&records, "pass-through-wrapper").is_empty());
}

#[test]
fn inherent_method_forwarding_has_a_resolved_target() {
    let source = "pub struct Service;\nimpl Service { pub fn inner(&self, x: u8) -> u8 { x } pub fn wrapper(&self, x: u8) -> u8 { self.inner(x) } }\n";
    let fixture = project(source, "");
    let (_, records) = run(fixture.path());
    let wrappers = findings(&records, "pass-through-wrapper");
    assert_eq!(wrappers.len(), 1);
    assert_eq!(wrappers[0]["evidence"]["callee"], "fixture::Service::inner");
}

#[test]
fn similarity_finds_renamed_local_logic() {
    let source = r#"
pub fn alpha(input: u64) -> u64 {
    let first = input + 1;
    let second = first * 2;
    let third = second + 3;
    let fourth = third * 4;
    let fifth = fourth + 5;
    let sixth = fifth * 6;
    let seventh = sixth + 7;
    seventh * 8
}

pub fn beta(value: u64) -> u64 {
    let a = value + 1;
    let b = a * 2;
    let c = b + 3;
    let d = c * 4;
    let e = d + 5;
    let f = e * 6;
    let g = f + 7;
    g * 8
}
"#;
    let fixture = project(source, "");
    let (_, records) = run(fixture.path());
    let matches = findings(&records, "function-similarity");
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0]["evidence"]["score"], 1.0);
    assert_eq!(
        matches[0]["evidence"]["matching_statements"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn similarity_includes_production_binary_functions() {
    let body = "let first = input + 1; let second = first * 2; let third = second + 3; let fourth = third * 4; let fifth = fourth + 5; let sixth = fifth * 6; let seventh = sixth + 7; seventh * 8";
    let fixture = project(&format!("pub fn alpha(input: u64) -> u64 {{ {body} }}"), "");
    fs::write(
        fixture.path().join("src/main.rs"),
        format!("fn beta(input: u64) -> u64 {{ {body} }}\nfn main() {{}}"),
    )
    .unwrap();
    let (_, records) = run(fixture.path());
    assert_eq!(findings(&records, "function-similarity").len(), 1);
}

/// Scans bytes in one loop. `guard` adds a variable and a check that only one copy has.
fn nested_scanner(name: &str, guard: &str) -> String {
    format!(
        r#"pub fn {name}(input: &[u8]) -> Result<usize, String> {{
    let mut depth = 0;
    for (at, byte) in input.iter().enumerate() {{
        {guard}
        let opens = *byte == b'[';
        let closes = *byte == b']';
        if opens {{
            depth += 1;
            if depth > 64 {{
                return Err(format!("too deep at {{at}}"));
            }}
        }}
        if closes {{
            if depth == 0 {{
                return Err(format!("unexpected end at {{at}}"));
            }}
            depth -= 1;
        }}
        let unknown = !opens && !closes && !byte.is_ascii_whitespace();
        if unknown {{
            return Err(format!("unknown byte at {{at}}"));
        }}
    }}
    Ok(depth)
}}
"#
    )
}

#[test]
fn similarity_counts_statements_inside_blocks() {
    let source = nested_scanner("skip", "")
        + &nested_scanner("skip_raw", "let limit = 9; if at > limit { break; }");
    let fixture = project(&source, "");
    let (_, records) = run(fixture.path());
    let matches = findings(&records, "function-similarity");
    assert_eq!(matches.len(), 1, "one big loop hides the copy");
    let evidence = &matches[0]["evidence"];
    let score = evidence["score"].as_f64().unwrap();
    assert!((0.85..1.0).contains(&score), "{score}");
    // The strongest ranges are the checks inside the loop, not the lines around it.
    let ranges = evidence["matching_statements"].as_array().unwrap();
    let lines: Vec<(u64, u64)> = ranges
        .iter()
        .map(|range| {
            let line = |key: &str| range[key].as_u64().unwrap();
            (line("left_start_line"), line("left_end_line"))
        })
        .collect();
    assert_eq!(lines, vec![(13, 18), (7, 12)]);
}

#[test]
fn small_nested_functions_are_not_similarity_candidates() {
    let body = "if input > 1 { let next = input + 1; if next > 5 { return next * 3; } } input";
    let source = format!(
        "pub fn alpha(input: u64) -> u64 {{ {body} }}\npub fn beta(input: u64) -> u64 {{ {body} }}\n"
    );
    let fixture = project(&source, "");
    let (_, records) = run(fixture.path());
    assert!(findings(&records, "function-similarity").is_empty());
}

#[test]
fn independent_similarity_pair_exempts_only_that_pair() {
    let body = "let a = input + 1; let b = a * 2; let c = b + 3; let d = c * 4; let e = d + 5; let f = e * 6; let g = f + 7; g * 8";
    let source = ["live", "replay", "other"]
        .iter()
        .map(|name| format!("pub fn {name}(input: u64) -> u64 {{ {body} }}"))
        .collect::<Vec<_>>()
        .join("\n");
    let config =
        "[review]\nindependent_similarity_pairs = [[\"fixture::live\", \"fixture::replay\"]]\n";
    let fixture = project(&source, config);
    let (_, records) = run(fixture.path());
    let matches = findings(&records, "function-similarity");
    assert_eq!(matches.len(), 2);
    assert!(matches.iter().all(|record| {
        record["evidence"]["left"]["name"] != "fixture::live"
            || record["evidence"]["right"]["name"] != "fixture::replay"
    }));
}

#[test]
fn similar_shape_with_distinct_operations_is_not_a_duplicate() {
    let mut source = String::new();
    for (name, operation) in [("alpha", "left"), ("beta", "right")] {
        source.push_str(&format!("pub fn {name}(value: u64) -> u64 {{\n"));
        for _ in 0..8 {
            source.push_str(&format!("    let value = {operation}(value);\n"));
        }
        source.push_str("    value\n}\n");
    }
    source.push_str("pub fn left(x: u64) -> u64 { x }\npub fn right(x: u64) -> u64 { x }\n");
    let fixture = project(&source, "");
    let (_, records) = run(fixture.path());
    assert!(findings(&records, "function-similarity").is_empty());
}
#[test]
fn readability_thresholds_and_positions() {
    let mut source = String::from(
        "pub fn review(x: u8) {\n    if x > 0 { if x > 1 { if x > 2 { if x > 3 { let _ = x; } } } }\n",
    );
    for _ in 0..57 {
        source.push_str("    // deliberate span\n");
    }
    source.push_str("    let _ = x;\n}\n");
    source.push_str("pub fn trailing() { let x = 1;\n");
    for _ in 0..60 {
        source.push_str("    // trailing comment\n");
    }
    source.push_str("}\n");
    let fixture = project(&source, "");
    let (_, records) = run(fixture.path());
    let length = findings(&records, "long-function");
    assert_eq!(length.len(), 1);
    assert_eq!(length[0]["evidence"]["line_count"], 60);
    let depth = findings(&records, "deep-nesting");
    assert_eq!(depth.len(), 1);
    assert_eq!(depth[0]["evidence"]["depth"], 4);
}

#[test]
fn nested_function_depth_is_independent() {
    let source = "pub fn outer() {\n    fn inner(x: u8) { if x > 0 { if x > 1 { if x > 2 { if x > 3 {} } } } }\n    inner(4);\n}\n";
    let fixture = project(source, "");
    let (_, records) = run(fixture.path());
    let depth = findings(&records, "deep-nesting");
    assert_eq!(depth.len(), 1);
    assert!(
        depth[0]["evidence"]["owner"]
            .as_str()
            .unwrap()
            .ends_with("outer::inner")
    );
}

#[test]
fn lifecycle_and_hot_path_rules_have_counterexamples() {
    let source = r#"
pub struct Attempt { status: String, executor: Option<String>, started: Option<u64> }
pub struct Metadata { name: String, note: Option<String> }
pub fn inspect(attempt: &Attempt) -> bool {
    attempt.status == "PENDING" || attempt.status == "CLAIMED"
}
pub fn authorize(history: &[u64]) -> u64 {
    history.iter().sum()
}
pub fn keyed(value: &u64) -> u64 { *value }
"#;
    let config = "[[hot_path_policies]]\nname = \"log cost\"\nfunctions = [\"fixture::authorize\"]\ncollections = [\"history\"]\n";
    let fixture = project(source, config);
    let (_, records) = run(fixture.path());
    assert_eq!(findings(&records, "stringly-lifecycle").len(), 1);
    assert_eq!(findings(&records, "hot-path-collection-scan").len(), 1);
}

#[test]
fn missing_imported_item_does_not_invent_a_cycle() {
    let fixture = project(
        "mod a { use crate::b::value; }\nmod b { use crate::a::missing; pub fn value() {} }\n",
        "",
    );
    let (_, records) = run(fixture.path());
    assert!(findings(&records, "module-use-cycle").is_empty());
}

#[test]
fn one_finding_for_a_component_with_multiple_cycles() {
    let source = "mod a { use crate::b::call; use crate::c::call; pub fn call() {} }\nmod b { use crate::a::call; pub fn call() {} }\nmod c { use crate::a::call; pub fn call() {} }\n";
    let fixture = project(source, "");
    let (_, records) = run(fixture.path());
    let cycles = findings(&records, "module-use-cycle");
    assert_eq!(cycles.len(), 1);
    assert_eq!(
        cycles[0]["evidence"]["members"].as_array().unwrap().len(),
        3
    );
}

#[test]
fn discovers_nested_out_of_line_modules() {
    let fixture = project("mod outer;\n", "");
    fs::create_dir_all(fixture.path().join("src/outer")).unwrap();
    fs::write(
        fixture.path().join("src/outer.rs"),
        "mod inner; pub fn call() {}\n",
    )
    .unwrap();
    fs::write(
        fixture.path().join("src/outer/inner.rs"),
        "use crate::outer::call;\n",
    )
    .unwrap();
    fs::write(fixture.path().join("deeplint.toml"), "[[module_policies]]\nname = \"boundary\"\nmodules = [\"fixture::outer::inner\"]\nforbidden = [\"fixture::outer\"]\n").unwrap();
    let (_, records) = run(fixture.path());
    let uses = findings(&records, "forbidden-module-use");
    assert_eq!(uses.len(), 1);
    assert_eq!(uses[0]["path"], "src/outer/inner.rs");
}

#[test]
fn policy_checks_use_inside_function() {
    let fixture = project(
        "mod domain { pub fn run() { use crate::adapter::execute; execute(); } }\nmod adapter { pub fn execute() {} }\n",
        "[[module_policies]]\nname = \"domain boundary\"\nmodules = [\"fixture::domain\"]\nforbidden = [\"fixture::adapter\"]\n",
    );
    let (_, records) = run(fixture.path());
    let uses = findings(&records, "forbidden-module-use");
    assert_eq!(uses.len(), 1);
    assert_eq!(uses[0]["line"], 1);
}

#[test]
fn renamed_module_use_resolves_later_import() {
    let fixture = project(
        "mod a { pub fn call() {} }\nmod b { use crate::a as imported; use imported::call; }\n",
        "[[module_policies]]\nname = \"boundary\"\nmodules = [\"fixture::b\"]\nforbidden = [\"fixture::a\"]\n",
    );
    let (_, records) = run(fixture.path());
    let uses = findings(&records, "forbidden-module-use");
    assert_eq!(uses.len(), 2);
    assert!(
        uses.iter()
            .any(|record| record["evidence"]["raw_path"] == "imported::call")
    );
}

#[test]
fn literal_public_reexport_resolves_original_owner() {
    let fixture = project(
        "mod original { pub fn call() {} }\nmod facade { pub use crate::original::call; }\nmod consumer { use crate::facade::call; }\n",
        "[[module_policies]]\nname = \"boundary\"\nmodules = [\"fixture::consumer\"]\nforbidden = [\"fixture::original\"]\n",
    );
    let (_, records) = run(fixture.path());
    let uses = findings(&records, "forbidden-module-use");
    assert_eq!(uses.len(), 1);
    assert_eq!(uses[0]["evidence"]["to_module"], "fixture::original");
    assert_eq!(uses[0]["evidence"]["raw_path"], "crate::facade::call");
}

#[test]
fn explicit_file_selection_does_not_report_unselected_struct() {
    let fixture = project("mod other;\n", "");
    fs::write(fixture.path().join("src/other.rs"), "pub struct Attempt { status: String, executor: Option<String>, started: Option<u64> }\npub fn inspect(a: &Attempt) -> bool { a.status == \"PENDING\" || a.status == \"CLAIMED\" }\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .current_dir(fixture.path())
        .args(["check", "src/lib.rs", "--format", "ndjson"])
        .output()
        .unwrap();
    let records: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert!(findings(&records, "stringly-lifecycle").is_empty());
}

#[test]
fn crate_policy_uses_cargo_identity_and_manifest_site() {
    let fixture = TempDir::new().unwrap();
    fs::write(
        fixture.path().join("Cargo.toml"),
        "[workspace]\nmembers = [\"core\", \"adapter\", \"adapter-extra\"]\nresolver = \"3\"\n",
    )
    .unwrap();
    for name in ["core", "adapter", "adapter-extra"] {
        fs::create_dir_all(fixture.path().join(name).join("src")).unwrap();
        fs::write(
            fixture.path().join(name).join("src/lib.rs"),
            "pub fn run() {}\n",
        )
        .unwrap();
        fs::write(
            fixture.path().join(name).join("Cargo.toml"),
            format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"),
        )
        .unwrap();
    }
    fs::write(fixture.path().join("core/Cargo.toml"), "[package]\nname = \"core\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[dependencies]\nlocal_adapter = { package = \"adapter\", path = \"../adapter\" }\nadapter-extra = { path = \"../adapter-extra\" }\n").unwrap();
    fs::write(fixture.path().join("deeplint.toml"), "[[crate_policies]]\nname = \"core boundary\"\npackages = [\"core\"]\nforbidden = [\"adapter\"]\n").unwrap();
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 1);
    let dependencies = findings(&records, "forbidden-crate-dependency");
    assert_eq!(dependencies.len(), 1);
    assert_eq!(dependencies[0]["path"], "core/Cargo.toml");
    assert_eq!(dependencies[0]["evidence"]["rename"], "local_adapter");
}

#[test]
fn library_and_binary_modules_do_not_share_cycle_edges() {
    let fixture = project(
        "mod a { pub fn call() {} }\nmod b { use crate::a::call; pub fn call() {} }\n",
        "",
    );
    fs::write(fixture.path().join("src/main.rs"), "mod a { use crate::b::call; pub fn call() {} }\nmod b { pub fn call() {} }\nfn main() {}\n").unwrap();
    let (_, records) = run(fixture.path());
    assert!(findings(&records, "module-use-cycle").is_empty());
}

#[test]
fn explain_uses_specific_rule_evidence() {
    let output = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .args(["explain", "function-similarity"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("renaming"));
    assert!(text.contains("Counterexample:"));
    assert!(text.contains("Independent replay"));
}

#[test]
fn serial_and_parallel_output_match() {
    let fixture = project("pub fn long() {\n}\n", "");
    let binary = env!("CARGO_BIN_EXE_deeplint-rs");
    let serial = Command::new(binary)
        .current_dir(fixture.path())
        .args(["check", "--format", "ndjson", "-n", "1"])
        .output()
        .unwrap();
    let parallel = Command::new(binary)
        .current_dir(fixture.path())
        .args(["check", "--format", "ndjson", "-n", "2"])
        .output()
        .unwrap();
    assert_eq!(serial.status, parallel.status);
    assert_eq!(serial.stdout, parallel.stdout);
    let last: Value = serde_json::from_str(
        String::from_utf8(serial.stdout)
            .unwrap()
            .lines()
            .last()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(last["context"]["default_features"], true);
}

#[test]
fn configured_outcome_branch_preserves_receipt_question() {
    let source = r#"
pub struct Report { pub receipt: u8, pub export: Result<(), String> }
pub enum Failure { Lost { receipt: u8 }, Plain(String) }
pub fn erased(report: Report) -> Result<(), Failure> {
    if let Err(error) = report.export {
        return Err(Failure::Plain(format!("receipt={} {error}", report.receipt)));
    }
    Ok(())
}

pub fn preserved(report: Report) -> Result<(), Failure> {
    if let Err(_error) = report.export {
        return Err(Failure::Lost { receipt: report.receipt });
    }
    Ok(())
}
pub fn before_commit() -> Result<(), Failure> { Err(Failure::Plain("preflight".into())) }
"#;
    let config = "[[outcome_policies]]\nname = \"receipt\"\nfunctions = [\"fixture::erased\", \"fixture::preserved\", \"fixture::before_commit\"]\noutcome_fields = [\"export\"]\nreceipt_fields = [\"receipt\"]\n";
    let fixture = project(source, config);
    let (_, records) = run(fixture.path());
    let matches = findings(&records, "committed-outcome-erasure");
    assert_eq!(matches.len(), 1);
    assert_eq!(matches[0]["evidence"]["owner"], "fixture::erased");
    assert_eq!(matches[0]["line"], 5);
    assert!(
        matches[0]["message"]
            .as_str()
            .unwrap()
            .contains("recover the receipt")
    );
}

#[test]
fn unrelated_receipt_struct_does_not_hide_erasure() {
    let source = "pub struct Report { pub receipt: u8, pub export: Result<(), String> }\npub struct Failure { pub receipt: u8 }\npub fn erased(report: Report) -> Result<(), String> { if let Err(error) = report.export { let _unused = Failure { receipt: report.receipt }; return Err(error); } Ok(()) }\n";
    let config = "[[outcome_policies]]\nname = \"receipt\"\nfunctions = [\"fixture::erased\"]\noutcome_fields = [\"export\"]\nreceipt_fields = [\"receipt\"]\n";
    let fixture = project(source, config);
    let (_, records) = run(fixture.path());
    assert_eq!(findings(&records, "committed-outcome-erasure").len(), 1);
}

#[test]
fn configured_history_path_follows_resolved_calls_only() {
    let source = r#"
fn load_all() -> usize { 10 }
fn keyed() -> usize { 1 }
fn middle() -> usize { load_all() }
pub fn request() -> usize { middle() }
pub fn request_keyed() -> usize { keyed() }
"#;
    let config = "[[history_path_policies]]\nname = \"request work\"\nrequests = [\"fixture::request\", \"fixture::request_keyed\"]\nscanners = [\"fixture::load_all\"]\n";
    let fixture = project(source, config);
    let (_, records) = run(fixture.path());
    let matches = findings(&records, "request-history-scan-path");
    assert_eq!(matches.len(), 1);
    assert_eq!(
        matches[0]["evidence"]["call_path"],
        json!(["fixture::request", "fixture::middle", "fixture::load_all"])
    );
    assert_eq!(
        matches[0]["evidence"]["call_sites"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
}

#[test]
fn history_path_resolves_super_and_reports_unknown_configured_symbol() {
    let source = "mod store { pub fn load_all() {} }\nmod request { pub fn run() { super::store::load_all(); } }\n";
    let valid = "[[history_path_policies]]\nname = \"history\"\nrequests = [\"fixture::request::run\"]\nscanners = [\"fixture::store::load_all\"]\n";
    let fixture = project(source, valid);
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    assert_eq!(findings(&records, "request-history-scan-path").len(), 1);
    fs::write(
        fixture.path().join("deeplint.toml"),
        valid.replace("fixture::store::load_all", "fixture::store::missing"),
    )
    .unwrap();
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 2);
    assert!(
        records
            .iter()
            .any(|record| record["type"] == "diagnostic" && record["code"] == "unknown-symbol")
    );
    assert!(findings(&records, "request-history-scan-path").is_empty());
}

#[test]
fn history_path_follows_explicit_and_chained_glob_imports() {
    let source = "mod history { pub fn scan() {} }\nmod other { pub fn scan() {} }\nmod facade { pub use super::history::*; }\nmod gateway { use super::facade::*; use super::history::scan as renamed; pub fn imported() { scan(); } pub fn aliased() { renamed(); } pub fn qualified() { super::history::scan(); } }\n";
    let config = "[[history_path_policies]]\nname = \"history\"\nrequests = [\"fixture::gateway::imported\", \"fixture::gateway::aliased\", \"fixture::gateway::qualified\"]\nscanners = [\"fixture::history::scan\"]\n";
    let fixture = project(source, config);
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    let matches = findings(&records, "request-history-scan-path");
    assert_eq!(matches.len(), 3);
    assert!(
        matches
            .iter()
            .all(|record| record["evidence"]["scanner"] == "fixture::history::scan")
    );
}

#[test]
fn history_path_follows_parent_and_root_glob_chain() {
    let source = "mod history { pub fn scan() {} }\nmod state { pub use super::history::*; }\npub use state::*;\nmod gateway { use super::*; pub fn request() { scan(); } }\n";
    let config = "[[history_path_policies]]\nname = \"history\"\nrequests = [\"fixture::gateway::request\"]\nscanners = [\"fixture::history::scan\"]\n";
    let fixture = project(source, config);
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    assert_eq!(findings(&records, "request-history-scan-path").len(), 1);
}

#[test]
fn macro_rules_definition_alone_does_not_make_scan_partial() {
    let fixture = project(
        "macro_rules! build { () => { 1u8 } }\npub fn value() -> u8 { build!() }\n",
        "",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    assert_eq!(records.last().unwrap()["status"], "complete");
}

#[test]
fn deeplint_workspace_scans_without_findings_or_gaps() {
    let output = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["check", "--format", "ndjson"])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let records: Vec<Value> = String::from_utf8(output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(records.last().unwrap()["status"], "complete");
    assert_eq!(records.last().unwrap()["advisories"], 0);
    assert_eq!(records.last().unwrap()["diagnostics"], 0);
}

#[test]
fn method_cfg_respects_target_and_unknown_conditions() {
    let fixture = project(
        r#"pub struct Runner;
impl Runner {
    #[cfg(target_os = "linux")]
    pub fn linux_only() { if true { if true { if true { if true {} } } } }
    #[cfg(target_os = "macos")]
    pub fn mac_only() { if true { if true { if true { if true {} } } } }
}
"#,
        "",
    );
    let binary = env!("CARGO_BIN_EXE_deeplint-rs");
    for (target, expected) in [
        ("aarch64-apple-darwin", "fixture::Runner::mac_only"),
        ("x86_64-unknown-linux-gnu", "fixture::Runner::linux_only"),
    ] {
        let output = Command::new(binary)
            .current_dir(fixture.path())
            .args(["check", "--target", target, "--format", "ndjson"])
            .output()
            .unwrap();
        let records: Vec<Value> = String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let matches = findings(&records, "deep-nesting");
        assert_eq!(matches.len(), 1, "{records:?}");
        assert_eq!(matches[0]["evidence"]["owner"], expected);
    }
    fs::write(fixture.path().join("src/lib.rs"), "pub struct Runner; impl Runner { #[cfg(unknown_condition)] pub fn unknown() { if true { if true { if true { if true {} } } } } }\n").unwrap();
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 2);
    assert!(
        records
            .iter()
            .any(|record| record["code"] == "cfg-unavailable")
    );
    assert!(findings(&records, "deep-nesting").is_empty());
}

#[test]
fn densely_linked_modules_do_not_stall_the_cycle_search() {
    // Every `c*` module links to every other, and only `b` leads back to `a`.
    let names: Vec<String> = (10..34).map(|n| format!("c{n}")).collect();
    let mut source = String::from(
        "pub mod a { use crate::b::X as B; pub struct X; }\npub mod z { use crate::a::X as A; pub struct X; }\n",
    );
    let links = |from: &str| -> String {
        let others = names.iter().filter(|name| *name != from);
        others
            .map(|name| format!("use crate::{name}::X as U{name}; "))
            .collect()
    };
    source.push_str(&format!(
        "pub mod b {{ {} use crate::z::X as Z; pub struct X; }}\n",
        links("b")
    ));
    for name in &names {
        source.push_str(&format!(
            "pub mod {name} {{ {} use crate::b::X as B; pub struct X; }}\n",
            links(name)
        ));
    }
    let fixture = project(&source, "");
    let started = std::time::Instant::now();
    let (_, records) = run(fixture.path());
    let cycles = findings(&records, "module-use-cycle");
    assert_eq!(cycles.len(), 1);
    let path: Vec<&str> = cycles[0]["evidence"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|edge| edge["to_module"].as_str().unwrap())
        .collect();
    assert_eq!(path, ["fixture::b", "fixture::z", "fixture::a"]);
    assert!(started.elapsed().as_secs() < 20);
}

#[test]
fn check_leaves_the_lock_file_as_it_was() {
    let fixture = project("pub fn ok() {}\n", "");
    let member = fixture.path().join("helper");
    fs::create_dir_all(member.join("src")).expect("member directory");
    fs::write(
        member.join("Cargo.toml"),
        "[package]\nname = \"helper\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("member manifest");
    fs::write(member.join("src/lib.rs"), "").expect("member source");
    let lock = fixture.path().join("Cargo.lock");

    let (exit, _) = run(fixture.path());
    assert_eq!(exit, 0);
    assert!(!lock.exists(), "check created a lock file");

    // Valid, but it does not list the dependency added below.
    let outdated =
        "# kept as it is\nversion = 4\n\n[[package]]\nname = \"fixture\"\nversion = \"0.1.0\"\n";
    fs::write(&lock, outdated).expect("lock file");
    let manifest = fixture.path().join("Cargo.toml");
    let mut content = fs::read_to_string(&manifest).expect("manifest");
    content.push_str("[dependencies]\nhelper = { path = \"helper\" }\n[workspace]\n");
    fs::write(&manifest, content).expect("manifest");
    let (exit, _) = run(fixture.path());
    assert_eq!(exit, 0);
    assert_eq!(fs::read_to_string(&lock).expect("lock file"), outdated);

    // From a member, the lock file of the workspace root is the one at risk.
    fs::remove_file(&lock).expect("remove lock file");
    let (exit, _) = run(&member);
    assert_eq!(exit, 0);
    assert!(!lock.exists() && !member.join("Cargo.lock").exists());
}
