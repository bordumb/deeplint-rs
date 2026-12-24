use serde_json::Value;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const BOOLEAN_STATE_FIXTURE: &str = r#"
use std::sync::atomic::{AtomicBool, Ordering};

pub struct Connection {
    is_connected: bool,
    is_authenticated: bool,
    is_closing: bool,
    session_token: Option<String>,
}

impl Connection {
    pub fn authenticate(&mut self, token: String) {
        self.is_connected = true;
        self.is_authenticated = true;
        self.session_token = Some(token);
    }
    pub fn begin_close(&mut self) {
        self.is_closing = true;
    }
}

pub struct AtomicLifecycle {
    started: AtomicBool,
    draining: AtomicBool,
    stopped: AtomicBool,
}

impl AtomicLifecycle {
    pub fn drain(&self) {
        self.started.store(true, Ordering::SeqCst);
        self.draining.fetch_or(true, Ordering::SeqCst);
    }
}

pub struct ValueTransition {
    queued: bool,
    running: bool,
    finished: bool,
}

impl ValueTransition {
    pub fn start(self) -> Self {
        Self { queued: false, running: true, ..self }
    }
}

pub struct ImmutableSnapshot {
    pub is_connected: bool,
    pub is_authenticated: bool,
    pub is_closing: bool,
}

pub struct TwoFlagPair {
    is_connected: bool,
    is_closing: bool,
}

impl TwoFlagPair {
    pub fn flip(&mut self) {
        self.is_connected = true;
        self.is_closing = false;
    }
}

pub struct SingleMutableFlag {
    ready: bool,
    archived: bool,
    pinned: bool,
}

impl SingleMutableFlag {
    pub fn mark_ready(&mut self) {
        self.ready = true;
    }
}

pub struct ClientBuilder {
    tls: bool,
    retry: bool,
    compression: bool,
}

impl ClientBuilder {
    pub fn enable_all(&mut self) {
        self.tls = true;
        self.retry = true;
        self.compression = true;
    }
}
"#;

const WILDCARD_DOMAIN_LIB: &str = r#"
pub mod policy {
    pub enum Decision {
        Allow,
        Observe,
        Throttle,
        Deny,
    }

    #[non_exhaustive]
    pub enum WireVersion {
        V1,
        V2,
        V3,
        V4,
    }

    pub enum PolicyError {
        Expired,
        Revoked,
        Malformed,
        UnknownSuite,
    }
}
pub use policy::Decision;
"#;

const WILDCARD_APP_LIB: &str = r#"
use domain::Decision;
use domain::policy::{PolicyError, WireVersion};

pub enum LocalStage {
    Queued,
    Running,
    Paused,
    Done,
}

impl LocalStage {
    pub fn step_weight(&self) -> u8 {
        match self {
            Self::Queued => 1,
            Self::Running => 2,
            _ => 0,
        }
    }
}

pub fn is_permitted(d: Decision) -> bool {
    match d {
        Decision::Allow => true,
        Decision::Observe => true,
        other => {
            let _ = other;
            false
        }
    }
}

pub fn exhaustive(s: LocalStage) -> u8 {
    match s {
        LocalStage::Queued => 1,
        LocalStage::Running => 2,
        LocalStage::Paused => 3,
        LocalStage::Done => 4,
    }
}

pub fn single_variant(s: LocalStage) -> bool {
    match s {
        LocalStage::Running => true,
        _ => false,
    }
}

pub fn macro_predicate(s: LocalStage) -> bool {
    matches!(s, LocalStage::Queued | LocalStage::Running)
}

pub fn exempt_matches(
    v: WireVersion,
    err: PolicyError,
    io_kind: std::io::ErrorKind,
    opt: Option<LocalStage>,
) -> u8 {
    let a = match v {
        WireVersion::V1 => 1,
        WireVersion::V2 => 2,
        _ => 0,
    };
    let b = match err {
        PolicyError::Expired => 1,
        PolicyError::Revoked => 2,
        _ => 0,
    };
    let c = match io_kind {
        std::io::ErrorKind::NotFound => 1,
        std::io::ErrorKind::PermissionDenied => 2,
        _ => 0,
    };
    let d = match opt {
        Some(LocalStage::Queued) => 1,
        Some(LocalStage::Running) => 2,
        _ => 0,
    };
    a + b + c + d
}
"#;

