use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use std::process::Command;
use tempfile::TempDir;

const POLICY: &str = "[[sans_io_policies]]\nmodules = [\"fixture::engine\"]\n";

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

/// `(short owner, shape, operation)` for every sans-IO finding.
fn reported(records: &[Value]) -> BTreeSet<(String, String, String)> {
    findings(records, "sans-io-boundary")
        .into_iter()
        .map(|f| {
            let text = |key: &str| f["evidence"][key].as_str().expect("text").to_string();
            let owner = text("owner").replace("fixture::engine::", "");
            (owner, text("shape"), text("operation"))
        })
        .collect()
}

fn expected(items: &[(&str, &str, &str)]) -> BTreeSet<(String, String, String)> {
    items
        .iter()
        .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
        .collect()
}

#[test]
fn module_policies_can_forbid_std_and_external_crates() {
    let dir = project(&[
        (
            "src/lib.rs",
            "pub mod engine { use std::net::TcpStream; use std::{fs, collections::HashMap}; use tokio::net::UdpSocket as U; use std::network::X; pub fn f() { use fs::read; } }\npub mod other { use std::net::TcpStream; }\n",
        ),
        (
            "deeplint.toml",
            "[[module_policies]]\nname = \"pure\"\nmodules = [\"fixture::engine\"]\nforbidden = [\"std::net\", \"std::fs\", \"tokio\"]\n\n[[module_policies]]\nname = \"layers\"\nmodules = [\"fixture::other\"]\nallowed = [\"fixture::engine\"]\n",
        ),
    ]);
    let (exit, records) = check(&dir);
    assert_eq!(exit, 1);
    let hits: BTreeSet<&str> = findings(&records, "forbidden-module-use")
        .iter()
        .map(|f| f["evidence"]["to_module"].as_str().expect("destination"))
        .collect();
    // An allowlist describes the workspace's own layers, so it does not need
    // to name every external crate.
    assert_eq!(
        hits,
        BTreeSet::from([
            "std::fs",
            "std::fs::read",
            "std::net::TcpStream",
            "tokio::net::UdpSocket"
        ])
    );
}

#[test]
fn a_local_module_is_not_mistaken_for_an_external_one() {
    let dir = project(&[
        (
            "src/lib.rs",
            "pub mod engine { pub mod net { pub struct Frame; } use net::Frame; pub fn f(_: Frame) {} }\n",
        ),
        (
            "deeplint.toml",
            "[[module_policies]]\nname = \"pure\"\nmodules = [\"fixture::engine\"]\nforbidden = [\"net\"]\n",
        ),
    ]);
    let (exit, records) = check(&dir);
    assert_eq!(
        (exit, findings(&records, "forbidden-module-use").len()),
        (0, 0)
    );
}

const CORE_WITH_IO: &str = r#"
use std::net::TcpStream;
use std::time::Instant as Clock;
use std::env::*;
pub struct Conn { pub socket: std::net::UdpSocket }
pub trait Link { fn wire(&self) -> tokio::net::TcpStream; async fn send(&self); }
pub static HOME: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| std::fs::exists("/home").is_ok());
pub fn imported(stream: &TcpStream) -> bool { stream.nodelay().is_ok() }
pub fn inline() -> bool { std::fs::metadata("x").is_ok() }
pub fn clock() -> Clock { Clock::now() }
pub fn elapsed(since: Clock) -> bool { since.elapsed().is_zero() }
pub fn by_name(paths: &[&str]) -> usize { paths.iter().map(std::fs::read).count() }
pub fn in_closure(n: &[u8]) { n.iter().for_each(|_| std::thread::sleep(std::time::Duration::ZERO)); }
pub fn prints(n: u8) { println!("{}", n); }
pub fn in_macro() -> String { format!("{:?}", std::process::Command::new("ls")) }
pub fn local_use() -> bool { use std::io::stdin; stdin().lines().count() > 0 }
pub fn through_glob() -> usize { args().count() }
pub fn random() -> u8 { rand::random() }
pub async fn waits() {}
pub fn block() -> impl Future<Output = u8> { async { 1 } }
"#;

