use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn project(files: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new().expect("temporary project");
    let manifest = "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
    write(dir.path(), "Cargo.toml", manifest);
    for (path, content) in files {
        write(dir.path(), path, content);
    }
    dir
}

fn write(root: &Path, path: &str, content: &str) {
    let full = root.join(path);
    fs::create_dir_all(full.parent().expect("parent")).expect("directory");
    fs::write(full, content).expect("file");
}

fn check(dir: &TempDir) -> (i32, Vec<Value>) {
    let output = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .current_dir(dir.path())
        .args(["check", "--format", "ndjson"])
        .output()
        .expect("run binary");
    let text = String::from_utf8(output.stdout).expect("utf8 output");
    let records = text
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

/// `(path, shape, what is switched off)` for every finding.
fn reported(records: &[Value]) -> BTreeSet<(String, String, String)> {
    findings(records, "disabled-guardrail")
        .into_iter()
        .map(|f| {
            let lost = f["evidence"]["lost"].as_array().expect("lost").iter();
            let lost: Vec<_> = lost.map(|l| l.as_str().expect("text")).collect();
            let shape = f["evidence"]["shape"].as_str().expect("shape");
            let path = f["path"].as_str().expect("path");
            (path.to_string(), shape.to_string(), lost.join(" "))
        })
        .collect()
}

fn expected(items: &[(&str, &str, &str)]) -> BTreeSet<(String, String, String)> {
    items
        .iter()
        .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
        .collect()
}

const ROOT: &str = "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\n\n[workspace.lints.rust]\nunsafe_code = \"forbid\"\n\n[workspace.lints.clippy]\nunwrap_used = \"deny\"\nexit = { level = \"deny\", priority = 1 }\ntodo = \"warn\"\n";

fn member(name: &str, rest: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n{rest}")
}

const INHERITS: &str = "[lints]\nworkspace = true\n";

#[test]
fn crate_wide_allows_of_denied_lints_need_a_reason() {
    let (a, b, c) = (
        member("a", INHERITS),
        member("b", INHERITS),
        member("c", INHERITS),
    );
    let dir = project(&[
        ("Cargo.toml", ROOT),
        ("clippy.toml", "disallowed-methods = [\"std::env::var\"]\n"),
        ("crates/a/Cargo.toml", &a),
        (
            "crates/a/src/lib.rs",
            "#![allow(clippy::unwrap_used, clippy::todo)]\n#![allow(clippy::disallowed_methods, dead_code)]\npub fn f() {}\n",
        ),
        (
            "crates/a/src/main.rs",
            "#![allow(clippy::exit, reason = \"a command line tool\")]\nfn main() {}\n",
        ),
        (
            "crates/a/tests/t.rs",
            "#![allow(clippy::unwrap_used)]\n#[test] fn t() { assert_eq!(1, 1); }\n",
        ),
        ("crates/b/Cargo.toml", &b),
        (
            "crates/b/src/lib.rs",
            "#![cfg_attr(test, allow(clippy::unwrap_used))]\n#![allow(clippy::disallowed_types)]\n#[allow(clippy::unwrap_used)]\npub fn f() {}\n",
        ),
        ("crates/c/Cargo.toml", &c),
        (
            "crates/c/src/lib.rs",
            "#![allow(warnings)]\npub fn f() {}\n",
        ),
    ]);
    let (_, records) = check(&dir);
    assert_eq!(
        reported(&records),
        expected(&[
            (
                "crates/a/src/lib.rs",
                "crate-allow",
                "clippy::disallowed_methods clippy::unwrap_used"
            ),
            ("crates/c/src/lib.rs", "crate-allow", "warnings"),
        ])
    );
}

#[test]
fn crates_that_miss_workspace_lints_are_reported() {
    let own = member(
        "own",
        "[lints.rust]\nunsafe_code = \"forbid\"\n\n[lints.clippy]\nunwrap-used = \"deny\"\n",
    );
    let full = member(
        "full",
        "[lints.rust]\nunsafe_code = \"allow\"\n\n[lints.clippy]\nunwrap_used = \"warn\"\nexit = \"deny\"\n",
    );
    let (none, all) = (member("none", ""), member("all", INHERITS));
    let dir = project(&[
        ("Cargo.toml", ROOT),
        ("crates/all/Cargo.toml", &all),
        ("crates/all/src/lib.rs", ""),
        ("crates/none/Cargo.toml", &none),
        ("crates/none/src/lib.rs", ""),
        ("crates/own/Cargo.toml", &own),
        ("crates/own/src/lib.rs", ""),
        ("crates/full/Cargo.toml", &full),
        ("crates/full/src/lib.rs", ""),
    ]);
    let (_, records) = check(&dir);
    // Naming a lint at another level is a decision; leaving it out is not.
    assert_eq!(
        reported(&records),
        expected(&[
            (
                "crates/none/Cargo.toml",
                "lints-not-inherited",
                "clippy::exit clippy::unwrap_used unsafe_code"
            ),
            (
                "crates/own/Cargo.toml",
                "lints-not-inherited",
                "clippy::exit"
            ),
        ])
    );
}

#[test]
fn a_nested_clippy_config_must_keep_the_root_bans() {
    let root = "disallowed-methods = [\n  { path = \"std::env::var\", reason = \"use #[allow(x)] here\" },\n  \"std::process::exit\",\n  \"rand::random\",\n]\ndisallowed-types = [\"rand::rngs::ThreadRng\"]\n";
    let nested = "# rand::random is fine here: this crate only makes test data.\ndisallowed-methods = [{ path = \"std::env::var\" }]\n";
    let (a, b, c) = (member("a", ""), member("b", ""), member("c", ""));
    let dir = project(&[
        (
            "Cargo.toml",
            "[workspace]\nresolver = \"3\"\nmembers = [\"crates/*\"]\n",
        ),
        ("clippy.toml", root),
        ("crates/a/Cargo.toml", &a),
        ("crates/a/src/lib.rs", ""),
        ("crates/a/clippy.toml", nested),
        ("crates/b/Cargo.toml", &b),
        ("crates/b/src/lib.rs", ""),
        ("crates/b/.clippy.toml", root),
        ("crates/c/Cargo.toml", &c),
        ("crates/c/src/lib.rs", ""),
    ]);
    let (exit, records) = check(&dir);
    assert_eq!(
        (exit, reported(&records)),
        (
            0,
            expected(&[(
                "crates/a/clippy.toml",
                "clippy-config",
                "rand::rngs::ThreadRng std::process::exit"
            )])
        )
    );
}

#[test]
fn a_project_without_guardrails_has_nothing_to_report() {
    let dir = project(&[(
        "src/lib.rs",
        "#![allow(clippy::unwrap_used, warnings)]\npub fn f() {}\n",
    )]);
    let (_, records) = check(&dir);
    assert!(reported(&records).is_empty());
}
