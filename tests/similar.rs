//! Installed-binary contracts for `similar`, which ranks existing functions
//! that a change may have rebuilt.
use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const LIB: &str = r#"
pub mod paths;
/// Turn a title into a lowercase slug joined with dashes.
pub fn slug_from_title(title: &str) -> String {
    title
        .split_whitespace()
        .map(|word| word.to_lowercase())
        .collect::<Vec<_>>()
        .join("-")
}
pub fn total(prices: &[u64], rate: u64) -> u64 {
    let sum: u64 = prices.iter().copied().sum();
    sum.saturating_mul(rate).checked_div(100).unwrap_or(sum)
}
"#;

const PATHS: &str = r#"
/// Find the workspace root by walking parent directories.
pub fn workspace_root(start: &std::path::Path) -> Option<std::path::PathBuf> {
    start.ancestors().find(|dir| dir.join("Cargo.lock").is_file()).map(|dir| dir.to_path_buf())
}
"#;

/// Does the job of `slug_from_title` under another name.
const REBUILT: &str = r#"
/// Make a dashed lowercase slug for a heading.
pub fn heading_anchor(heading: &str) -> String {
    let words: Vec<String> = heading.split_whitespace().map(str::to_lowercase).collect();
    words.join("-")
}
"#;

fn git(root: &Path, args: &[&str]) {
    let done = Command::new("git")
        .current_dir(root)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "init.defaultBranch=main",
        ])
        .args(args)
        .output()
        .unwrap();
    assert!(
        done.status.success(),
        "{}",
        String::from_utf8_lossy(&done.stderr)
    );
}

fn repository() -> TempDir {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-q"]);
    // The developer's own ignore file must not decide what these tests see.
    git(dir.path(), &["config", "core.excludesFile", "/dev/null"]);
    write(&dir, "src/lib.rs", LIB);
    write(&dir, "src/paths.rs", PATHS);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "base"]);
    dir
}

fn write(dir: &TempDir, path: &str, text: &str) {
    let path = dir.path().join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn similar(root: &Path, base: &str) -> (i32, Vec<Value>) {
    let out = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .current_dir(root)
        .args(["similar", "--base", base, "--format", "ndjson"])
        .output()
        .unwrap();
    let records = String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    (out.status.code().unwrap(), records)
}

fn candidates(records: &[Value]) -> Vec<&Value> {
    records
        .iter()
        .filter(|r| r["type"] == "candidate")
        .collect()
}

fn summary(records: &[Value]) -> &Value {
    let last = records.last().unwrap();
    assert_eq!(last["type"], "similar-summary");
    last
}

#[test]
fn an_untracked_rebuild_ranks_the_existing_function_first() {
    let dir = repository();
    write(&dir, "src/anchors.rs", REBUILT);
    let (exit, records) = similar(dir.path(), "HEAD");
    assert_eq!(exit, 0);
    let found = candidates(&records);
    assert_eq!(found[0]["rank"], 1);
    assert_eq!(found[0]["function"]["name"], "heading_anchor");
    assert_eq!(found[0]["function"]["path"], "src/anchors.rs");
    assert_eq!(found[0]["function"]["status"], "new");
    assert_eq!(found[0]["candidate"]["name"], "slug_from_title");
    assert_eq!(found[0]["candidate"]["path"], "src/lib.rs");
    assert_eq!(found[0]["candidate"]["line"], 4);
    assert_eq!(found[0]["candidate"]["origin"], "preexisting");
    let calls = found[0]["shared"]["calls"].as_array().unwrap();
    assert!(calls.contains(&"split_whitespace".into()));
    assert!(found[0].get("score").is_none());
    assert_eq!(summary(&records)["status"], "complete");
    assert_eq!(summary(&records)["functions_reviewed"], 1);
    assert!(!dir.path().join("Cargo.toml").exists());
}

#[test]
fn a_committed_branch_is_measured_from_the_merge_base() {
    let dir = repository();
    git(dir.path(), &["checkout", "-qb", "feature"]);
    write(&dir, "src/anchors.rs", REBUILT);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "feature"]);
    git(dir.path(), &["checkout", "-q", "main"]);
    write(
        &dir,
        "src/later.rs",
        &REBUILT.replace("heading_anchor", "on_main"),
    );
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "main moves on"]);
    git(dir.path(), &["checkout", "-q", "feature"]);
    let (exit, records) = similar(dir.path(), "main");
    assert_eq!(exit, 0);
    assert!(
        candidates(&records)
            .iter()
            .all(|r| r["function"]["name"] == "heading_anchor")
    );
    assert_eq!(summary(&records)["functions_reviewed"], 1);
}

