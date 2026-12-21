use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

fn project(source: &str, config: &str) -> TempDir {
    let dir = TempDir::new().expect("temporary project");
    fs::create_dir_all(dir.path().join("src")).expect("source directory");
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[features]\nextra = []\nalpha = []\nbeta = []\n",
    )
    .expect("manifest");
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
fn allowlist_policies_enforce_layered_crates_and_modules() {
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.path().join("crates/core/src")).unwrap();
    fs::create_dir_all(dir.path().join("crates/types/src")).unwrap();
    fs::create_dir_all(dir.path().join("crates/http/src")).unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/core\", \"crates/types\", \"crates/http\"]\nresolver = \"3\"\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("crates/types/Cargo.toml"),
        "[package]\nname = \"types\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("crates/types/src/lib.rs"),
        "pub struct Id;\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("crates/http/Cargo.toml"),
        "[package]\nname = \"http\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("crates/http/src/lib.rs"),
        "pub struct Client;\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("crates/core/Cargo.toml"),
        "[package]\nname = \"core\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[dependencies]\ntypes = { path = \"../types\" }\nhttp = { path = \"../http\" }\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("crates/core/src/lib.rs"),
        "mod types { pub struct Item; }\nmod adapter { pub fn send() {} }\nmod domain {\n    use crate::types::Item;\n    use crate::adapter::send;\n    pub fn run(_: Item) { send(); }\n}\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("deeplint.toml"),
        "[[crate_policies]]\nname = \"core allowlist\"\npackages = [\"core\"]\nallowed = [\"types\"]\n\n[[module_policies]]\nname = \"domain allowlist\"\nmodules = [\"core::domain\"]\nallowed = [\"core::types\"]\n",
    )
    .unwrap();
    let (exit, records) = run(dir.path());
    assert_eq!(exit, 1);
    let crate_hits = findings(&records, "forbidden-crate-dependency");
    assert_eq!(crate_hits.len(), 1);
    assert_eq!(crate_hits[0]["evidence"]["dependency"], "http");
    assert_eq!(crate_hits[0]["evidence"]["mode"], "allowed");
    let mod_hits = findings(&records, "forbidden-module-use");
    assert_eq!(mod_hits.len(), 1);
    assert_eq!(mod_hits[0]["evidence"]["to_module"], "core::adapter");
    assert_eq!(mod_hits[0]["evidence"]["mode"], "allowed");
}

#[test]
fn transitive_crate_policy_reports_shortest_chain() {
    let dir = TempDir::new().unwrap();
    for name in ["core", "helper", "reqwest_stub", "clean"] {
        fs::create_dir_all(dir.path().join(format!("crates/{name}/src"))).unwrap();
        fs::write(
            dir.path().join(format!("crates/{name}/src/lib.rs")),
            "pub fn ok() {}\n",
        )
        .unwrap();
    }
    fs::write(
        dir.path().join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/core\", \"crates/helper\", \"crates/reqwest_stub\", \"crates/clean\"]\nresolver = \"3\"\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("crates/reqwest_stub/Cargo.toml"),
        "[package]\nname = \"reqwest_stub\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("crates/helper/Cargo.toml"),
        "[package]\nname = \"helper\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[dependencies]\nreqwest_stub = { path = \"../reqwest_stub\" }\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("crates/core/Cargo.toml"),
        "[package]\nname = \"core\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[dependencies]\nhelper = { path = \"../helper\" }\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("crates/clean/Cargo.toml"),
        "[package]\nname = \"clean\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("deeplint.toml"),
        "[[transitive_crate_policies]]\nname = \"no transitive http\"\npackages = [\"core\", \"clean\"]\nforbidden = [\"reqwest_stub\"]\n",
    )
    .unwrap();
    let (exit, records) = run(dir.path());
    assert_eq!(exit, 1);
    let hits = findings(&records, "forbidden-transitive-crate-dependency");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["evidence"]["package"], "core");
    assert_eq!(hits[0]["evidence"]["dependency"], "reqwest_stub");
    assert_eq!(hits[0]["evidence"]["depth"], 2);
    assert_eq!(
        hits[0]["evidence"]["chain"],
        serde_json::json!(["core", "helper", "reqwest_stub"])
    );
}