const WEAK_TEST_FIXTURE: &str = r#"
pub fn parse_port(input: &str) -> Result<u16, &'static str> {
    if input.is_empty() {
        return Err("empty");
    }
    input.parse::<u16>().map_err(|_| "invalid-number")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf_verifier(actual: u16, expected: u16) {
        assert_eq!(actual, expected);
    }

    fn run_verified_case(raw: &str, expected: u16) {
        let port = parse_port(raw).unwrap();
        leaf_verifier(port, expected);
    }

    fn trial_helper(raw: &str) -> Result<(), &'static str> {
        let p = parse_port(raw)?;
        if p == 0 {
            return Err("zero-port");
        }
        Ok(())
    }

    struct Rig;
    impl Rig {
        fn reject(&self, raw: &str) {
            assert_eq!(parse_port(raw), Err("empty"));
        }
    }

    #[test]
    fn delegates_to_fixture_impl_method() {
        let rig = Rig;
        rig.reject("");
    }

    #[test]
    fn hollow_unwrap_smoke() {
        let port = parse_port("8080").unwrap();
        let _ = port + 1;
    }

    #[test]
    fn opaque_error_check() {
        assert!(parse_port("").is_err());
        let res = parse_port("abc");
        assert!(res.is_err());
    }

    #[test]
    fn tautological_checks() {
        let items = vec![80u16, 443u16];
        assert_eq!(items.len(), items.len());
        assert!(items.len() >= 0);
    }

    #[test]
    fn delegates_to_helper_chain() {
        run_verified_case("443", 443);
    }

    #[test]
    fn delegates_to_result_trial() {
        trial_helper("8080").unwrap();
    }

    #[test]
    #[should_panic]
    fn panics_on_bad_input() {
        let _ = parse_port("").unwrap();
    }

    #[test]
    fn result_signature_test() -> Result<(), &'static str> {
        let _ = parse_port("80")?;
        Ok(())
    }

    #[test]
    fn inspects_error_reason() {
        let res = parse_port("");
        assert!(res.is_err());
        assert_eq!(res.unwrap_err(), "empty");
    }

    #[test]
    fn test_partial_eq_reflexivity() {
        let port = 8080u16;
        assert_eq!(port, port);
    }
}
"#;

const MICRO_HELPER_FIXTURE: &str = r#"
pub mod ingress {
    pub fn sanitize_header_tag(raw_tag: &str, max_len: usize) -> Option<String> {
        let trimmed = raw_tag.trim();
        if trimmed.is_empty() || trimmed.len() > max_len {
            return None;
        }
        let normalized = trimmed.to_ascii_lowercase();
        Some(normalized)
    }

    pub fn sanitize_local_copy(input: &str, limit: usize) -> Option<String> {
        let clean = input.trim();
        if clean.is_empty() || clean.len() > limit {
            return None;
        }
        let lower = clean.to_ascii_lowercase();
        Some(lower)
    }

    pub struct TagA(String);
    impl TagA {
        pub fn from_raw(raw: &str, max_len: usize) -> Option<Self> {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.len() > max_len {
                return None;
            }
            let normalized = trimmed.to_ascii_lowercase();
            Some(Self(normalized))
        }
    }
}

pub mod egress {
    pub fn normalize_audit_label(value: &str, bound: usize) -> Option<String> {
        let stripped = value.trim();
        if stripped.is_empty() || stripped.len() > bound {
            return None;
        }
        let canonical = stripped.to_ascii_lowercase();
        Some(canonical)
    }

    pub fn uppercase_audit_label(value: &str, bound: usize) -> Option<String> {
        let stripped = value.trim();
        if stripped.is_empty() || stripped.len() > bound {
            return None;
        }
        let canonical = stripped.to_ascii_uppercase();
        Some(canonical)
    }