#[test]
fn moves_and_small_edits_are_not_new_but_copies_and_rewrites_are() {
    let dir = repository();
    // Moved: gone from one file, unchanged in another.
    fs::remove_file(dir.path().join("src/paths.rs")).unwrap();
    write(&dir, "src/roots.rs", PATHS);
    // Small edit, plus a reformat.
    write(
        &dir,
        "src/lib.rs",
        &LIB.replace("checked_div(100)", "checked_div(1000)"),
    );
    let (exit, records) = similar(dir.path(), "HEAD");
    assert_eq!(exit, 0);
    assert_eq!(summary(&records)["functions_reviewed"], 0);
    assert_eq!(summary(&records)["functions_moved"], 1);
    assert!(candidates(&records).is_empty());

    // A copy leaves its original in place, so it is not a move.
    let copied = repository();
    write(&copied, "src/roots.rs", PATHS);
    let (_, records) = similar(copied.path(), "HEAD");
    assert_eq!(summary(&records)["functions_moved"], 0);
    assert_eq!(candidates(&records)[0]["candidate"]["path"], "src/paths.rs");

    let rewritten = repository();
    let body = REBUILT.split_once("{\n").unwrap().1;
    write(
        &rewritten,
        "src/paths.rs",
        &format!("pub fn workspace_root(heading: &str) -> String {{\n{body}"),
    );
    let (_, records) = similar(rewritten.path(), "HEAD");
    let first = candidates(&records)[0];
    assert_eq!(first["function"]["status"], "rewritten");
    assert_eq!(first["candidate"]["name"], "slug_from_title");
}

#[test]
fn callees_trait_siblings_and_tests_are_not_suggested() {
    let dir = repository();
    write(
        &dir,
        "src/more.rs",
        r#"
pub fn page_slug(title: &str) -> String { let s = crate::slug_from_title(title); s.to_lowercase().split_whitespace().collect::<Vec<_>>().join("-") }
pub trait Slug { fn slug(&self) -> String; }
pub struct A(String);
pub struct B(String);
impl Slug for A { fn slug(&self) -> String { self.0.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>().join("-") } }
impl Slug for B { fn slug(&self) -> String { self.0.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>().join("-") } }
#[cfg(test)]
mod tests {
    fn helper_slug(title: &str) -> String { title.split_whitespace().map(str::to_lowercase).collect::<Vec<_>>().join("-") }
    #[test]
    fn slugs() { assert_eq!(helper_slug("A b"), "a-b"); }
}
#[cfg(test)]
mod checks;
"#,
    );
    write(
        &dir,
        "src/more/checks.rs",
        &REBUILT.replace("heading_anchor", "in_test_file"),
    );
    let (exit, records) = similar(dir.path(), "HEAD");
    assert_eq!(exit, 0);
    for record in candidates(&records) {
        let new = record["function"]["name"].as_str().unwrap();
        let old = record["candidate"]["name"].as_str().unwrap();
        assert!(!(new == "page_slug" && old == "slug_from_title"));
        assert!(!(new.ends_with("slug") && new.contains("::") && old.contains("::slug")));
        for name in [new, old] {
            assert!(!name.contains("helper_slug") && !name.contains("in_test_file"));
        }
    }
    assert_eq!(summary(&records)["functions_reviewed"], 3);
}