#[test]
fn module_coupling_hub_flags_only_high_fan_in_and_fan_out() {
    let fixture = project(
        r#"
mod leaf { pub struct L; }
mod p1 { use crate::hub::H; use crate::leaf::L; pub struct P1(pub H, pub L); }
mod p2 { use crate::hub::H; use crate::leaf::L; pub struct P2(pub H, pub L); }
mod p3 { use crate::hub::H; use crate::leaf::L; pub struct P3(pub H, pub L); }
mod p4 { use crate::hub::H; use crate::leaf::L; pub struct P4(pub H, pub L); }
mod o1 { pub struct O1; }
mod o2 { pub struct O2; }
mod o3 { pub struct O3; }
mod o4 { pub struct O4; }
mod hub {
    use crate::o1::O1;
    use crate::o2::O2;
    use crate::o3::O3;
    use crate::o4::O4;
    pub struct H(pub O1, pub O2, pub O3, pub O4);
}
"#,
        "",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    let hits = findings(&records, "module-coupling-hub");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["evidence"]["owner"], "fixture::hub");
    assert_eq!(hits[0]["evidence"]["fan_in"], 4);
    assert_eq!(hits[0]["evidence"]["fan_out"], 4);
}

#[test]
fn boundary_type_leakage_flags_public_signatures_and_fields() {
    let fixture = project(
        r#"
mod adapter { pub struct WireError; pub struct WireRow; }
mod domain {
    use crate::adapter::{WireError, WireRow};
    pub struct Model {
        pub leaked: WireRow,
        pub clean: u32,
    }
    pub fn execute(_: u32) -> Result<(), WireError> { Ok(()) }
    fn private_helper(_: WireError) {}
}
"#,
        "[[type_boundary_policies]]\nname = \"keep adapter types out of domain\"\nmodules = [\"fixture::domain\"]\nforbidden = [\"fixture::adapter\"]\n",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 1);
    let hits = findings(&records, "boundary-type-leakage");
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().any(|h| h["evidence"]["position"] == "field"));
    assert!(hits.iter().any(|h| h["evidence"]["position"] == "return"));
}

#[test]
fn ambient_global_state_flags_library_and_exempts_allowed_modules() {
    let fixture = project(
        r#"
pub mod service {
    use std::sync::{LazyLock, Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<String>> = OnceLock::new();
    static IMMUTABLE_CACHE: LazyLock<String> = LazyLock::new(String::new);
    pub fn read_env() -> Option<String> {
        let _ = (&CACHE, &IMMUTABLE_CACHE);
        std::env::var("TOKEN").ok()
    }
}
pub mod bootstrap {
    pub fn init() -> Option<String> {
        std::env::var("TOKEN").ok()
    }
}
"#,
        "[review]\nambient_allowed_modules = [\"fixture::bootstrap\"]\n",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    let hits = findings(&records, "ambient-global-state");
    assert_eq!(hits.len(), 2);
    assert!(
        hits.iter()
            .all(|h| h["evidence"]["module"] == "fixture::service")
    );
}

#[test]
fn invariant_bypass_pub_fields_flags_validated_struct_only() {
    let fixture = project(
        r#"
pub struct Email {
    pub raw: String,
}
impl Email {
    pub fn parse(raw: String) -> Result<Self, &'static str> {
        if raw.contains('@') { Ok(Self { raw }) } else { Err("bad") }
    }
}
pub struct SafeEmail {
    pub(crate) raw: String,
}
impl SafeEmail {
    pub fn parse(raw: String) -> Result<Self, &'static str> {
        if raw.contains('@') { Ok(Self { raw }) } else { Err("bad") }
    }
}
pub struct PlainDto {
    pub name: String,
}
"#,
        "",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    let hits = findings(&records, "invariant-bypass-pub-fields");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0]["evidence"]["owner"], "fixture::Email");
    assert_eq!(
        hits[0]["evidence"]["pub_fields"],
        serde_json::json!(["raw"])
    );
}