#[test]
fn direct_io_in_the_core_is_reported() {
    let core = CORE_WITH_IO;
    let dir = project(&[
        ("src/lib.rs", "pub mod engine;\n"),
        ("src/engine.rs", core),
        ("deeplint.toml", POLICY),
    ]);
    let (exit, records) = check(&dir);
    assert_eq!(exit, 1);
    assert_eq!(
        reported(&records),
        expected(&[
            ("Conn", "direct", "std::net::UdpSocket"),
            ("Link::wire", "direct", "tokio::net::TcpStream"),
            ("Link::send", "async", "async fn"),
            ("HOME", "direct", "std::fs::exists"),
            ("imported", "direct", "std::net::TcpStream::nodelay"),
            ("inline", "direct", "std::fs::metadata"),
            ("clock", "direct", "std::time::Instant::now"),
            ("elapsed", "direct", "std::time::Instant::elapsed"),
            ("by_name", "direct", "std::fs::read"),
            ("in_closure", "direct", "std::thread::sleep"),
            ("prints", "direct", "println!"),
            ("in_macro", "direct", "std::process::Command::new"),
            ("local_use", "direct", "std::io::stdin"),
            ("through_glob", "direct", "std::env::args"),
            ("random", "direct", "rand::random"),
            ("waits", "async", "async fn"),
            ("block", "async", "async block"),
        ])
    );
    let clock = findings(&records, "sans-io-boundary")
        .into_iter()
        .find(|f| f["evidence"]["owner"] == "fixture::engine::clock")
        .expect("clock finding");
    assert_eq!(clock["evidence"]["io_kind"], "clock");
    assert_eq!(clock["line"], 10);
    assert_eq!(clock["severity"], "error");
}

#[test]
fn a_sans_io_core_is_left_alone() {
    let core = r#"
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant, SystemTime};
pub mod fs { pub fn read(_: u8) -> u8 { 1 } }
pub struct Timer { started: Instant }
impl Timer { pub fn elapsed(&self) -> u8 { 1 } }
pub struct Engine { peers: HashMap<SocketAddr, Instant>, out: Vec<u8> }
impl Engine {
    pub fn handle(&mut self, now: Instant, from: IpAddr, input: &[u8]) -> Option<Duration> {
        self.out.extend_from_slice(input);
        let _ = (from, fs::read(1));
        self.peers.values().map(|seen| now.duration_since(*seen)).max()
    }
    pub fn drain(&mut self, rng: &mut fastrand::Rng, wall: SystemTime) -> Vec<u8> {
        let _ = (rng.u8(..), wall);
        std::mem::take(&mut self.out)
    }
    pub fn copy<R: Read, W: Write>(&self, r: &mut R, w: &mut W) -> io::Result<()> { let mut b = [0]; r.read_exact(&mut b)?; w.write_all(&b) }
    pub fn age(&self, timer: &Timer) -> u8 { timer.elapsed() }
    pub fn args(&self, args: &[u8]) -> usize { args.len() }
}
#[cfg(test)]
mod tests { use std::fs; #[test] fn t() { assert!(fs::read("x").is_err()); } }
"#;
    let dir = project(&[
        (
            "src/lib.rs",
            "pub mod engine;\npub mod engine_shell { pub fn run() -> std::time::Instant { println!(\"x\"); std::time::Instant::now() } pub async fn serve() {} }\n",
        ),
        ("src/engine.rs", core),
        ("deeplint.toml", POLICY),
    ]);
    let (exit, records) = check(&dir);
    assert_eq!(reported(&records), BTreeSet::new());
    assert_eq!(exit, 0, "{records:?}");
}