    pub struct TagB(String);
    impl TagB {
        pub fn from_raw(raw: &str, max_len: usize) -> Option<Self> {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.len() > max_len {
                return None;
            }
            let normalized = trimmed.to_ascii_lowercase();
            Some(Self(normalized))
        }
    }
}
"#;

fn project(source: &str, config: &str) -> TempDir {
    let dir = TempDir::new().expect("temporary project");
    fs::create_dir_all(dir.path().join("src")).expect("source directory");
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .expect("manifest");
    fs::write(dir.path().join("src/lib.rs"), source).expect("source");
    fs::write(dir.path().join("deeplint.toml"), config).expect("configuration");
    dir
}

fn run_raw(root: &Path, args: &[&str]) -> (i32, String) {
    let output = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .current_dir(root)
        .args(args)
        .output()
        .expect("run binary");
    (
        output.status.code().expect("exit status"),
        String::from_utf8(output.stdout).expect("utf8 output"),
    )
}

fn run(root: &Path) -> (i32, Vec<Value>) {
    let (code, stdout) = run_raw(root, &["check", "--format", "ndjson"]);
    let records = stdout
        .lines()
        .map(|line| serde_json::from_str(line).expect("JSON record"))
        .collect();
    (code, records)
}

fn findings<'a>(records: &'a [Value], rule: &str) -> Vec<&'a Value> {
    records
        .iter()
        .filter(|r| r["type"] == "finding" && r["rule"] == rule)
        .collect()
}

fn setup_wildcard_workspace() -> TempDir {
    let dir = TempDir::new().unwrap();
    fs::create_dir_all(dir.path().join("crates/domain/src")).unwrap();
    fs::create_dir_all(dir.path().join("crates/app/src")).unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/domain\", \"crates/app\"]\nresolver = \"3\"\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("crates/domain/Cargo.toml"),
        "[package]\nname = \"domain\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("crates/domain/src/lib.rs"),
        WILDCARD_DOMAIN_LIB,
    )
    .unwrap();
    fs::write(
        dir.path().join("crates/app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[dependencies]\ndomain = { path = \"../domain\" }\n",
    )
    .unwrap();
    fs::write(dir.path().join("crates/app/src/lib.rs"), WILDCARD_APP_LIB).unwrap();
    fs::write(dir.path().join("deeplint.toml"), "").unwrap();
    dir
}

#[test]
fn explain_supports_all_four_anti_slop_rules() {
    let dir = project("pub fn ok() {}\n", "");
    for rule in [
        "boolean-state-machine",
        "wildcard-internal-enum-match",
        "weak-test-assertion",
        "micro-helper-duplication",
    ] {
        let (code, stdout) = run_raw(dir.path(), &["explain", rule]);
        assert_eq!(code, 0, "explain failed for {rule}");
        assert!(stdout.contains(rule), "explain output missing {rule}");
    }
}

#[test]
fn boolean_state_machine_flags_mutated_flag_bags_and_ignores_dtos_or_immutable() {
    let dir = project(BOOLEAN_STATE_FIXTURE, "");
    let (exit, records) = run(dir.path());
    assert_eq!(exit, 0);
    let hits = findings(&records, "boolean-state-machine");
    let owners: Vec<&str> = hits
        .iter()
        .map(|h| h["evidence"]["owner"].as_str().unwrap())
        .collect();
    assert_eq!(
        owners,
        vec![
            "fixture::Connection",
            "fixture::AtomicLifecycle",
            "fixture::ValueTransition",
        ]
    );
    assert_eq!(
        hits[0]["evidence"]["mutated_fields"],
        serde_json::json!(["is_connected", "is_authenticated", "is_closing"])
    );
    assert_eq!(
        hits[0]["evidence"]["option_fields"],
        serde_json::json!(["session_token"])
    );
    assert_eq!(
        hits[1]["evidence"]["mutated_fields"],
        serde_json::json!(["started", "draining"])
    );
}