#[test]
fn visibility_wildcard_and_facade_hygiene_rules() {
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.path().join("src")).unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("src/main.rs"),
        "pub fn leaked_in_bin() {}\nfn main() { leaked_in_bin(); }\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("src/lib.rs"),
        r#"
pub mod storage {
    pub mod sqlite { pub struct Row; }
    pub use sqlite::Row;
    mod internal_peer {
        use super::sqlite::Row;
        pub fn ok(_: Row) {}
    }
}
pub mod api {
    pub use crate::storage::*;
    use crate::storage::Row as GoodRow;
    use crate::storage::sqlite::Row as BadRow;
    pub fn use_both(_: GoodRow, _: BadRow) {}
}
pub mod prelude {
    pub use crate::storage::*;
}
"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("deeplint.toml"),
        "[[facade_policies]]\nname = \"use storage facade\"\nfacade = \"app::storage\"\n",
    )
    .unwrap();
    let (exit, records) = run(dir.path());
    assert_eq!(exit, 1);
    let overbroad = findings(&records, "overbroad-pub-visibility");
    assert_eq!(overbroad.len(), 1);
    assert_eq!(overbroad[0]["evidence"]["owner"], "app::leaked_in_bin");
    let wildcards = findings(&records, "wildcard-reexport");
    assert_eq!(wildcards.len(), 1);
    assert_eq!(wildcards[0]["evidence"]["from_module"], "app::api");
    let facade = findings(&records, "facade-boundary-bypass");
    assert_eq!(facade.len(), 1);
    assert_eq!(facade[0]["evidence"]["from_module"], "app::api");
    assert_eq!(facade[0]["evidence"]["to_module"], "app::storage::sqlite");
}