#[test]
fn a_file_that_does_not_parse_makes_the_report_partial_not_new() {
    let dir = repository();
    write(&dir, "src/lib.rs", "pub fn broken( {");
    let (exit, records) = similar(dir.path(), "HEAD");
    assert_eq!(exit, 2);
    assert!(candidates(&records).is_empty());
    let diagnostic = records.iter().find(|r| r["type"] == "diagnostic").unwrap();
    assert_eq!(diagnostic["path"], "src/lib.rs");
    assert_eq!(summary(&records)["status"], "partial");

    // Broken in the base: its functions cannot be called new.
    let fixed = repository();
    write(&fixed, "src/lib.rs", "pub fn broken( {");
    git(fixed.path(), &["add", "."]);
    git(fixed.path(), &["commit", "-qm", "broken"]);
    write(&fixed, "src/lib.rs", LIB);
    let (exit, records) = similar(fixed.path(), "HEAD");
    assert_eq!(exit, 2);
    assert_eq!(summary(&records)["functions_reviewed"], 0);
}

#[test]
fn an_unusable_base_or_directory_is_reported_plainly() {
    let dir = repository();
    for base in ["no-such-ref", "--all"] {
        let out = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
            .current_dir(dir.path())
            .args(["similar", &format!("--base={base}"), "--format", "ndjson"])
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(2));
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(text.contains(base), "{text}");
        assert!(text.contains("\"status\":\"partial\""));
    }
    let plain = TempDir::new().unwrap();
    let (exit, records) = similar(plain.path(), "HEAD");
    assert_eq!(exit, 2);
    assert_eq!(records[0]["code"], "git");
}

#[test]
fn text_output_names_both_functions_and_asks_a_question() {
    let dir = repository();
    write(&dir, "src/anchors.rs", REBUILT);
    let out = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .current_dir(dir.path())
        .args(["similar", "--base", "HEAD"])
        .output()
        .unwrap();
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(
        text.contains("src/anchors.rs:3 heading_anchor (new)"),
        "{text}"
    );
    assert!(text.contains("1. src/lib.rs:4 slug_from_title"), "{text}");
    assert!(text.contains("shares calls"), "{text}");
}

#[test]
fn functions_added_together_are_paired_once_and_only_across_files() {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-q"]);
    git(dir.path(), &["commit", "-q", "--allow-empty", "-m", "base"]);
    let twice = format!(
        "{REBUILT}{}",
        REBUILT.replace("heading_anchor", "neighbour")
    );
    write(&dir, "src/a.rs", &twice);
    write(
        &dir,
        "src/b.rs",
        &REBUILT.replace("heading_anchor", "elsewhere"),
    );
    let (exit, records) = similar(dir.path(), "HEAD");
    assert_eq!(exit, 0);
    let found = candidates(&records);
    assert_eq!(found.len(), 2);
    for record in found {
        assert_eq!(record["function"]["name"], "elsewhere");
        assert_eq!(record["candidate"]["path"], "src/a.rs");
        assert_eq!(record["candidate"]["origin"], "same-change");
    }
}

#[test]
fn running_it_does_not_touch_the_repository() {
    let dir = repository();
    git(dir.path(), &["config", "core.fsmonitor", "true"]);
    // Same content, new timestamp: an ordinary `git diff` would refresh the index.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    write(&dir, "src/lib.rs", LIB);
    let index = dir.path().join(".git/index");
    let before = fs::read(&index).unwrap();
    let (exit, _) = similar(dir.path(), "HEAD");
    assert_eq!(exit, 0);
    assert_eq!(fs::read(&index).unwrap(), before);
    assert!(!dir.path().join(".git/fsmonitor--daemon").exists());
}

#[test]
fn deep_expressions_do_not_abort_the_run() {
    let dir = repository();
    let deep = vec!["1"; 5000].join("+");
    write(
        &dir,
        "src/deep.rs",
        &format!("pub fn deep() -> u64 {{ {deep} }}"),
    );
    write(&dir, "src/anchors.rs", REBUILT);
    let (exit, records) = similar(dir.path(), "HEAD");
    assert_eq!(exit, 0);
    assert_eq!(summary(&records)["functions_reviewed"], 2);
}

