//! Installed-binary contracts for rules about failures: hidden ones and panics.
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::process::Command;
use tempfile::TempDir;

fn scan(source: &str) -> Vec<Value> {
    let dir = TempDir::new().unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    fs::write(
        dir.path().join("Cargo.toml"),
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(dir.path().join("src/lib.rs"), source).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_deeplint-rs"))
        .current_dir(dir.path())
        .args(["check", "--format", "ndjson"])
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn owners(records: &[Value], rule: &str) -> BTreeSet<String> {
    records
        .iter()
        .filter(|r| r["rule"] == rule)
        .map(|r| {
            r["evidence"]["owner"]
                .as_str()
                .unwrap()
                .replace("fixture::", "")
        })
        .collect()
}

fn finding<'a>(records: &'a [Value], rule: &str, owner: &str) -> &'a Value {
    records
        .iter()
        .find(|r| r["rule"] == rule && r["evidence"]["owner"] == format!("fixture::{owner}"))
        .unwrap_or_else(|| panic!("no {rule} for {owner}"))
}

fn names(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(ToString::to_string).collect()
}

const HIDDEN: &str = r##"
pub fn direct(s: &str) -> f64 { s.parse::<f64>().unwrap_or(0.0) }
pub fn merged(price: Option<&str>, cents: Option<u32>) -> f64 {
    price
        .and_then(|s| s.parse::<f64>().ok())
        .or_else(|| cents.map(f64::from))
        .unwrap_or(0.0)
}
pub fn unreadable(path: &std::path::Path) -> Vec<u8> { std::fs::read(path).unwrap_or_default() }
pub fn corrupt(raw: &str) -> Vec<u8> { serde_json::from_str(raw).unwrap_or_default() }
pub fn ignored_closure(s: &str) -> u8 { s.parse().unwrap_or_else(|_| 7) }
pub fn mapped(s: &str) -> usize { s.parse::<usize>().map_or(1, |n| n + 1) }
pub fn arm(s: &str) -> u8 {
    match s.parse::<u8>() {
        Ok(v) => v,
        Err(_) => 0,
    }
}
pub fn drops_rows(rows: &[Vec<String>]) -> Vec<f64> {
    rows.iter()
        .filter_map(|r| {
            let price: f64 = r[0].parse().ok()?;
            Some(price)
        })
        .collect()
}
pub fn skips(rows: &[&str]) -> u32 {
    let mut total = 0;
    for row in rows {
        let Ok(n) = row.parse::<u32>() else { continue };
        total += n;
    }
    total
}
/// Loads releases.
///
/// # Errors
///
/// Returns an error when the request fails.
pub fn unrelated_errors_doc(s: &str) -> Result<u8, String> { Ok(s.parse().unwrap_or(0)) }
/// Loads the port. Returns an error when the file is missing.
pub fn unrelated_doc_error(s: &str) -> Result<u8, String> { Ok(s.parse().unwrap_or(0)) }
/// # Errors
/// Fails when the request does.
pub fn doc_is_only_errors(s: &str) -> Result<u8, String> { Ok(s.parse().unwrap_or(0)) }
pub fn comment_marker_in_a_string(s: &str) -> (u8, &'static str) { (s.parse().unwrap_or(0), "//errors") }
pub fn wild_arm(s: &str) -> u8 { match s.parse::<u8>() { Ok(v) => v, _ => 0 } }
pub fn rest_arm(s: &str) -> u8 { match s.parse::<u8>() { Ok(v) => v, Err(..) => 0 } }
pub fn returns_value(s: &str) -> u8 { match s.parse::<u8>() { Ok(v) => v, Err(_) => return 0 } }
pub fn let_else_value(s: &str) -> u8 { let Ok(v) = s.parse::<u8>() else { return 0 }; v }
pub fn if_let_value(s: &str) -> u8 { if let Ok(v) = s.parse::<u8>() { v } else { 0 } }
pub fn result_ok(rows: &[&str]) -> Vec<u8> { rows.iter().map(|s| s.parse::<u8>()).filter_map(Result::ok).collect() }
pub fn flat_mapped(rows: &[&str]) -> Vec<u8> { rows.iter().flat_map(|s| s.parse::<u8>()).collect() }
pub fn in_macro(s: &str) -> String { format!("{}", s.parse::<u8>().unwrap_or(0)) }
pub fn unrelated_comment(s: &str) -> u8 {
    // The caller renders this in the header.
    s.parse().unwrap_or(0)
}
"##;

#[test]
fn silent_fallback_reports_failures_that_become_ordinary_values() {
    let records = scan(HIDDEN);
    assert_eq!(
        owners(&records, "silent-fallback"),
        names(&[
            "direct",
            "merged",
            "unreadable",
            "corrupt",
            "ignored_closure",
            "mapped",
            "arm",
            "drops_rows",
            "skips",
            "unrelated_errors_doc",
            "unrelated_comment",
            "unrelated_doc_error",
            "doc_is_only_errors",
            "comment_marker_in_a_string",
            "wild_arm",
            "rest_arm",
            "returns_value",
            "let_else_value",
            "if_let_value",
            "result_ok",
            "flat_mapped",
            "in_macro",
        ])
    );
    let merged = finding(&records, "silent-fallback", "merged");
    let site = &merged["evidence"]["sites"][0];
    assert_eq!(site["shape"], "default-value");
    assert_eq!(site["operation"], "parse");
    assert_eq!(site["fallback"], "0.0");
    assert_eq!(site["absent_and_malformed_merged"], true);
    assert_eq!(merged["line"], 7);
    assert_eq!(merged["severity"], "advisory");
    let direct = finding(&records, "silent-fallback", "direct");
    assert_eq!(
        direct["evidence"]["sites"][0]["absent_and_malformed_merged"],
        false
    );
    let dropped = finding(&records, "silent-fallback", "drops_rows");
    assert_eq!(dropped["evidence"]["sites"][0]["shape"], "dropped-item");
    let commented = finding(&records, "silent-fallback", "unrelated_comment");
    assert_eq!(
        commented["evidence"]["sites"][0]["comment"],
        "// The caller renders this in the header."
    );
}

const VISIBLE: &str = r##"
pub struct ApiError { pub code: u8 }
pub fn returned(s: &str) -> Option<u8> { s.parse().ok() }
pub fn propagated(s: &str) -> Result<u8, std::num::ParseIntError> { s.parse() }
pub fn plain_option(x: Option<u8>) -> u8 { x.unwrap_or(0) }
pub fn probe(path: &std::path::Path) -> bool {
    std::fs::read(path).map(|b| b.is_empty()).unwrap_or(false)
}
pub fn uses_error(s: &str) -> u8 {
    s.parse().unwrap_or_else(|e| { eprintln!("{e}"); 0 })
}
pub fn logs(s: &str) -> u8 {
    s.parse().unwrap_or_else(|_| { eprintln!("bad input"); 0 })
}
pub fn documented_choice(s: &str) -> i32 {
    // Digits only, so failure means overflow; clamping refuses it later.
    s.parse().unwrap_or(i32::MAX)
}
pub fn missing_marker(rows: &[&str]) -> u32 {
    let mut total = 0;
    for row in rows {
        // The feed sends "." for missing values.
        let n: u32 = match row.parse() {
            Ok(n) => n,
            Err(_) => continue,
        };
        total += n;
    }
    total
}
pub fn formatted(n: u32) -> u32 { n.to_string().parse::<u32>().unwrap_or(0) }
pub fn error_body(raw: &str) -> ApiError {
    serde_json::from_str(raw).unwrap_or(ApiError { code: 0 })
}
pub fn observed(s: &str) -> u8 {
    s.parse().map_err(|e| eprintln!("{e}")).unwrap_or(0)
}
pub fn fails(s: &str) -> Result<u8, String> {
    match s.parse::<u8>() {
        Ok(v) => Ok(v),
        Err(_) => Err("not a number".into()),
    }
}
pub enum Name<'a> { Index(usize), Text(&'a str) }
pub fn keeps_the_input(raw: &str) -> Name<'_> {
    match raw.parse::<usize>() {
        Ok(n) => Name::Index(n),
        Err(_) => Name::Text(raw),
    }
}
pub fn keeps_trimmed_input(raw: &str) -> Name<'_> {
    match raw.trim().parse::<usize>() {
        Ok(n) => Name::Index(n),
        Err(_) => Name::Text(raw),
    }
}
pub fn caller_chooses(s: &str, default: u8) -> u8 { s.parse().unwrap_or(default) }
pub fn block_comment(s: &str) -> u8 {
    /* Malformed input counts as zero. */
    s.parse().unwrap_or(0)
}
pub struct Settings { pub port: u16 }
pub fn comment_above_statement(some_long_name: &str) -> Settings {
    // Malformed ports fall back to the default.
    let port: u16 =
        some_long_name.parse().unwrap_or(8080);
    Settings { port }
}
pub fn handled_in_closure<'a>(rows: &[&'a str]) -> Vec<Name<'a>> {
    rows.iter().filter_map(|t| match t.parse::<usize>().ok() {
        Some(n) => Some(Name::Index(n)),
        None => Some(Name::Text(t)),
    }).collect()
}
pub fn logged_in_closure(rows: &[&str]) -> Vec<u8> {
    rows.iter().filter_map(|t| { let n = t.parse::<u8>().ok(); if n.is_none() { eprintln!("bad row"); } n }).collect()
}
pub fn returns_none(s: &str) -> Option<u8> { let Ok(v) = s.parse::<u8>() else { return None }; Some(v) }
/// Reads a count. Returns 0 when the text is invalid.
pub fn doc_states_return(s: &str) -> u8 { s.parse().unwrap_or(0) }
pub fn wrapped_absence(s: &str) -> Result<Option<u8>, String> { let Ok(v) = s.parse::<u8>() else { return Ok(None) }; Ok(Some(v)) }
pub enum Outcome { Done(u8), StillUncertain }
pub fn named_outcome(s: &str) -> Outcome { match s.parse() { Ok(v) => Outcome::Done(v), Err(_) => Outcome::StillUncertain } }
pub fn prints_the_input(b: &[u8]) -> String {
    let Ok(text) = std::str::from_utf8(b) else { return format!("{} raw bytes", b.len()) };
    text.to_string()
}
pub fn named_fallback(raw: &str) -> u16 { raw.parse().unwrap_or(FALLBACK_PORT) }
const FALLBACK_PORT: u16 = 80;
/// Reads a count. Malformed input counts as zero.
pub fn doc_states_it(s: &str) -> u8 { s.parse().unwrap_or(0) }
#[test]
fn bare_test() { let _: u8 = "x".parse().unwrap_or(0); }
"##;

