//! Rules that name functions must also see calls from other crates.

use serde_json::Value;
use std::fs;
use std::process::Command;
use tempfile::TempDir;

const MEMBER: &str = "[package]\nname = \"NAME\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";

const STORAGE: &str = "\
pub mod disk { pub fn commit() -> Result<(), ()> { Ok(()) } }
pub use disk::commit as save;
";

/// Findings for a workspace whose `app` crate calls its `storage` crate.
fn check(app: &str, config: &str) -> Vec<Value> {
    let dir = TempDir::new().expect("temporary directory");
    let write = |path: &str, content: &str| {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("directory");
        fs::write(path, content).expect("file");
    };
    write(
        "Cargo.toml",
        "[workspace]\nresolver = \"3\"\nmembers = [\"app\", \"storage\"]\n",
    );
    let manifest = MEMBER.replace("NAME", "app");
    write(
        "app/Cargo.toml",
        &format!("{manifest}\n[dependencies]\nstorage = {{ path = \"../storage\" }}\n"),
    );
    write("storage/Cargo.toml", &MEMBER.replace("NAME", "storage"));
    write("storage/src/lib.rs", STORAGE);
    write("app/src/lib.rs", app);
    write("deeplint.toml", config);
    let output = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .current_dir(dir.path())
        .args(["check", "--format", "ndjson"])
        .output()
        .expect("run binary");
    let stdout = String::from_utf8(output.stdout).expect("utf8 output");
    let records: Vec<Value> = stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("JSON record"))
        .collect();
    let summary = records.last().expect("summary");
    assert_eq!(summary["status"], "complete", "{stdout}");
    records
}

fn owners(records: &[Value], rule: &str) -> Vec<String> {
    let found = records.iter().filter(|record| record["rule"] == rule);
    let mut owners: Vec<String> = found
        .map(|record| record["evidence"]["owner"].as_str().expect("owner").into())
        .collect();
    owners.sort();
    owners
}

#[test]
fn a_result_dropped_in_another_crate_is_reported() {
    let app = "
use storage::disk;
use storage::disk::commit as store;
use storage::save;
pub fn in_full() { let _ = storage::disk::commit(); }
pub fn renamed() { let _ = store(); }
pub fn through_module() { disk::commit().ok(); }
pub fn reexported() { let _ = save(); }
pub fn assigned() { _ = store(); }
pub fn dropped() { drop(store()); }
pub fn commit() -> Result<(), ()> { Ok(()) }
pub fn own_crate() { let _ = crate::commit(); }
pub fn returned() -> Result<(), ()> { storage::disk::commit() }
pub mod own {
    mod storage { pub mod disk { pub fn commit() -> Result<(), ()> { Ok(()) } } }
    pub fn local_module() { let _ = storage::disk::commit(); }
}
";
    let config = "[[effect_result_policies]]\nname = \"p\"\ncallees = [\"storage::disk::commit\", \"app::commit\"]\n";
    let expected = [
        "app::assigned",
        "app::dropped",
        "app::in_full",
        "app::own_crate",
        "app::reexported",
        "app::renamed",
        "app::through_module",
    ];
    let records = check(app, config);
    assert_eq!(owners(&records, "discarded-effect-result"), expected);
}

#[test]
fn a_call_path_into_another_crate_is_reported() {
    let app = "
pub fn handle() { helper(); }
fn helper() { storage::disk::commit().unwrap_or(()); }
pub fn unrelated() {}
";
    let config = "[[call_path_policies]]\nname = \"p\"\nfrom = [\"app::handle\", \"app::unrelated\"]\nto = [\"storage::disk::commit\"]\n";
    let records = check(app, config);
    assert_eq!(owners(&records, "forbidden-call-path"), ["app::handle"]);
}

#[test]
fn one_function_can_own_a_restricted_use() {
    let app = "
pub fn owner() { storage::disk::commit().unwrap_or(()); }
pub fn other() { storage::disk::commit().unwrap_or(()); }
";
    let config = "[[restricted_uses]]\nname = \"p\"\nuses = [\"storage::disk::commit\"]\nonly_in = [\"app::owner\"]\nreason = \"why\"\n";
    let records = check(app, config);
    assert_eq!(owners(&records, "restricted-use"), ["app::other"]);
    let excepted = format!("{config}exceptions = [{{ in = \"app::other\", reason = \"why\" }}]\n");
    assert!(owners(&check(app, &excepted), "restricted-use").is_empty());
}