const HELPERS_WITH_IO: &str = r#"
pub mod engine;
pub mod util {
    pub use std::time::Instant;
    pub fn load() -> usize { read_all() }
    fn read_all() -> usize { std::fs::read("x").map_or(0, |b| b.len()) }
    pub fn pure() -> usize { 1 }
    pub fn takes(_: &std::net::TcpStream) {}
    pub struct Store;
    impl Store {
        pub fn open() -> Self { Self::touch(); Self }
        fn touch() { eprintln!("opening"); }
        pub fn read(&self) -> usize { load() }
    }
    pub fn back() { crate::engine::tick(); }
}
"#;

#[test]
fn io_hidden_behind_helpers_is_traced() {
    let lib = HELPERS_WITH_IO;
    let core = r#"
use crate::util::{self, Store};
pub fn step() -> usize { util::load() }
pub fn outer() -> usize { step() }
pub fn mapped(n: &[u8]) -> usize { n.iter().map(|_| crate::util::load()).sum() }
pub fn opens() { Store::open(); }
pub fn reads(store: &Store) -> usize { Store::read(store) }
pub fn reexported() -> bool { util::Instant::now().elapsed().is_zero() }
pub fn fine() -> usize { util::pure() }
pub fn cycle() { util::back(); }
pub fn tick() {}
"#;
    let dir = project(&[
        ("src/lib.rs", lib),
        ("src/engine.rs", core),
        ("deeplint.toml", POLICY),
    ]);
    let (exit, records) = check(&dir);
    assert_eq!(exit, 1);
    assert_eq!(
        reported(&records),
        expected(&[
            ("step", "hidden", "std::fs::read"),
            ("mapped", "hidden", "std::fs::read"),
            ("opens", "hidden", "eprintln!"),
            ("reads", "hidden", "std::fs::read"),
            ("reexported", "direct", "std::time::Instant::now"),
            ("reexported", "direct", "std::time::Instant::elapsed"),
        ])
    );
    let step = findings(&records, "sans-io-boundary")
        .into_iter()
        .find(|f| f["evidence"]["owner"] == "fixture::engine::step")
        .expect("step finding");
    assert_eq!(
        step["evidence"]["call_path"],
        json!([
            "fixture::engine::step",
            "fixture::util::load",
            "fixture::util::read_all",
            "std::fs::read"
        ])
    );
    assert_eq!(step["path"], "src/engine.rs");
    assert_eq!(step["evidence"]["call_sites"][2]["path"], "src/lib.rs");
}

fn two_crate_workspace() -> TempDir {
    let member = |name: &str, deps: &str| {
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n[dependencies]\n{deps}"
        )
    };
    let dir = TempDir::new().expect("workspace");
    let root = dir.path();
    write(
        root,
        "Cargo.toml",
        "[workspace]\nmembers = [\"core\", \"time-util\"]\nresolver = \"3\"\n",
    );
    write(
        root,
        "core/Cargo.toml",
        &member("my-core", "time-util = { path = \"../time-util\" }\n"),
    );
    write(
        root,
        "core/src/lib.rs",
        "mod shared;\nuse time_util::LocalTime;\npub fn a() -> LocalTime { LocalTime::now() }\npub fn b() { shared::log(); }\n",
    );
    // The same file is a module of both the library and the binary.
    write(
        root,
        "core/src/main.rs",
        "mod shared;\nfn main() { shared::log(); }\n",
    );
    write(
        root,
        "core/src/shared.rs",
        "pub fn log() { crate::shared::go() }\npub fn go() { println!(\"x\") }\n",
    );
    write(root, "time-util/Cargo.toml", &member("time-util", ""));
    write(
        root,
        "time-util/src/lib.rs",
        "mod inner;\npub use inner::LocalTime;\n",
    );
    write(
        root,
        "time-util/src/inner.rs",
        "pub struct LocalTime(u64);\nimpl LocalTime { pub fn now() -> Self { let _ = std::time::SystemTime::now(); Self(1) } }\n",
    );
    dir
}