#[test]
fn silent_fallback_leaves_visible_or_explained_failures_alone() {
    let records = scan(VISIBLE);
    assert_eq!(owners(&records, "silent-fallback"), BTreeSet::new());
}

const PANICS: &str = r##"
pub struct Parser;
pub enum Token { Comma }
impl Parser {
    fn expect(&mut self, _: Token) -> Result<(), String> { Ok(()) }
    pub fn own_expect(&mut self) -> Result<(), String> { self.expect(Token::Comma) }
}
impl Parser {
    fn accept(&mut self, _: char) -> Self { Parser }
}
pub struct Chars;
impl Chars { fn expect(&self, _: char) -> u8 { 1 } }
pub fn other_parser(p: &Chars) -> u8 { p.expect('(') }
pub fn waits<'a>(c: &std::sync::Condvar, g: std::sync::MutexGuard<'a, u8>) -> u8 { *c.wait(g).unwrap() }
pub fn cannot_be(x: Option<u8>) -> u8 { x.expect("cannot be empty: the constructor checks it") }
const REASON: &str = "set by the constructor";
pub fn named_reason(x: Option<u8>) -> u8 { x.expect(REASON) }
pub fn string_write(n: u8) -> String { use std::fmt::Write; let mut out = String::new(); write!(out, "{n}").unwrap(); out }
/// Reads digits.
///
/// # Panics
///
/// Panics when `raw` is not a number.
pub fn documented_input(raw: &str) -> u8 { raw.parse().unwrap() }
pub fn inside_macro(x: Option<u8>) -> String { format!("{}", x.unwrap()) }
pub fn bare(x: Option<u8>) -> u8 { x.unwrap() }
pub fn restates() -> u8 { build().expect("failed to build HTTP client") }
fn build() -> Option<u8> { None }
pub fn reads(path: &str) -> String { std::fs::read_to_string(path).expect("config is present") }
pub fn parses_param(raw: &str) -> u8 { raw.parse().expect("caller passes digits") }
pub fn floats(v: &mut [f64]) { v.sort_by(|a, b| a.partial_cmp(b).unwrap()); }
pub fn unfinished() { todo!() }
pub fn invariant(v: &[u8]) -> u8 { *v.first().expect("callers check that v is nonempty") }
pub fn poison(m: &std::sync::Mutex<u8>) -> u8 { *m.lock().unwrap() }
pub fn literal() -> std::num::NonZeroU8 { std::num::NonZeroU8::new(5).unwrap() }
pub fn validated(bytes: Validated) -> String {
    let inner = bytes.0;
    String::from_utf8(inner).expect("Validated holds UTF-8")
}
pub struct Validated(Vec<u8>);
/// Divides.
///
/// # Panics
///
/// Panics when `b` is zero.
pub fn documented(a: u8, b: u8) -> u8 { a.checked_div(b).unwrap() }
#[test]
fn bare_test() { None::<u8>.unwrap(); }
"##;

#[test]
fn library_panics_separate_stated_invariants_from_avoidable_failures() {
    let records = scan(PANICS);
    assert_eq!(
        owners(&records, "library-panic-surface"),
        names(&[
            "bare",
            "inside_macro",
            "restates",
            "reads",
            "parses_param",
            "floats",
            "unfinished"
        ])
    );
    let kind = |owner: &str| {
        finding(&records, "library-panic-surface", owner)["evidence"]["sites"][0]["kind"].clone()
    };
    assert_eq!(kind("bare"), "unwrap");
    assert_eq!(kind("restates"), "expect-restates-failure");
    assert_eq!(kind("reads"), "runtime-input");
    assert_eq!(kind("parses_param"), "runtime-input");
    assert_eq!(kind("floats"), "float-ordering");
    assert_eq!(kind("unfinished"), "todo!");
}
