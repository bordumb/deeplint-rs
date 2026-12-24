//! Which standard-library and common-crate paths reach outside the program.
//! Plain data such as `SocketAddr` or `Instant` is not IO; `Instant::now` is.

pub(crate) const CLOCK: &str = "clock";
pub(crate) const CONSOLE: &str = "console";
pub(crate) const ENVIRONMENT: &str = "environment";
pub(crate) const FILESYSTEM: &str = "filesystem";
pub(crate) const NETWORK: &str = "network";
pub(crate) const PROCESS: &str = "process";
pub(crate) const RANDOMNESS: &str = "randomness";
pub(crate) const RUNTIME: &str = "threads and tasks";

/// Items that perform IO or are a handle to it.
const ITEMS: &[(&str, &str, &[&str])] = &[
    (
        FILESYSTEM,
        "std::fs",
        &[
            "File",
            "OpenOptions",
            "DirBuilder",
            "ReadDir",
            "DirEntry",
            "Metadata",
            "canonicalize",
            "copy",
            "create_dir",
            "create_dir_all",
            "exists",
            "hard_link",
            "metadata",
            "read",
            "read_dir",
            "read_link",
            "read_to_string",
            "remove_dir",
            "remove_dir_all",
            "remove_file",
            "rename",
            "set_permissions",
            "symlink_metadata",
            "write",
        ],
    ),
    (
        NETWORK,
        "std::net",
        &["TcpStream", "TcpListener", "UdpSocket", "ToSocketAddrs"],
    ),
    (
        NETWORK,
        "std::os::unix::net",
        &["UnixStream", "UnixListener", "UnixDatagram"],
    ),
    (
        NETWORK,
        "reqwest",
        &[
            "Client",
            "ClientBuilder",
            "RequestBuilder",
            "blocking",
            "get",
        ],
    ),
    (
        PROCESS,
        "std::process",
        &[
            "Command",
            "Child",
            "ChildStdin",
            "ChildStdout",
            "ChildStderr",
            "exit",
            "id",
        ],
    ),
    (
        RUNTIME,
        "std::thread",
        &[
            "spawn",
            "scope",
            "sleep",
            "sleep_ms",
            "sleep_until",
            "park",
            "park_timeout",
            "yield_now",
            "Builder",
            "JoinHandle",
        ],
    ),
    (RUNTIME, "tokio", &["spawn"]),
    (
        RUNTIME,
        "tokio::time",
        &[
            "sleep",
            "sleep_until",
            "timeout",
            "timeout_at",
            "interval",
            "interval_at",
            "Sleep",
            "Interval",
        ],
    ),
    (
        ENVIRONMENT,
        "std::env",
        &[
            "args",
            "args_os",
            "current_dir",
            "current_exe",
            "home_dir",
            "remove_var",
            "set_current_dir",
            "set_var",
            "temp_dir",
            "var",
            "var_os",
            "vars",
            "vars_os",
        ],
    ),
    (
        CONSOLE,
        "std::io",
        &[
            "stdin",
            "stdout",
            "stderr",
            "Stdin",
            "Stdout",
            "Stderr",
            "StdinLock",
            "StdoutLock",
            "StderrLock",
        ],
    ),
    (CONSOLE, "tokio::io", &["stdin", "stdout", "stderr"]),
    (CLOCK, "std::time::Instant", &["now", "elapsed"]),
    (CLOCK, "std::time::SystemTime", &["now", "elapsed"]),
    (CLOCK, "tokio::time::Instant", &["now", "elapsed"]),
    (CLOCK, "chrono::Utc", &["now"]),
    (CLOCK, "chrono::Local", &["now"]),
    (CLOCK, "time::OffsetDateTime", &["now_utc", "now_local"]),
    (
        RANDOMNESS,
        "rand",
        &[
            "random",
            "random_bool",
            "random_range",
            "random_ratio",
            "rng",
            "thread_rng",
        ],
    ),
    (RANDOMNESS, "rand::rngs", &["OsRng", "ThreadRng"]),
    (
        RANDOMNESS,
        "getrandom",
        &["getrandom", "fill", "u32", "u64"],
    ),
    (RANDOMNESS, "uuid::Uuid", &["new_v4", "now_v6", "now_v7"]),
    (
        RANDOMNESS,
        "fastrand",
        &[
            "alphanumeric",
            "bool",
            "char",
            "choice",
            "f32",
            "f64",
            "fill",
            "shuffle",
            "u8",
            "u16",
            "u32",
            "u64",
            "usize",
        ],
    ),
    (RANDOMNESS, "fastrand::Rng", &["new"]),
];

/// Modules and crates where everything is IO.
const MODULES: &[(&str, &str)] = &[
    (FILESYSTEM, "tokio::fs"),
    (NETWORK, "tokio::net"),
    (PROCESS, "tokio::process"),
    (PROCESS, "tokio::signal"),
    (RUNTIME, "tokio::runtime"),
    (RUNTIME, "tokio::task"),
    (NETWORK, "mio"),
    (NETWORK, "socket2"),
    (NETWORK, "ureq"),
];

/// Methods without arguments whose name alone gives them away.
const METHODS: &[(&str, &str, &str)] = &[
    (CLOCK, "elapsed", "std::time::Instant::elapsed"),
    (FILESYSTEM, "canonicalize", "std::path::Path::canonicalize"),
    (FILESYSTEM, "exists", "std::path::Path::exists"),
    (FILESYSTEM, "is_dir", "std::path::Path::is_dir"),
    (FILESYSTEM, "is_file", "std::path::Path::is_file"),
    (FILESYSTEM, "read_dir", "std::path::Path::read_dir"),
    (
        FILESYSTEM,
        "symlink_metadata",
        "std::path::Path::symlink_metadata",
    ),
    (FILESYSTEM, "try_exists", "std::path::Path::try_exists"),
];

/// The kind of IO behind an absolute path, or `None` for plain code and data.
pub(crate) fn path_kind(path: &str) -> Option<&'static str> {
    item_kind(path).or_else(|| module_kind(path))
}

/// Like `path_kind`, but only for items listed by name. A name that merely
/// might come from `use tokio::net::*` is not evidence.
pub(crate) fn item_kind(path: &str) -> Option<&'static str> {
    ITEMS
        .iter()
        .find(|(_, module, names)| {
            path.strip_prefix(module)
                .and_then(|rest| rest.strip_prefix("::"))
                .and_then(|rest| rest.split("::").next())
                .is_some_and(|name| names.contains(&name))
        })
        .map(|(kind, _, _)| *kind)
}

pub(crate) fn module_kind(path: &str) -> Option<&'static str> {
    MODULES
        .iter()
        .find(|(_, module)| {
            path.strip_prefix(module)
                .is_some_and(|rest| rest.starts_with("::"))
        })
        .map(|(kind, _)| *kind)
}

pub(crate) fn macro_kind(name: &str) -> Option<&'static str> {
    matches!(name, "print" | "println" | "eprint" | "eprintln" | "dbg").then_some(CONSOLE)
}

pub(crate) fn method_kind(name: &str) -> Option<(&'static str, &'static str)> {
    METHODS
        .iter()
        .find(|(_, method, _)| *method == name)
        .map(|(kind, _, path)| (*kind, *path))
}

/// Standard types that are data, though some of their methods perform IO.
pub(crate) fn is_plain_receiver(ty: &str) -> bool {
    matches!(
        ty,
        "std::path::Path"
            | "std::path::PathBuf"
            | "std::time::Instant"
            | "std::time::SystemTime"
            | "tokio::time::Instant"
    )
}
