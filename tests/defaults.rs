//! What `check` shows without settings: the best findings first, and no noise.
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn project(files: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().expect("temporary folder");
    write(
        dir.path(),
        "Cargo.toml",
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    for (path, content) in files {
        write(dir.path(), path, content);
    }
    dir
}

fn write(root: &Path, path: &str, content: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().expect("parent folder")).expect("folder");
    fs::write(path, content).expect("file");
}

fn run(dir: &TempDir, args: &[&str]) -> (i32, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .current_dir(dir.path())
        .args(args)
        .output()
        .expect("deeplint-rs runs");
    let text = output.stdout.into_iter().chain(output.stderr).collect();
    (
        output.status.code().expect("exit status"),
        String::from_utf8(text).expect("UTF-8"),
    )
}

fn records(dir: &TempDir, args: &[&str]) -> Vec<Value> {
    let args = [&["check", "--format", "ndjson"], args].concat();
    let (_, output) = run(dir, &args);
    let lines = output.lines();
    lines
        .map(|line| serde_json::from_str(line).expect("JSON record"))
        .collect()
}

fn rules(records: &[Value]) -> Vec<&str> {
    records
        .iter()
        .filter_map(|record| record["rule"].as_str())
        .collect()
}

/// `steps` lines of arithmetic, different for each `seed`, so only equal seeds look alike.
fn function(name: &str, seed: &str, steps: usize) -> String {
    let steps: String = (0..steps)
        .map(|n| format!("    let total = {seed}_{n}(total, {n});\n"))
        .collect();
    format!("pub fn {name}(input: u64) -> u64 {{\n    let total = input;\n{steps}    total\n}}\n")
}

/// Two copies of 10 lines before two of 30, a hidden parse failure above both, and one
/// environment variable, which only an optional rule reports.
fn mixed_project() -> TempDir {
    let source = [
        "pub fn price(text: &str) -> u64 { text.parse().unwrap_or(0) }\n".to_string(),
        "pub fn home() -> Option<std::ffi::OsString> { std::env::var_os(\"HOME\") }\n".to_string(),
        function("short_a", "alpha", 10),
        function("short_b", "alpha", 10),
        function("long_a", "beta", 30),
        function("long_b", "beta", 30),
    ];
    project(&[("src/lib.rs", &source.concat())])
}

#[test]
fn the_best_findings_come_first() {
    let found = records(&mixed_project(), &["--all"]);
    assert_eq!(
        rules(&found),
        [
            "function-similarity",
            "function-similarity",
            "silent-fallback",
            "ambient-global-state"
        ]
    );
    // The larger copy is worth more, although it comes later in the file.
    assert_eq!(found[0]["evidence"]["left"]["name"], "fixture::long_a");
}

#[test]
fn an_error_comes_before_every_advisory() {
    let dir = mixed_project();
    write(
        dir.path(),
        "deeplint.toml",
        "[rules]\nambient-global-state = \"error\"\n",
    );
    let found = records(&dir, &[]);
    assert_eq!(rules(&found)[0], "ambient-global-state");
}

#[test]
fn optional_rules_are_counted_but_not_shown() {
    let dir = mixed_project();
    let found = records(&dir, &[]);
    assert!(!rules(&found).contains(&"ambient-global-state"));
    let summary = found.last().expect("summary");
    assert_eq!(summary["not_shown"]["ambient-global-state"], 1);
    assert_eq!(summary["advisories"], 3);
    let (code, text) = run(&dir, &["check"]);
    assert_eq!(code, 0);
    assert!(
        text.contains("not shown: 1 from optional rules (ambient-global-state 1)"),
        "{text}"
    );
    assert!(text.contains("--all"));

    let everything = records(&dir, &["--all"]);
    assert_eq!(
        everything.last().expect("summary")["not_shown"],
        serde_json::json!({})
    );
}

#[test]
fn compare_needs_the_same_view_of_optional_rules() {
    let dir = mixed_project();
    let (_, default) = run(&dir, &["check", "--format", "ndjson"]);
    let (_, all) = run(&dir, &["check", "--all", "--format", "ndjson"]);
    write(dir.path(), "default.ndjson", &default);
    write(dir.path(), "all.ndjson", &all);
    for pair in [
        ["default.ndjson", "all.ndjson"],
        ["all.ndjson", "default.ndjson"],
    ] {
        let (code, text) = run(&dir, &["compare", pair[0], pair[1]]);
        assert_eq!(code, 2);
        assert!(text.contains("--all"), "{text}");
    }
    let (code, text) = run(&dir, &["compare", "all.ndjson", "all.ndjson"]);
    assert_eq!(code, 0, "{text}");
}

#[test]
fn settings_decide_about_optional_rules() {
    let dir = mixed_project();
    for (severity, shown) in [("advisory", true), ("off", false)] {
        let config = format!("[rules]\nambient-global-state = \"{severity}\"\n");
        write(dir.path(), "deeplint.toml", &config);
        for args in [&[][..], &["--all"]] {
            let found = records(&dir, args);
            let is_shown = rules(&found).contains(&"ambient-global-state");
            assert_eq!(is_shown, shown, "{severity} {args:?}");
            let summary = found.last().expect("summary");
            assert_eq!(summary["not_shown"], serde_json::json!({}));
        }
    }
}

#[test]
fn examples_may_repeat_code() {
    let copies = function("one", "same", 12) + &function("two", "same", 12);
    let main = format!("{copies}fn main() {{}}\n");
    let dir = project(&[
        ("src/lib.rs", ""),
        ("examples/demo.rs", &main),
        ("benches/speed.rs", &main),
    ]);
    assert!(rules(&records(&dir, &[])).is_empty());
    // A module that happens to be called `examples` is ordinary code.
    write(dir.path(), "src/lib.rs", "pub mod examples;\n");
    write(dir.path(), "src/examples/mod.rs", &copies);
    assert_eq!(rules(&records(&dir, &[])), ["function-similarity"]);
}

#[test]
fn a_replaced_rule_names_the_lint_to_use() {
    let dir = project(&[("src/lib.rs", "")]);
    let (code, text) = run(&dir, &["explain", "long-function"]);
    assert_eq!(code, 2);
    assert!(text.contains("clippy::too_many_lines"), "{text}");
    for config in [
        "[rules]\nlong-function = \"off\"\n",
        "[per_file_ignores]\n\"src/*.rs\" = [\"long-function\"]\n",
    ] {
        write(dir.path(), "deeplint.toml", config);
        let (code, text) = run(&dir, &["check"]);
        assert_eq!(code, 2);
        assert!(text.contains("clippy::too_many_lines"), "{text}");
        assert!(text.contains("skills configure-rules/clippy"), "{text}");
    }
}