#[test]
fn tracing_crosses_workspace_crates_and_shared_modules() {
    let dir = two_crate_workspace();
    let root = dir.path();
    write(
        root,
        "deeplint.toml",
        "[[sans_io_policies]]\nname = \"core\"\nmodules = [\"my_core\"]\nallowed = [\"my_core::shared\"]\n",
    );
    let (exit, records) = check(&dir);
    assert_eq!(exit, 1);
    let hits = findings(&records, "sans-io-boundary");
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert_eq!(
        hits[0]["evidence"]["call_path"],
        json!([
            "my_core::a",
            "time_util::inner::LocalTime::now",
            "std::time::SystemTime::now"
        ])
    );

    write(
        root,
        "deeplint.toml",
        "[[sans_io_policies]]\nname = \"core\"\nmodules = [\"my_core::b\", \"my_core\"]\nallowed = [\"time_util::inner\"]\n",
    );
    let (_, records) = check(&dir);
    let owners: BTreeSet<&str> = findings(&records, "sans-io-boundary")
        .iter()
        .map(|f| f["evidence"]["owner"].as_str().expect("owner"))
        .collect();
    assert_eq!(owners, BTreeSet::from(["my_core::shared::go"]));
}

#[test]
fn a_policy_can_name_more_io_and_allow_some() {
    let core = r#"
use sqlite as sql;
pub struct Db { conn: sql::Connection }
pub fn open() { let _ = sql::open("x"); }
pub async fn serve() { let _ = std::time::Instant::now(); }
pub fn traced() { crate::util::query(); crate::metrics::record(); }
"#;
    let dir = project(&[
        (
            "src/lib.rs",
            "pub mod engine;\npub mod util { pub fn query() { let _ = sqlite::open(\"y\"); } }\npub mod metrics { pub fn record() { println!(\"m\"); } }\n",
        ),
        ("src/engine.rs", core),
        (
            "deeplint.toml",
            "[[sans_io_policies]]\nmodules = [\"fixture::engine\"]\nforbidden = [\"sqlite\"]\nallowed = [\"std::time::Instant::now\", \"fixture::metrics\"]\nallow_async = true\n",
        ),
    ]);
    let (_, records) = check(&dir);
    assert_eq!(
        reported(&records),
        expected(&[
            ("fixture::engine", "direct", "sqlite"),
            ("traced", "hidden", "sqlite::open"),
        ])
    );
}

#[test]
fn a_policy_that_protects_nothing_is_not_silent() {
    let dir = project(&[
        ("src/lib.rs", "pub mod engine {}\n"),
        (
            "deeplint.toml",
            "[[sans_io_policies]]\nmodules = [\"fixture::engin\"]\n",
        ),
    ]);
    let (exit, records) = check(&dir);
    assert_eq!(exit, 2);
    assert!(
        records.iter().any(|r| r["code"] == "unknown-module"
            && r["message"].to_string().contains("fixture::engin"))
    );

    write(
        dir.path(),
        "deeplint.toml",
        "[[sans_io_policies]]\nmodules = []\n",
    );
    let (exit, records) = check(&dir);
    assert_eq!(exit, 2);
    assert!(records.iter().any(|r| r["code"] == "invalid-policy"));
}

#[test]
fn methods_of_generic_types_and_distant_impls_are_traced() {
    let lib = r#"
pub mod engine;
pub mod shell {
    pub struct Peer<T>(T);
    impl<T: Fn() -> u8> Peer<T> { pub fn dial() { Self::log::<u8>() } fn log<U>() { println!("dial") } }
    pub mod more {
        use super::Peer;
        impl<T> Peer<T> { pub fn hang_up() { std::process::exit(1) } }
    }
}
"#;
    let core = r#"
use crate::shell::Peer;
pub struct Service<D> { db: D }
impl<D> Service<D> {
    pub fn new(db: D) -> Self { Peer::<u8>::dial(); Self { db } }
    pub fn stop(&self) { Peer::<D>::hang_up(); }
    pub fn both(&self) { self.stop() }
}
"#;
    let dir = project(&[
        ("src/lib.rs", lib),
        ("src/engine.rs", core),
        ("deeplint.toml", POLICY),
    ]);
    let (_, records) = check(&dir);
    assert_eq!(
        reported(&records),
        expected(&[
            ("Service<D>::new", "hidden", "println!"),
            ("Service<D>::stop", "hidden", "std::process::exit"),
        ])
    );
}