#[test]
fn non_additive_features_and_workspace_drift() {
    let fixture = project(
        r#"
#[cfg(not(feature = "extra"))]
pub fn fallback() {}
#[cfg(all(feature = "alpha", feature = "beta"))]
compile_error!("mutually exclusive");
#[cfg(feature = "undeclared_flag")]
pub fn ghost() {}
#[cfg(feature = "extra")]
pub fn additive() {}
"#,
        "",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    let non_add = findings(&records, "non-additive-feature");
    assert_eq!(non_add.len(), 2);
    assert!(
        non_add
            .iter()
            .any(|h| h["evidence"]["kind"] == "negated-feature")
    );
    assert!(
        non_add
            .iter()
            .any(|h| h["evidence"]["kind"] == "mutually-exclusive-features")
    );
    let drift = findings(&records, "workspace-dependency-drift");
    assert_eq!(drift.len(), 1);
    assert_eq!(drift[0]["evidence"]["kind"], "undeclared-feature");
    assert_eq!(drift[0]["evidence"]["feature"], "undeclared_flag");
}

#[test]
fn workspace_manifest_dependency_drift_detects_bypass_and_conflict() {
    let dir = TempDir::new().unwrap();
    for name in ["alpha", "beta", "shared"] {
        fs::create_dir_all(dir.path().join(format!("crates/{name}/src"))).unwrap();
        fs::write(
            dir.path().join(format!("crates/{name}/src/lib.rs")),
            "pub fn ok() {}\n",
        )
        .unwrap();
    }
    fs::write(
        dir.path().join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/alpha\", \"crates/beta\", \"crates/shared\"]\nresolver = \"3\"\n[workspace.dependencies]\nshared = { path = \"crates/shared\" }\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("crates/shared/Cargo.toml"),
        "[package]\nname = \"shared\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("crates/alpha/Cargo.toml"),
        "[package]\nname = \"alpha\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[dependencies]\nshared = { workspace = true }\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("crates/beta/Cargo.toml"),
        "[package]\nname = \"beta\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[dependencies]\nshared = { path = \"../shared\", default-features = false }\n",
    )
    .unwrap();
    let (exit, records) = run(dir.path());
    assert_eq!(exit, 0);
    let drift = findings(&records, "workspace-dependency-drift");
    assert!(drift.iter().any(
        |h| h["evidence"]["kind"] == "bypasses-workspace-dependencies"
            && h["evidence"]["package"] == "beta"
    ));
    assert!(
        drift
            .iter()
            .any(|h| h["evidence"]["kind"] == "default-features-drift")
    );
}

#[test]
fn opaque_errors_panic_surface_and_discarded_effects() {
    let fixture = project(
        r#"
pub mod storage {
    pub fn commit() -> Result<(), &'static str> { Ok(()) }
}
pub fn bad_anyhow() -> anyhow::Result<()> { Ok(()) }
pub fn bad_boxed() -> Result<(), Box<dyn std::error::Error>> { Ok(()) }
pub fn panicky(x: Option<u8>) -> u8 { x.unwrap() }
pub fn drops_commit() {
    let _ = crate::storage::commit();
    crate::storage::commit().ok();
}
pub fn handles_commit() -> Result<(), &'static str> {
    crate::storage::commit()
}
"#,
        "[[effect_result_policies]]\nname = \"keep commit results\"\ncallees = [\"fixture::storage::commit\"]\n",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    let opaque = findings(&records, "opaque-library-error");
    assert_eq!(opaque.len(), 2);
    let panics = findings(&records, "library-panic-surface");
    assert_eq!(panics.len(), 1);
    assert_eq!(panics[0]["evidence"]["owner"], "fixture::panicky");
    let discarded = findings(&records, "discarded-effect-result");
    assert_eq!(discarded.len(), 2);
    assert!(
        discarded
            .iter()
            .all(|h| h["evidence"]["owner"] == "fixture::drops_commit")
    );
}

#[test]
fn unsafe_containment_checks_module_and_safety_comment() {
    let fixture = project(
        r#"
pub mod ffi {
    pub fn safe_wrapped(p: *const u8) -> u8 {
        // SAFETY: caller guarantees valid pointer
        unsafe { *p }
    }
    pub fn missing_comment(p: *const u8) -> u8 {
        unsafe { *p }
    }
}
pub mod domain {
    pub fn disallowed(p: *const u8) -> u8 {
        // SAFETY: even with comment, wrong module
        unsafe { *p }
    }
}
"#,
        "[review]\nunsafe_allowed_modules = [\"fixture::ffi\"]\n",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    let hits = findings(&records, "unsafe-outside-allowed-modules");
    assert_eq!(hits.len(), 2);
    assert!(hits.iter().any(
        |h| h["evidence"]["owner"] == "fixture::ffi::missing_comment"
            && h["evidence"]["has_safety_comment"] == false
            && h["evidence"]["outside_allowed_modules"] == false
    ));
    assert!(
        hits.iter()
            .any(|h| h["evidence"]["owner"] == "fixture::domain::disallowed"
                && h["evidence"]["has_safety_comment"] == true
                && h["evidence"]["outside_allowed_modules"] == true)
    );
}

#[test]
fn blocking_in_async_and_forbidden_call_path() {
    let fixture = project(
        r#"
fn spawn_blocking<F: FnOnce()>(f: F) { f(); }
pub mod io {
    pub fn read_disk() {}
}
pub mod api {
    pub async fn bad_async() {
        let _ = std::fs::read_to_string("a.txt");
    }
    pub async fn ok_offloaded() {
        crate::spawn_blocking(|| {
            let _ = std::fs::read_to_string("a.txt");
        });
    }
    pub fn sync_ok() {
        let _ = std::fs::read_to_string("a.txt");
    }
    pub fn handler() {
        helper();
    }
    fn helper() {
        crate::io::read_disk();
    }
    pub fn pure_handler() {}
}
"#,
        "[[call_path_policies]]\nname = \"no disk in api\"\nfrom = [\"fixture::api::handler\", \"fixture::api::pure_handler\"]\nto = [\"fixture::io::read_disk\"]\nreason = \"keep api non-blocking\"\n",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    let blocking = findings(&records, "blocking-in-async");
    assert_eq!(blocking.len(), 1);
    assert_eq!(blocking[0]["evidence"]["owner"], "fixture::api::bad_async");
    let call_path = findings(&records, "forbidden-call-path");
    assert_eq!(call_path.len(), 1);
    assert_eq!(call_path[0]["evidence"]["owner"], "fixture::api::handler");
    assert_eq!(
        call_path[0]["evidence"]["call_path"],
        serde_json::json!([
            "fixture::api::handler",
            "fixture::api::helper",
            "fixture::io::read_disk"
        ])
    );
}

#[test]
fn kitchen_sink_trait_flags_oversized_trait_only() {
    let fixture = project(
        "pub trait Huge { fn m1(&self); fn m2(&self); fn m3(&self); fn m4(&self); fn m5(&self); fn m6(&self); fn m7(&self); fn m8(&self); fn m9(&self); fn m10(&self); }\npub trait Small { fn m1(&self); fn m2(&self) {} }\n",
        "",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    let traits = findings(&records, "kitchen-sink-trait");
    assert_eq!(traits.len(), 1);
    assert_eq!(traits[0]["evidence"]["owner"], "fixture::Huge");
    assert_eq!(traits[0]["evidence"]["required_methods"], 10);
}

#[test]
fn test_isolation_hazards_flagged_in_cfg_test() {
    let fixture = project(
        r#"
#[cfg(test)]
mod tests {
    static mut GLOBAL: u32 = 0;
    #[test]
    #[ignore]
    fn bad_test() {
        unsafe { std::env::set_var("K", "V"); }
        let _ = "/tmp/shared.txt";
        let _ = unsafe { GLOBAL };
    }
    #[test]
    #[ignore = "requires external service"]
    fn documented_ignore() {}
}
"#,
        "",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    let hazards = findings(&records, "test-isolation-hazard");
    assert_eq!(hazards.len(), 4);
    assert!(
        hazards
            .iter()
            .any(|h| h["evidence"]["hazard_kind"] == "unexplained-ignore")
    );
    assert!(
        hazards
            .iter()
            .any(|h| h["evidence"]["hazard_kind"] == "env-mutation")
    );
    assert!(
        hazards
            .iter()
            .any(|h| h["evidence"]["hazard_kind"] == "hardcoded-tmp-path")
    );
    assert!(
        hazards
            .iter()
            .any(|h| h["evidence"]["hazard_kind"] == "shared-mutable-static")
    );
}

#[test]
fn explain_supports_every_new_rule() {
    for rule in [
        "forbidden-transitive-crate-dependency",
        "module-coupling-hub",
        "boundary-type-leakage",
        "ambient-global-state",
        "invariant-bypass-pub-fields",
        "overbroad-pub-visibility",
        "wildcard-reexport",
        "facade-boundary-bypass",
        "non-additive-feature",
        "workspace-dependency-drift",
        "opaque-library-error",
        "library-panic-surface",
        "discarded-effect-result",
        "unsafe-outside-allowed-modules",
        "blocking-in-async",
        "forbidden-call-path",
        "kitchen-sink-trait",
        "test-isolation-hazard",
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
            .args(["explain", rule])
            .output()
            .expect("explain rule");
        assert_eq!(output.status.code(), Some(0), "explain failed for {rule}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert!(stdout.contains(rule));
    }
}

fn write_ndjson_report(dir: &Path, name: &str) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .current_dir(dir)
        .args(["check", "--format", "ndjson"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let path = dir.join(name);
    fs::write(&path, &out.stdout).unwrap();
    path.to_string_lossy().to_string()
}

#[test]
fn end_to_end_check_and_compare_across_checkouts_is_stable() {
    let dir_a = project(
        "mod b { pub fn leaf() {} }\nmod a { use crate::b::leaf; pub async fn run() { leaf(); let _ = std::fs::read_to_string(\"x\"); let _ = std::fs::read_to_string(\"y\"); } }\n",
        "",
    );
    let dir_b = project(
        "mod b { pub fn leaf() {} }\nmod c { pub fn extra() {} }\nmod a { use crate::b::leaf; use crate::c::extra; pub async fn run() { leaf(); extra(); let _ = std::fs::read_to_string(\"x\"); let _ = std::fs::read_to_string(\"y\"); // SAFETY: a\n unsafe { let _ = 1; } // SAFETY: b\n unsafe { let _ = 2; } } }\n",
        "",
    );
    let report_a = write_ndjson_report(dir_a.path(), "a.ndjson");
    let report_b = write_ndjson_report(dir_b.path(), "b.ndjson");
    let cmp = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .args(["compare", &report_a, &report_b, "--format", "ndjson"])
        .output()
        .unwrap();
    assert_eq!(cmp.status.code(), Some(0));
    let records: Vec<Value> = String::from_utf8(cmp.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let structure = records
        .iter()
        .find(|r| r["type"] == "comparison-structure")
        .unwrap();
    assert_eq!(structure["removed_module_edges"], serde_json::json!([]));
    assert_eq!(structure["added_module_edges"].as_array().unwrap().len(), 1);
    assert_eq!(structure["base_unsafe_sites"], 0);
    assert_eq!(structure["candidate_unsafe_sites"], 2);
}

#[test]
fn review_edge_cases_opaque_blocking_internal_facade_and_integration_test() {
    let dir = project(
        r#"
use anyhow::Result;
pub struct MyError;
pub fn imported_anyhow() -> Result<()> { Ok(()) }
pub fn safe_display_box() -> std::result::Result<Box<dyn std::fmt::Display>, MyError> { Err(MyError) }
pub mod internal { pub fn secret() {} }
pub mod sub {
    pub fn handle_async_block() {
        let _ = async { let _ = std::fs::read_to_string("a"); };
    }
    pub async fn method_spawn_ok(h: Dummy) {
        h.spawn_blocking(|| { let _ = std::fs::read_to_string("a"); });
    }
    pub struct Dummy;
    impl Dummy { pub fn spawn_blocking<F: FnOnce()>(&self, f: F) { f(); } }
    pub struct Coord { pub x: i32 }
    impl Coord { pub fn checked_add(&self, dx: i32) -> Option<Self> { Some(Self { x: self.x + dx }) } }
}
"#,
        "[review]\ninternal_modules = [\"fixture::internal\"]\n",
    );
    fs::create_dir_all(dir.path().join("tests")).unwrap();
    fs::write(
        dir.path().join("tests/it.rs"),
        "#[test]\nfn mutates_cwd() { let _ = std::env::set_current_dir(\"/tmp\"); }\n",
    )
    .unwrap();
    let (exit, records) = run(dir.path());
    assert_eq!(exit, 0);
    let opaque = findings(&records, "opaque-library-error");
    assert_eq!(opaque.len(), 1);
    assert_eq!(opaque[0]["evidence"]["owner"], "fixture::imported_anyhow");
    let overbroad = findings(&records, "overbroad-pub-visibility");
    assert_eq!(overbroad.len(), 1);
    assert_eq!(
        overbroad[0]["evidence"]["owner"],
        "fixture::internal::secret"
    );
    let blocking = findings(&records, "blocking-in-async");
    assert_eq!(blocking.len(), 1);
    assert_eq!(
        blocking[0]["evidence"]["owner"],
        "fixture::sub::handle_async_block"
    );
    assert!(findings(&records, "invariant-bypass-pub-fields").is_empty());
    let hazards = findings(&records, "test-isolation-hazard");
    assert!(
        hazards
            .iter()
            .any(|h| h["evidence"]["hazard_kind"] == "cwd-mutation")
    );
}

#[test]
fn field_test_regressions_reexport_loop_kleene_cfg_and_safety_docs() {
    let fixture = project(
        r#"
mod serve { pub fn serve() {} }
pub use self::serve::serve;
#[cfg(any(feature = "extra", unknown_build_cfg))]
#[cfg_attr(docsrs, doc(cfg(feature = "extra")))]
pub fn kleene_ok() {}
#[cfg(not(feature = "std"))]
pub fn nostd_ok() {}
#[cfg(not(feature = "extra"))]
macro_rules! noop_log { ($($t:tt)*) => {}; }
/// # Safety
/// Caller upholds invariants.
pub unsafe fn doc_safety_ok() {}
pub fn multi_line_safety_ok(p: *const u8) -> u8 {
    // Safety:
    // line 1
    // line 2
    // line 3
    // line 4
    // line 5
    unsafe { *p }
}
pub mod sealed { pub trait Sealed {} }
pub trait Ext: sealed::Sealed {
    fn m1(&self); fn m2(&self); fn m3(&self); fn m4(&self); fn m5(&self);
    fn m6(&self); fn m7(&self); fn m8(&self); fn m9(&self); fn m10(&self);
}
mod private_mod {
    pub struct Hidden { pub field: u8 }
    impl Hidden { pub fn parse(v: u8) -> Result<Self, ()> { Ok(Self { field: v }) } }
}
pub struct Owner;
impl Owner {
    pub fn finish(self) { self.finish_inner(); }
    fn finish_inner(&self) {}
}
"#,
        "[analysis]\nfeatures = [\"extra\"]\n",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    assert!(findings(&records, "unsafe-outside-allowed-modules").is_empty());
    assert!(findings(&records, "non-additive-feature").is_empty());
    assert!(findings(&records, "kitchen-sink-trait").is_empty());
    assert!(findings(&records, "invariant-bypass-pub-fields").is_empty());
    assert!(findings(&records, "pass-through-wrapper").is_empty());
    assert_eq!(records.last().unwrap()["diagnostics"], 0);
}

#[test]
fn cfg_if_and_local_cfg_wrapper_macros_discover_modules() {
    let fixture = project(
        r#"
macro_rules! if_native {
    ($($item:item)*) => {$(
        #[cfg(not(target_arch = "wasm32"))]
        $item
    )*}
}
macro_rules! if_wasm {
    ($($item:item)*) => {$(
        #[cfg(target_arch = "wasm32")]
        $item
    )*}
}
if_native! {
    pub mod active_mod {
        pub fn panicky(x: Option<u8>) -> u8 { x.unwrap() }
    }
}
if_wasm! {
    pub mod inactive_mod {
        pub fn skipped(x: Option<u8>) -> u8 { x.unwrap() }
    }
}
cfg_if::cfg_if! {
    if #[cfg(target_arch = "wasm32")] {
        pub fn wasm_branch(x: Option<u8>) -> u8 { x.unwrap() }
    } else {
        pub fn native_branch(x: Option<u8>) -> u8 { x.unwrap() }
    }
}
"#,
        "",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    let panics = findings(&records, "library-panic-surface");
    assert_eq!(panics.len(), 2);
    assert!(
        panics
            .iter()
            .any(|h| h["evidence"]["owner"] == "fixture::active_mod::panicky")
    );
    assert!(
        panics
            .iter()
            .any(|h| h["evidence"]["owner"] == "fixture::native_branch")
    );
    assert_eq!(records.last().unwrap()["diagnostics"], 0);
}

#[test]
fn flat_super_glob_resolves_referenced_types_and_ambient_calls() {
    let fixture = project(
        r#"
use std::env;
pub(crate) use self::types::Token;
mod types {
    pub struct Token;
}
mod worker {
    use super::*;
    pub fn process(_: Token) -> Option<String> {
        env::var("SECRET").ok()
    }
}
mod unused_glob {
    use super::*;
    pub fn pure_fn() -> u8 { 1 }
}
"#,
        "",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    let edges = records.last().unwrap()["structure"]["module_edges"]
        .as_array()
        .unwrap();
    assert!(edges.iter().any(|e| {
        e.as_str()
            .unwrap()
            .contains("fixture::worker->fixture::types")
    }));
    assert!(
        !edges
            .iter()
            .any(|e| e.as_str().unwrap().contains("fixture::unused_glob->"))
    );
    let ambient = findings(&records, "ambient-global-state");
    assert_eq!(ambient.len(), 1);
    assert_eq!(ambient[0]["evidence"]["owner"], "fixture::worker::process");
}

#[test]
fn crate_root_reexports_and_private_submodules_do_not_trigger_cycles() {
    let fixture = project(
        r#"
pub use crate::error::ErrType;
pub struct Shared;
mod error {
    use crate::Shared;
    pub struct ErrType(pub Shared);
}
mod api {
    use self::private::Sealed;
    pub trait Api: Sealed {}
    mod private {
        use super::Api;
        pub trait Sealed {}
        pub fn _use_api<T: Api>() {}
    }
}
"#,
        "",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    assert!(findings(&records, "module-use-cycle").is_empty());
}

#[test]
fn index_trait_impls_are_exempt_from_library_panic_surface() {
    let fixture = project(
        r#"
use std::ops::{Index, IndexMut};
pub struct Table(Vec<u8>);
impl Index<usize> for Table {
    type Output = u8;
    fn index(&self, idx: usize) -> &Self::Output {
        self.0.get(idx).expect("index out of bounds")
    }
}
impl IndexMut<usize> for Table {
    fn index_mut(&mut self, idx: usize) -> &mut Self::Output {
        self.0.get_mut(idx).expect("index out of bounds")
    }
}
impl Table {
    pub fn first(&self) -> u8 { *self.0.first().unwrap() }
}
"#,
        "",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 0);
    let panics = findings(&records, "library-panic-surface");
    assert_eq!(panics.len(), 1);
    assert_eq!(panics[0]["evidence"]["owner"], "fixture::Table::first");
}

#[test]
fn inactive_cfg_mod_files_are_not_reported_as_unassigned_source() {
    let dir = project(
        "#[cfg(target_os = \"windows\")]\nmod win_only;\npub fn ok() {}\n",
        "",
    );
    fs::write(dir.path().join("src/win_only.rs"), "pub fn win() {}\n").unwrap();
    fs::write(dir.path().join("src/orphan.rs"), "pub fn orphan() {}\n").unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .current_dir(dir.path())
        .args([
            "check",
            "--format",
            "ndjson",
            "--target",
            "x86_64-unknown-linux-gnu",
            "src/lib.rs",
            "src/win_only.rs",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(0));
    let out_orphan = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .current_dir(dir.path())
        .args(["check", "--format", "ndjson", "src/lib.rs", "src/orphan.rs"])
        .output()
        .unwrap();
    assert_eq!(out_orphan.status.code(), Some(2));
    let recs: Vec<Value> = String::from_utf8(out_orphan.stdout)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert!(recs.iter().any(|r| r["code"] == "unassigned-source"));
}

#[test]
fn repetitive_macro_unavailable_diagnostics_are_grouped_per_file_and_macro() {
    let fixture = project(
        "macro_rules! gen { () => {}; }\ngen!();\ngen!();\ngen!();\n",
        "",
    );
    let (exit, records) = run(fixture.path());
    assert_eq!(exit, 2);
    let diags: Vec<&Value> = records
        .iter()
        .filter(|r| r["type"] == "diagnostic" && r["code"] == "macro-unavailable")
        .collect();
    assert_eq!(diags.len(), 1);
    assert_eq!(diags[0]["line"], 2);
    assert!(
        diags[0]["message"]
            .as_str()
            .unwrap()
            .contains("gen! (3 occurrences)")
    );
}