#[test]
fn boolean_state_machine_respects_review_thresholds() {
    let dir_high = project(
        BOOLEAN_STATE_FIXTURE,
        "[review]\nboolean_state_fields = 4\n",
    );
    let (exit_high, records_high) = run(dir_high.path());
    assert_eq!(exit_high, 0);
    assert!(findings(&records_high, "boolean-state-machine").is_empty());

    let dir_zero = project(
        BOOLEAN_STATE_FIXTURE,
        "[review]\nboolean_state_fields = 0\n",
    );
    let (exit_zero, records_zero) = run(dir_zero.path());
    assert_eq!(exit_zero, 2);
    assert!(
        records_zero
            .iter()
            .any(|r| r["type"] == "diagnostic" && r["code"] == "invalid-review-threshold")
    );
}

#[test]
fn wildcard_internal_enum_match_flags_partial_catchalls_and_ignores_counterexamples() {
    let dir = setup_wildcard_workspace();
    let (exit, records) = run(dir.path());
    assert_eq!(exit, 0);
    let hits = findings(&records, "wildcard-internal-enum-match");
    assert_eq!(hits.len(), 2, "unexpected findings: {hits:?}");

    assert_eq!(hits[0]["evidence"]["owner"], "app::LocalStage::step_weight");
    assert_eq!(hits[0]["evidence"]["resolved_type"], "app::LocalStage");
    assert_eq!(
        hits[0]["evidence"]["matched_variants"],
        serde_json::json!(["Queued", "Running"])
    );
    assert_eq!(
        hits[0]["evidence"]["omitted_variants"],
        serde_json::json!(["Paused", "Done"])
    );

    assert_eq!(hits[1]["evidence"]["owner"], "app::is_permitted");
    assert_eq!(
        hits[1]["evidence"]["resolved_type"],
        "domain::policy::Decision"
    );
    assert_eq!(
        hits[1]["evidence"]["omitted_variants"],
        serde_json::json!(["Throttle", "Deny"])
    );
}