#[test]
fn modules_that_glob_import_each_other_finish_quickly() {
    let names: Vec<String> = (0..24).map(|n| format!("m{n}")).collect();
    let globs: String = names
        .iter()
        .map(|n| format!("use crate::{n}::*; "))
        .collect();
    let mut lib =
        format!("pub mod engine {{ {globs} pub fn step() {{ load(); missing::thing(); }} }}\n");
    for name in &names {
        lib.push_str(&format!("pub mod {name} {{ {globs} }}\n"));
    }
    lib.push_str("pub mod last { pub fn load() { println!(\"x\") } }\n");
    lib = lib.replace("pub mod m23 { ", "pub mod m23 { pub use crate::last::*; ");
    let dir = project(&[("src/lib.rs", &lib), ("deeplint.toml", POLICY)]);
    let started = std::time::Instant::now();
    let (_, records) = check(&dir);
    assert_eq!(
        reported(&records),
        expected(&[("step", "hidden", "println!")])
    );
    assert!(started.elapsed().as_secs() < 20);
}

/// The shape of a protocol core that asks for its IO through injected parts.
const INJECTED_IO: &str = r#"
pub mod engine;
pub mod storage {
    use std::path::{Path, PathBuf};
    pub trait ReadStorage { fn contains(&self, id: u8) -> bool; fn label(&self) -> u8; }
    pub trait Store: seeds::Seeds {}
    pub mod seeds { pub trait Seeds { fn seeds(&self) -> usize; } }
    pub struct Disk { root: PathBuf }
    impl ReadStorage for Disk {
        fn contains(&self, _: u8) -> bool { path_of(&self.root).exists() }
        fn label(&self) -> u8 { 1 }
    }
    fn path_of(root: &Path) -> PathBuf { root.join("x") }
    pub struct Db;
    impl seeds::Seeds for Db { fn seeds(&self) -> usize { std::fs::read("db").map_or(0, |b| b.len()) } }
    impl Store for Db {}
    pub struct Pool { file: std::fs::File }
    impl Pool {
        pub fn open() -> Self { todo!() }
        pub fn conn(&self) -> Result<Conn, ()> { Ok(Conn) }
        pub fn size(&self) -> u64 { 1 }
        pub fn sync(&self) { let _ = self.file.sync_all(); }
    }
    pub struct Conn;
    impl Conn { pub fn query(&self) { println!("q") } pub fn id(&self) -> u8 { 2 } }
}
"#;

const INJECTED_CORE: &str = r#"
use crate::storage::{Pool, ReadStorage, Store};
use std::collections::HashMap;
pub struct Service<S, D> { storage: S, db: Wrapped<D>, pool: Box<Pool>, seen: HashMap<u8, u8> }
pub struct Wrapped<D>(D);
impl<D: Store> Wrapped<D> { pub fn seeds(&self) -> &impl crate::storage::seeds::Seeds { &self.0 } }
impl<S, D> Service<S, D> where S: ReadStorage + 'static, D: Store {
    pub fn on_field(&self) -> bool { self.storage.contains(1) }
    pub fn on_return(&self) -> usize { self.db.seeds().seeds() }
    pub fn on_inherent(&self) { self.pool.sync() }
    pub fn on_local(&self) -> Result<(), ()> { let conn = self.pool.conn()?; conn.query(); Ok(()) }
    pub fn on_if_let(&self) { if let Ok(conn) = self.pool.conn() { conn.query() } }
    pub fn harmless(&self) -> u8 { self.storage.label() + self.pool.conn().unwrap().id() + self.seen.len() as u8 + self.pool.size() as u8 }
}
pub fn on_argument(storage: &dyn ReadStorage, id: u8) -> bool { storage.contains(id) }
pub fn on_generic<T: Store>(db: &mut T) -> usize { db.seeds() }
pub fn std_traits<I: Iterator<Item = u8>, W: std::io::Write>(mut items: I, w: &mut W) { items.next(); let _ = w.write(&[1]); }
"#;

