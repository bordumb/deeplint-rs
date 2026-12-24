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

/// `(short owner, restricted entry, number of uses)` for every finding.
fn reported(records: &[Value]) -> BTreeSet<(String, String, usize)> {
    findings(records, "restricted-use")
        .into_iter()
        .map(|f| {
            let evidence = &f["evidence"];
            let text = |key: &str| evidence[key].as_str().expect("text");
            let owner = text("owner").replace("fixture::", "");
            let uses = evidence["uses"].as_array().expect("uses").len();
            (owner, text("restricted").to_string(), uses)
        })
        .collect()
}

fn expected(items: &[(&str, &str, usize)]) -> BTreeSet<(String, String, usize)> {
    items
        .iter()
        .map(|(owner, entry, uses)| (owner.to_string(), entry.to_string(), *uses))
        .collect()
}

const FILES: &str = "[[restricted_uses]]\nname = \"files\"\nuses = [\"std::fs\"]\nonly_in = [\"fixture::storage\"]\nreason = \"Files go through the storage layer\"\n";

#[test]
fn every_spelling_of_a_restricted_module_is_found() {
    let lib = r#"
pub mod storage { pub fn save() { std::fs::write("a", "b").ok(); } pub mod disk { use std::fs; pub fn load() { fs::read("a").ok(); } } }
pub mod storage_view { pub fn full() { std::fs::write("a", "b").ok(); } }
pub mod imported { use std::fs; pub fn two() { fs::read("a").ok(); fs::write("a", "b").ok(); } }
pub mod renamed { use std::{fs as disk}; pub fn one() { disk::read("a").ok(); } }
pub mod by_item { use std::fs::read; pub fn one() { read("a").ok(); } }
pub mod by_name { pub fn one(p: &[&str]) -> usize { p.iter().map(std::fs::read).count() } }
pub mod typed { pub struct Log { pub file: std::fs::File } }
pub mod only_import { use std::fs::File as _; }
pub mod facade { pub use std::fs::File; }
pub mod clean { pub mod fs { pub fn read() {} } pub fn own() { fs::read(); } pub fn text() -> &'static str { "std::fs::read" } }
#[cfg(test)] mod tests { #[test] fn t() { std::fs::read("a").ok(); assert!(true); } }
"#;
    let dir = project(&[("src/lib.rs", lib), ("deeplint.toml", FILES)]);
    let (exit, records) = check(&dir);
    assert_eq!(exit, 1);
    assert_eq!(
        reported(&records),
        expected(&[
            ("storage_view::full", "std::fs", 1),
            ("imported::two", "std::fs", 2),
            ("renamed::one", "std::fs", 1),
            ("by_item::one", "std::fs", 1),
            ("by_name::one", "std::fs", 1),
            ("typed::Log", "std::fs", 1),
            ("only_import", "std::fs", 1),
        ])
    );
    let message = findings(&records, "restricted-use")[0]["message"].to_string();
    assert!(message.contains("Files go through the storage layer"));
}

const STORE: &str = r#"
pub mod store {
    pub trait Writer { fn put(&self); }
    pub struct Disk;
    impl Writer for Disk { fn put(&self) {} }
    impl Disk { pub fn wipe(&self) {} pub fn get(&self) {} pub fn tidy(&self) { self.wipe(); } }
    pub fn trusted() {}
}
pub use store::{Disk, trusted};
pub mod cli {
    use crate::{Disk, store::Writer};
    pub struct App<W> { disk: Disk, writer: W }
    impl<W: Writer> App<W> {
        pub fn through_trait(&self) { self.writer.put(); }
        pub fn through_field(&self) { self.disk.wipe(); }
        pub fn reads(&self) { self.disk.get(); }
    }
    pub fn reexported() { crate::trusted(); }
    pub fn unknown_type(keys: &[Key]) { for key in keys { key.sign_with_rng(1); } }
    pub struct Key;
}
"#;

#[test]
fn methods_traits_and_reexports_are_resolved() {
    let policy = "[[restricted_uses]]\nname = \"store\"\nuses = [\"fixture::store::Writer::put\", \"fixture::Disk::wipe\", \"fixture::store::trusted\", \".sign_with_rng\"]\nmodules = [\"fixture\"]\nreason = \"Call the workflow\"\n";
    let dir = project(&[("src/lib.rs", STORE), ("deeplint.toml", policy)]);
    let (exit, records) = check(&dir);
    assert_eq!(exit, 1);
    // `tidy` is next to the definition of `wipe`, so it may use it.
    assert_eq!(
        reported(&records),
        expected(&[
            (
                "cli::App<W>::through_trait",
                "fixture::store::Writer::put",
                1
            ),
            ("cli::App<W>::through_field", "fixture::Disk::wipe", 1),
            ("cli::reexported", "fixture::store::trusted", 1),
            ("cli::unknown_type", ".sign_with_rng", 1),
        ])
    );
}

#[test]
fn a_policy_can_be_scoped_and_have_exceptions_with_reasons() {
    let lib = "pub mod sdk { pub mod hooks { pub fn install() { std::fs::write(\"a\", \"b\").ok(); } } pub fn save() { std::fs::write(\"a\", \"b\").ok(); } pub fn load() { std::fs::read(\"a\").ok(); } }\npub mod app { pub fn run() { std::fs::read(\"a\").ok(); } }\n";
    let policy = "[[restricted_uses]]\nname = \"files\"\nuses = [\"std::fs\"]\nmodules = [\"fixture::sdk\"]\nreason = \"Use a port\"\nexceptions = [{ in = \"fixture::sdk::hooks\", reason = \"git needs a real file\" }, { in = \"fixture::sdk::load\", reason = \"bootstrap\" }]\n";
    let dir = project(&[("src/lib.rs", lib), ("deeplint.toml", policy)]);
    let (_, records) = check(&dir);
    assert_eq!(reported(&records), expected(&[("sdk::save", "std::fs", 1)]));
}

#[test]
fn a_policy_that_cannot_work_is_a_configuration_problem() {
    let lib = "pub mod sdk { pub fn save() {} }\n";
    let entry = |rest: &str| format!("[[restricted_uses]]\nname = \"files\"\n{rest}\n");
    let cases = [
        (
            "invalid-policy",
            "uses = [\"std::fs\"]\nmodules = [\"fixture::sdk\"]\nreason = \" \"",
        ),
        ("invalid-policy", "uses = [\"std::fs\"]\nreason = \"why\""),
        (
            "invalid-policy",
            "uses = []\nmodules = [\"fixture::sdk\"]\nreason = \"why\"",
        ),
        (
            "invalid-policy",
            "uses = [\"std::fs\"]\nmodules = [\"fixture::sdk\"]\nreason = \"why\"\nexceptions = [{ in = \"fixture::sdk::save\", reason = \"\" }]",
        ),
        (
            "unknown-module",
            "uses = [\"std::fs\"]\nmodules = [\"fixture::skd\"]\nreason = \"why\"",
        ),
        (
            "unknown-module",
            "uses = [\"std::fs\"]\nmodules = [\"fixture::sdk\"]\nreason = \"why\"\nexceptions = [{ in = \"fixture::sdk::svae\", reason = \"why\" }]",
        ),
        (
            "unknown-restricted-use",
            "uses = [\"fixture::sdk::svae\"]\nmodules = [\"fixture\"]\nreason = \"why\"",
        ),
    ];
    for (code, rest) in cases {
        let dir = project(&[("src/lib.rs", lib), ("deeplint.toml", &entry(rest))]);
        let (exit, records) = check(&dir);
        let codes: Vec<_> = records.iter().filter_map(|r| r["code"].as_str()).collect();
        assert_eq!((exit, codes), (2, vec![code]), "{rest}");
    }
}

#[test]
fn an_approved_facade_may_pass_restricted_types_on() {
    let lib = r#"
pub mod core { pub mod keys { pub struct Key; impl Key { pub fn sign(&self) {} } pub fn load() -> Key { Key } } pub use keys::Key; }
pub mod sdk { pub mod keys { pub use crate::core::keys::*; pub use crate::core::keys::load as open; } pub fn key() -> crate::core::Key { crate::core::keys::load() } }
pub mod cli {
    use crate::sdk::keys::{Key, open};
    pub struct App { key: Key }
    impl App { pub fn ok(&self) { open(); self.key.sign(); crate::sdk::key().sign(); } }
    pub fn bypass() { crate::core::keys::load(); }
    pub fn short_path(_: crate::core::Key) {}
}
"#;
    let policy = "[[restricted_uses]]\nname = \"layers\"\nuses = [\"fixture::core\"]\nmodules = [\"fixture::cli\"]\nreason = \"Go through the SDK\"\n";
    let dir = project(&[("src/lib.rs", lib), ("deeplint.toml", policy)]);
    let (_, records) = check(&dir);
    assert_eq!(
        reported(&records),
        expected(&[
            ("cli::bypass", "fixture::core", 1),
            ("cli::short_path", "fixture::core", 1),
        ])
    );
}

#[test]
fn crates_built_only_as_a_c_library_are_scanned() {
    for kind in ["cdylib", "staticlib"] {
        let manifest = format!(
            "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\n[lib]\ncrate-type = [\"{kind}\"]\n"
        );
        let dir = project(&[
            ("Cargo.toml", &manifest),
            (
                "src/lib.rs",
                "pub fn save() { std::fs::read(\"a\").ok(); }\n",
            ),
            (
                "deeplint.toml",
                "[[restricted_uses]]\nname = \"files\"\nuses = [\"std::fs\"]\nmodules = [\"fixture\"]\nreason = \"why\"\n",
            ),
        ]);
        let (_, records) = check(&dir);
        assert_eq!(reported(&records), expected(&[("save", "std::fs", 1)]));
    }
}