#[test]
fn weak_test_assertion_detects_hollow_opaque_and_tautological_tests() {
    let dir = project(WEAK_TEST_FIXTURE, "");
    fs::create_dir_all(dir.path().join("tests")).unwrap();
    fs::write(
        dir.path().join("tests/integration.rs"),
        "#[test]\nfn integration_hollow_test() {\n    let v = \"42\".parse::<u32>().unwrap();\n    let _ = v * 2;\n}\n#[test]\nfn integration_valid_test() {\n    assert_eq!(\"42\".parse::<u32>().unwrap(), 42);\n}\n",
    )
    .unwrap();

    let (exit, records) = run(dir.path());
    assert_eq!(exit, 0);
    let hits = findings(&records, "weak-test-assertion");
    let triples: Vec<(&str, &str, &str)> = hits
        .iter()
        .map(|h| {
            (
                h["evidence"]["owner"].as_str().unwrap(),
                h["evidence"]["kind"].as_str().unwrap(),
                h["evidence"]["detail"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        triples,
        vec![
            (
                "fixture::tests::hollow_unwrap_smoke",
                "no-assertion",
                "fn hollow_unwrap_smoke"
            ),
            (
                "fixture::tests::opaque_error_check",
                "opaque-error-assertion",
                "parse_port(\"\").is_err()"
            ),
            (
                "fixture::tests::opaque_error_check",
                "opaque-error-assertion",
                "res.is_err()"
            ),
            (
                "fixture::tests::tautological_checks",
                "tautological-assertion",
                "assert_eq!(items.len(), items.len())"
            ),
            (
                "fixture::tests::tautological_checks",
                "tautological-assertion",
                "assert!(items.len()>=0)"
            ),
            (
                "integration::integration_hollow_test",
                "no-assertion",
                "fn integration_hollow_test"
            ),
        ]
    );
}

const HELPER_LIB: &str = r#"
#[cfg(test)]
mod testutil;
pub mod engine;
pub mod sibling;

pub struct Meter(pub u32);
impl Meter {
    pub fn run(&self) -> u32 {
        assert!(self.0 < 100, "production invariant");
        self.0
    }
}
"#;

const HELPER_TESTUTIL: &str = r#"
pub(crate) struct Tester { expected: u32 }
impl Tester {
    pub(crate) fn new() -> Tester { Tester { expected: 0 } }
    pub(crate) fn expected(mut self, value: u32) -> Self { self.expected = value; self }
    pub(crate) fn run(&self) { self.compare(4); }
    fn compare(&self, got: u32) { assert_eq!(self.expected, got); }
}

pub(crate) struct Recorder;
impl Recorder {
    pub(crate) fn new() -> Recorder { Recorder }
    pub(crate) fn run(&self) { println!("recorded"); }
}

pub(crate) fn tester() -> Tester { Tester::new() }
pub(crate) fn compare_all(got: u32) { assert_eq!(got, 4); }
pub(crate) fn print_all(got: u32) { println!("{got}"); }
"#;

const HELPER_SIBLING: &str = r#"
use super::*;
#[cfg(test)]
mod tests {
    use super::*;
    fn inspect(got: u32) { assert_eq!(got, 4); }
    #[test]
    fn local_helper() { inspect(4); }
}
"#;

const HELPER_ENGINE: &str = r#"
use super::*;
#[cfg(test)]
mod tests {
    use crate::{Meter, testutil::{self, Recorder, Tester as Case}};

    fn local_wrapper() { Case::new().run(); }
    fn inspect(got: u32) { println!("{got}"); }

    #[test]
    fn nested_helper() {
        fn case(got: u32) { assert_eq!(got, 4); }
        case(4);
    }
    #[test]
    fn hollow_uncalled_nested_helper() {
        fn case(got: u32) { assert_eq!(got, 4); }
        println!("skipped");
    }
    #[test]
    fn hollow_name_shared_with_sibling_module() { inspect(4); }

    #[test]
    fn chained_helper() { Case::new().expected(4).run(); }
    #[test]
    fn bound_helper() { let case = Case::new(); case.run(); }
    #[test]
    fn module_qualified_helper() { testutil::compare_all(4); }
    #[test]
    fn factory_helper() { testutil::tester().expected(4).run(); }
    #[test]
    fn wrapped_helper() { local_wrapper(); }
    #[test]
    fn function_scoped_import() { use crate::testutil::compare_all as same; same(4); }

    #[test]
    fn hollow_same_method_name() { Recorder::new().run(); }
    #[test]
    fn hollow_print_helper() { testutil::print_all(4); }
    #[test]
    fn hollow_production_assert() { Meter(3).run(); }

    mod nested {
        use super::*;
        #[test]
        fn inherited_import() { Case::new().run(); }
        #[test]
        fn hollow_inherited_import() { Recorder::new().run(); }
    }
}
"#;

#[test]
fn weak_test_assertion_follows_helpers_into_other_test_modules() {
    let dir = project(HELPER_LIB, "");
    fs::write(dir.path().join("src/testutil.rs"), HELPER_TESTUTIL).unwrap();
    fs::write(dir.path().join("src/engine.rs"), HELPER_ENGINE).unwrap();
    fs::write(dir.path().join("src/sibling.rs"), HELPER_SIBLING).unwrap();
    fs::create_dir_all(dir.path().join("tests/common")).unwrap();
    fs::write(
        dir.path().join("tests/common/mod.rs"),
        "mod rig;\npub use rig::Rig;\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("tests/common/rig.rs"),
        "pub struct Rig;\nimpl Rig {\n    pub fn holds(&self) { assert!(std::env::args().count() > 0); }\n    pub fn touch(&self) {}\n}\n",
    )
    .unwrap();
    fs::write(
        dir.path().join("tests/integration.rs"),
        "mod common;\nuse common::*;\n#[test]\nfn reexported_helper() { Rig.holds(); }\n#[test]\nfn hollow_reexported() { Rig.touch(); }\n",
    )
    .unwrap();

    let (exit, records) = run(dir.path());
    assert_eq!(exit, 0);
    let owners: Vec<&str> = findings(&records, "weak-test-assertion")
        .iter()
        .map(|h| h["evidence"]["owner"].as_str().unwrap())
        .collect();
    assert_eq!(
        owners,
        vec![
            "fixture::engine::tests::hollow_uncalled_nested_helper",
            "fixture::engine::tests::hollow_name_shared_with_sibling_module",
            "fixture::engine::tests::hollow_same_method_name",
            "fixture::engine::tests::hollow_print_helper",
            "fixture::engine::tests::hollow_production_assert",
            "fixture::engine::tests::nested::hollow_inherited_import",
            "integration::hollow_reexported",
        ]
    );
}

#[test]
fn micro_helper_duplication_catches_cross_module_clones_and_honors_exemptions() {
    let dir = project(MICRO_HELPER_FIXTURE, "");
    let (exit, records) = run(dir.path());
    assert_eq!(exit, 0);
    let hits = findings(&records, "micro-helper-duplication");
    assert_eq!(hits.len(), 2, "unexpected micro-helper hits: {hits:?}");
    // One of the five is a `return` inside an `if`.
    assert_eq!(hits[0]["evidence"]["statement_count"], 5);
    assert!(hits[0]["evidence"]["token_count"].as_u64().unwrap() >= 24);

    fs::write(
        dir.path().join("deeplint.toml"),
        "[rules]\nmicro-helper-duplication = \"error\"\n[review]\nindependent_similarity_pairs = [\n  [\"fixture::ingress::sanitize_header_tag\", \"fixture::egress::normalize_audit_label\"],\n  [\"fixture::ingress::sanitize_local_copy\", \"fixture::egress::normalize_audit_label\"]\n]\n",
    )
    .unwrap();
    let (exempt_exit, exempt_records) = run(dir.path());
    assert_eq!(exempt_exit, 0);
    assert!(findings(&exempt_records, "micro-helper-duplication").is_empty());
}

#[test]
fn compare_pairs_all_four_new_rules_across_line_shifts_without_duplicate_identities() {
    let combined = format!(
        "{BOOLEAN_STATE_FIXTURE}\n{WEAK_TEST_FIXTURE}\n{MICRO_HELPER_FIXTURE}\npub enum Stage {{ A, B, C, D }}\npub fn stage_num(s: Stage) -> u8 {{ match s {{ Stage::A => 1, Stage::B => 2, _ => 0 }} }}\n"
    );
    let dir = project(&combined, "");
    let (_, base_ndjson) = run_raw(dir.path(), &["check", "--format", "ndjson"]);
    let base_report = dir.path().join("base.ndjson");
    let cand_report = dir.path().join("cand.ndjson");
    fs::write(&base_report, &base_ndjson).unwrap();

    let shifted = format!("// comment 1\n// comment 2\n{combined}");
    fs::write(dir.path().join("src/lib.rs"), shifted).unwrap();
    let (_, cand_ndjson) = run_raw(dir.path(), &["check", "--format", "ndjson"]);
    fs::write(&cand_report, &cand_ndjson).unwrap();

    let (cmp_exit, cmp_stdout) = run_raw(
        dir.path(),
        &[
            "compare",
            base_report.to_str().unwrap(),
            cand_report.to_str().unwrap(),
            "--format",
            "ndjson",
        ],
    );
    assert_eq!(cmp_exit, 0, "compare failed: {cmp_stdout}");
    let cmp_records: Vec<Value> = cmp_stdout
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let summary = cmp_records
        .iter()
        .find(|r| r["type"] == "comparison-summary")
        .expect("comparison-summary");
    assert_eq!(summary["persistent"], 11);
    assert_eq!(summary["added"], 0);
    assert_eq!(summary["removed"], 0);
}

const INDIRECT_ASSERT_LIB: &str = r##"
pub fn parse(s: &str) -> Result<u8, std::num::ParseIntError> { s.parse() }
#[cfg(test)]
mod testutil;
#[cfg(test)]
fn run_ui(dir: &str) {
    fn go(dir: &str) { trybuild::TestCases::new().compile_fail(dir); }
    go(dir);
}
#[cfg(test)]
fn hollow_run(dir: &str) { println!("{dir}"); }
#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Rig;
    macro_rules! parses_to { ($s:expr, $n:expr) => { assert_eq!(parse($s).unwrap(), $n); }; }
    macro_rules! forwards { ($s:expr) => { parses_to!($s, 1); }; }
    macro_rules! prints { ($s:expr) => { println!("{:?}", parse($s)); }; }
    fn needs_send<T: Send>() {}
    fn unbounded<T>() {}
    fn through_macro(s: &str) { forwards!(s); }

    #[test]
    fn error_is_unwrapped() { parse("x").unwrap_err(); }
    #[test]
    fn debug_assert_method() { Rig.debug_assert(); }
    #[test]
    fn ui_runner() { let t = trybuild::TestCases::new(); t.compile_fail("ui/*.rs"); }
    #[test]
    fn helper_beside_production_code() { crate::run_ui("ui"); }
    #[test]
    fn local_macro() { parses_to!("1", 1); }
    #[test]
    fn macro_calls_macro() { forwards!("1"); }
    #[test]
    fn helper_calls_macro() { through_macro("1"); }
    #[test]
    fn macro_from_another_test_module() { shared_check!("1"); }
    #[test]
    fn bound_check() { needs_send::<u8>(); }
    #[test]
    fn nested_bound_check() { fn both(_: impl Send + Sync) {} both(1); }
    #[test]
    fn nested_helper_uses_rig() { fn case(n: u8) { Rig.holds(n); } case(1); }
    #[test]
    fn nested_handler_is_passed_on() {
        fn handler(n: u8) { assert!(n > 0); }
        [1u8].into_iter().for_each(handler);
    }
    #[test]
    #[cfg_attr(debug_assertions, should_panic(expected = "zero"))]
    fn conditional_should_panic() { let _ = 1 / parse("0").unwrap(); }

    #[test]
    fn hollow_macro() { prints!("1"); }
    #[test]
    fn hollow_cfg_test_helper() { crate::hollow_run("ui"); }
    #[test]
    fn hollow_unbounded() { unbounded::<u8>(); }
    #[test]
    fn hollow_nested_helper() { fn case(n: u8) { Rig.touch(n); } case(1); }
    #[test]
    fn hollow_uncalled_nested() { fn case(n: u8) { Rig.holds(n); } let _ = parse("1"); }
    #[test]
    fn hollow_must_not_panic() { let _ = parse("1"); }
    #[test]
    fn hollow_plain_unwrap() { parse("1").unwrap(); }
}
"##;

#[test]
fn weak_test_assertion_sees_indirect_assertions() {
    let dir = project(INDIRECT_ASSERT_LIB, "");
    fs::write(
        dir.path().join("src/testutil.rs"),
        "pub struct Rig;\nimpl Rig {\n    pub fn holds(&self, n: u8) { assert!(n > 0); }\n    pub fn touch(&self, _: u8) {}\n    pub fn debug_assert(&self) {}\n}\n#[macro_export]\nmacro_rules! shared_check { ($s:expr) => { assert!(!$s.is_empty()); }; }\n",
    )
    .unwrap();
    let (exit, records) = run(dir.path());
    assert_eq!(exit, 0);
    let owners: Vec<&str> = findings(&records, "weak-test-assertion")
        .iter()
        .map(|h| h["evidence"]["owner"].as_str().unwrap())
        .collect();
    assert_eq!(
        owners,
        vec![
            "fixture::tests::hollow_macro",
            "fixture::tests::hollow_cfg_test_helper",
            "fixture::tests::hollow_unbounded",
            "fixture::tests::hollow_nested_helper",
            "fixture::tests::hollow_uncalled_nested",
            "fixture::tests::hollow_must_not_panic",
            "fixture::tests::hollow_plain_unwrap",
        ]
    );
}

#[test]
fn micro_helper_duplication_counts_statements_inside_blocks() {
    // Two statements at the top, four in all.
    let helper = "pub fn take(value: Option<u8>) -> Result<u8, String> {\n    let mut held = value;\n    if let Some(inner) = held.as_mut() {\n        Ok(inner.saturating_add(1))\n    } else {\n        Err(\"nothing to take\".to_string())\n    }\n}\n";
    let dir = project(
        &format!("pub mod a {{ {helper} }}\npub mod b {{ {helper} }}\n"),
        "",
    );
    let (exit, records) = run(dir.path());
    assert_eq!(exit, 0);
    let hits = findings(&records, "micro-helper-duplication");
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(hits[0]["evidence"]["statement_count"], 4);
}