#[test]
fn io_behind_methods_and_traits_is_traced() {
    let elsewhere = "pub mod readers { pub struct R; impl Iterator for R { type Item = u8; fn next(&mut self) -> Option<u8> { println!(\"n\"); None } } }\n";
    let lib = format!("{INJECTED_IO}{elsewhere}");
    let dir = project(&[
        ("src/lib.rs", &lib),
        ("src/engine.rs", INJECTED_CORE),
        ("deeplint.toml", POLICY),
    ]);
    let (_, records) = check(&dir);
    let owner = |method: &str| format!("Service<S,D>::{method}");
    let exists = "std::path::Path::exists";
    assert_eq!(
        reported(&records),
        expected(&[
            (&owner("on_field"), "trait", exists),
            (&owner("on_return"), "trait", "std::fs::read"),
            (&owner("on_inherent"), "hidden", "std::fs::File::sync_all"),
            (&owner("on_local"), "hidden", "println!"),
            (&owner("on_if_let"), "hidden", "println!"),
            ("on_argument", "trait", exists),
            ("on_generic", "trait", "std::fs::read"),
        ])
    );

    let allow = format!("{POLICY}allowed = [\"fixture::storage::ReadStorage\"]\n");
    write(dir.path(), "deeplint.toml", &allow);
    let (_, records) = check(&dir);
    let left = reported(&records);
    assert_eq!(left.len(), 5);
    assert!(!left.iter().any(|(_, _, operation)| operation == exists));
}

#[test]
fn methods_on_io_handles_are_direct_io() {
    let core = "use std::net::TcpStream;\npub struct Conn { stream: TcpStream }\nimpl Conn { pub fn send(&mut self) { let _ = self.stream.peer_addr(); } }\n";
    let dir = project(&[
        ("src/lib.rs", "pub mod engine;\n"),
        ("src/engine.rs", core),
        ("deeplint.toml", POLICY),
    ]);
    let (_, records) = check(&dir);
    assert_eq!(
        reported(&records),
        expected(&[
            ("Conn", "direct", "std::net::TcpStream"),
            ("Conn::send", "direct", "std::net::TcpStream::peer_addr"),
        ])
    );
}

#[test]
fn deref_and_default_trait_methods_are_followed() {
    let lib = r#"
pub mod engine;
pub mod store {
    pub trait Read { fn open(&self) -> u8; fn get(&self) -> u8 { self.open() } }
    pub struct Disk;
    impl Read for Disk { fn open(&self) -> u8 { println!("open"); 1 } }
    pub struct Policies;
    impl Policies { pub fn is_blocked(&self) -> bool { std::fs::exists("p").is_ok() } }
    pub struct Config { inner: Policies }
    impl std::ops::Deref for Config { type Target = Policies; fn deref(&self) -> &Policies { &self.inner } }
}
"#;
    let core = "use crate::store::{Config, Read};\npub struct Core<S> { policies: Config, store: S }\nimpl<S: Read> Core<S> {\n    pub fn blocked(&self) -> bool { self.policies.is_blocked() }\n    pub fn get(&self) -> u8 { self.store.get() }\n}\n";
    let dir = project(&[
        ("src/lib.rs", lib),
        ("src/engine.rs", core),
        ("deeplint.toml", POLICY),
    ]);
    let (_, records) = check(&dir);
    assert_eq!(
        reported(&records),
        expected(&[
            ("Core<S>::blocked", "hidden", "std::fs::exists"),
            ("Core<S>::get", "trait", "println!"),
        ])
    );
}