#[test]
fn a_move_with_a_light_edit_is_still_a_move() {
    let dir = repository();
    fs::remove_file(dir.path().join("src/paths.rs")).unwrap();
    write(
        &dir,
        "src/roots.rs",
        &PATHS.replace("Cargo.lock", "Cargo.toml"),
    );
    let (_, records) = similar(dir.path(), "HEAD");
    assert_eq!(summary(&records)["functions_reviewed"], 0);
    assert_eq!(summary(&records)["functions_moved"], 1);
}

#[test]
fn nested_helpers_with_one_name_keep_their_own_identity() {
    let nested = r#"
pub struct F;
impl F {
    pub fn a(&self, v: &[u8]) -> usize { fn helper(v: &[u8]) -> usize { v.iter().filter(|b| **b > 9).count() } helper(v) }
    pub fn b(&self, v: &str) -> String { fn helper(v: &str) -> String { v.trim().replace("a", "b").to_uppercase() } helper(v) }
}
"#;
    let dir = repository();
    write(&dir, "src/f.rs", nested);
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "f"]);
    write(&dir, "src/f.rs", &format!("// note\n{nested}"));
    let (_, records) = similar(dir.path(), "HEAD");
    assert_eq!(summary(&records)["functions_reviewed"], 0);
}

#[test]
fn every_kind_of_test_file_is_left_out_but_src_target_is_not() {
    let dir = repository();
    write(&dir, "src/inner.rs", &format!("#![cfg(test)]\n{REBUILT}"));
    write(&dir, "src/up.rs", "#[cfg(test)]\nmod support;\n");
    write(&dir, "src/up/support.rs", "mod deep;\n");
    write(&dir, "src/up/support/deep.rs", REBUILT);
    write(
        &dir,
        "src/bin/x.rs",
        "#[cfg(test)]\nmod cases;\nfn main() {}\n",
    );
    write(&dir, "src/bin/cases.rs", REBUILT);
    write(&dir, "tests/it.rs", REBUILT);
    let (exit, records) = similar(dir.path(), "HEAD");
    assert_eq!(exit, 0);
    assert_eq!(summary(&records)["functions_reviewed"], 0);
    write(&dir, "src/target/mod.rs", REBUILT);
    let (_, records) = similar(dir.path(), "HEAD");
    assert_eq!(summary(&records)["functions_reviewed"], 1);
}

#[test]
fn a_shared_method_name_is_not_a_call_but_a_call_in_a_macro_is() {
    let dir = repository();
    write(
        &dir,
        "src/slug.rs",
        "pub struct Slug(String);\nimpl Slug { pub fn parse(raw: &str) -> Vec<u32> { raw.trim().split('-').filter_map(|n| n.parse().ok()).collect() } }\n",
    );
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-qm", "slug"]);
    write(
        &dir,
        "src/more.rs",
        "pub fn dashed(raw: &str) -> Vec<u32> { raw.trim().split('-').filter_map(|n| n.parse().ok()).collect() }\npub fn slug_label(title: &str) -> String { format!(\"title slug: {}\", crate::slug_from_title(title)) }\n",
    );
    let (_, records) = similar(dir.path(), "HEAD");
    let found = candidates(&records);
    assert!(
        found.iter().any(|r| {
            r["function"]["name"] == "dashed" && r["candidate"]["name"] == "Slug::parse"
        })
    );
    assert!(!found.iter().any(|r| {
        r["function"]["name"] == "slug_label" && r["candidate"]["name"] == "slug_from_title"
    }));
}

#[cfg(unix)]
#[test]
fn links_and_unrelated_file_names_are_ignored() {
    use std::os::unix::fs::symlink;
    let dir = repository();
    symlink("lib.rs", dir.path().join("src/alias.rs")).unwrap();
    symlink(".", dir.path().join("src/loop.rs")).unwrap();
    let (exit, records) = similar(dir.path(), "HEAD");
    assert_eq!(exit, 0);
    assert_eq!(summary(&records)["functions_reviewed"], 0);
}
