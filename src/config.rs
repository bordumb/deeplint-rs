use crate::model::{Diagnostic, Severity};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub struct RuleSpec {
    pub id: &'static str,
    pub default: Severity,
    pub scope: &'static str,
    pub rationale: &'static str,
    pub positive: &'static str,
    pub counterexample: &'static str,
    pub improvement: &'static str,
    pub limit: &'static str,
}

macro_rules! rule {
    ($id:literal, $default:expr, $scope:literal, $why:literal, $yes:literal, $no:literal, $change:literal, $limit:literal) => {
        RuleSpec {
            id: $id,
            default: $default,
            scope: $scope,
            rationale: $why,
            positive: $yes,
            counterexample: $no,
            improvement: $change,
            limit: $limit,
        }
    };
}

pub const RULES: &[RuleSpec] = &[
    rule!(
        "forbidden-crate-dependency",
        Severity::Error,
        "Cargo manifest dependencies",
        "A package boundary can be crossed before source imports are reviewed.",
        "A selected core package directly declares a forbidden or unlisted adapter crate.",
        "An allowed dependency or similarly named package is not a violation.",
        "Move the dependency to its owning adapter crate.",
        "A declaration does not prove the dependency is exercised."
    ),
    rule!(
        "forbidden-transitive-crate-dependency",
        Severity::Error,
        "resolved Cargo dependency graph",
        "A package can transitively pull in a prohibited crate through a helper dependency.",
        "A selected core package reaches a forbidden crate through a workspace or external dependency chain.",
        "An unlinked package or inactive optional dependency does not qualify.",
        "Decouple the intermediate crate or gate the dependency behind an adapter feature.",
        "A resolved dependency edge does not prove the transitive API is called at runtime."
    ),
    rule!(
        "forbidden-module-use",
        Severity::Error,
        "resolved Rust use items",
        "A source import can cross an architectural module boundary.",
        "A domain module uses an item from a prohibited or unlisted adapter module.",
        "An allowed import, self-module item, or similarly named module does not match.",
        "Move the use behind the intended boundary.",
        "Only resolved source imports are checked."
    ),
    rule!(
        "module-use-cycle",
        Severity::Advisory,
        "selected internal modules",
        "Mutual source imports can blur responsibility even when Rust compiles.",
        "Two modules import named items from each other.",
        "A glob or unselected edge cannot establish a cycle.",
        "Extract a shared owner for the exchanged behavior.",
        "This is declared coupling, not a runtime call cycle."
    ),
    rule!(
        "module-coupling-hub",
        Severity::Advisory,
        "selected internal modules",
        "A module with both high fan-in and high fan-out concentrates coupling across the crate.",
        "A module is imported by many peers while also importing many peers.",
        "A leaf types module with high fan-in and zero fan-out is not a hub.",
        "Split unrelated responsibilities so callers depend on narrower modules.",
        "Some orchestrator or facade modules legitimately coordinate several peers."
    ),
    rule!(
        "boundary-type-leakage",
        Severity::Error,
        "configured public module boundaries",
        "Exposing adapter or third-party types in public signatures couples callers to internal dependencies.",
        "A public function or struct field in a boundary module exposes a forbidden crate or module type.",
        "A private helper or a domain-owned type does not qualify.",
        "Introduce a domain-owned type or trait at the module boundary.",
        "Only resolved type paths in signatures and public fields are checked."
    ),
    rule!(
        "ambient-global-state",
        Severity::Advisory,
        "non-test library modules",
        "Reading process-global environment, clock, or mutable statics hides inputs and breaks test isolation.",
        "A library module reads std::env::var or declares a shared OnceLock outside bootstrap modules.",
        "A binary CLI entrypoint or configured ambient_allowed_modules entry is exempt.",
        "Inject configuration, clock, or state explicitly through parameters or a context struct.",
        "Some process-wide caches or telemetry registries are intentionally global."
    ),
    rule!(
        "invariant-bypass-pub-fields",
        Severity::Advisory,
        "public structs with validators",
        "Exposing pub fields on a validated struct lets callers construct or mutate invalid states directly.",
        "A pub struct has both pub fields and a fallible constructor or validate method.",
        "A plain DTO without validators or a struct with private or pub(crate) fields is exempt.",
        "Make fields private or pub(crate) and expose read-only accessors.",
        "Wire or serialization DTOs may intentionally keep fields public when validated at ingress."
    ),
    rule!(
        "overbroad-pub-visibility",
        Severity::Advisory,
        "binary targets and configured internal modules",
        "Marking internal items pub obscures the real module boundary and invites unintended coupling.",
        "A binary crate declares pub fn helper or an internal module exposes pub items.",
        "fn main(), trait impls, FFI items, and pub(crate) declarations are exempt.",
        "Narrow visibility to pub(crate), pub(super), or private.",
        "Shared source files compiled into both lib and bin targets may require pub."
    ),
    rule!(
        "wildcard-reexport",
        Severity::Advisory,
        "non-test, non-prelude pub use items",
        "Wildcard re-exports make public API surfaces implicit and can hide unintended symbol exposure.",
        "A module exports pub use inner::* outside a prelude module.",
        "Explicit pub use lists and curated prelude modules are exempt.",
        "List the intentionally re-exported symbols explicitly.",
        "Curated prelude modules may legitimately re-export a glob."
    ),
    rule!(
        "facade-boundary-bypass",
        Severity::Error,
        "configured facade boundaries",
        "Importing internal submodules directly bypasses the facade module intended to own the contract.",
        "An external module imports a deep submodule beneath a configured facade.",
        "Imports inside the facade subtree or imports of items re-exported by the facade are exempt.",
        "Import through the facade module and re-export the needed item if it belongs to the contract.",
        "Only resolved source imports are checked."
    ),
    rule!(
        "non-additive-feature",
        Severity::Advisory,
        "feature-gated items and compile_error guards",
        "Cargo features are unified additively across a workspace; negated or mutually exclusive features break unification.",
        "Code uses #[cfg(not(feature = \"a\"))] or gates compile_error! on two features together.",
        "Additive #[cfg(feature = \"a\")] and target-OS negations are exempt.",
        "Model alternative backends as additive opt-in types or runtime configuration.",
        "Binary-only feature switches may intentionally be mutually exclusive."
    ),
    rule!(
        "workspace-dependency-drift",
        Severity::Advisory,
        "workspace Cargo manifests and feature gates",
        "Divergent dependency specs or undeclared feature names cause duplicate compilation and dead cfg branches.",
        "Two workspace members pin different versions/default-features, bypass [workspace.dependencies], or gate on an undeclared feature.",
        "Members using workspace = true or matching specs and declared features are exempt.",
        "Align dependency declarations via [workspace.dependencies] and declare all checked features.",
        "Intentional multi-version coexistence or cfg flags set by build scripts may explain a finding."
    ),
    rule!(
        "opaque-library-error",
        Severity::Advisory,
        "public library function signatures",
        "Returning anyhow::Result or Box<dyn Error> from a library hides structured variants from callers.",
        "A public library function returns anyhow::Result or Result<_, Box<dyn Error>>.",
        "Binary CLI functions and typed error enums are exempt.",
        "Return a concrete error enum that callers can match on.",
        "Application-internal helper crates may intentionally use an opaque error type."
    ),
    rule!(
        "library-panic-surface",
        Severity::Advisory,
        "non-test library functions",
        "Panicking on bad input or a failed operation denies callers the chance to handle it.",
        "A library function unwraps a parse or read, compares floats with partial_cmp().unwrap(), or calls todo!().",
        "expect() that states an invariant or names a constant, lock poisoning, literal inputs, documented # Panics, tests and binaries are exempt.",
        "Return an error for bad input; state why an internal invariant holds in expect().",
        "A stated invariant is taken at its word; syntax cannot prove it."
    ),
    rule!(
        "silent-fallback",
        Severity::Advisory,
        "non-test functions",
        "A failed parse, decode or read that becomes an ordinary value looks like real data to every caller.",
        "price.parse().unwrap_or(0.0), Err(_) => 0, or filter_map(|r| r.parse().ok()).",
        "Returning None or an error, logging, a boolean probe, and a comment or doc that explains the failure are exempt.",
        "Return or record the failure, and keep absent input distinct from malformed input.",
        "Only standard and common data-format calls are recognized; an if-let without else and workspace functions are not."
    ),
    rule!(
        "discarded-effect-result",
        Severity::Advisory,
        "configured effectful callees",
        "Discarding the result of a commit or publication call hides failures from callers.",
        "Code discards a configured callee with let _ = commit() or commit().ok().",
        "Propagating or matching on the returned Result is exempt.",
        "Handle or return the error outcome explicitly so callers observe failure.",
        "Method calls and errors ignored by a branch are not seen. Best-effort cleanup may ignore errors on purpose."
    ),
    rule!(
        "unsafe-outside-allowed-modules",
        Severity::Advisory,
        "non-test unsafe blocks and declarations",
        "Quarantining unsafe code into dedicated modules with SAFETY comments keeps soundness audits bounded.",
        "Non-test code uses unsafe outside unsafe_allowed_modules or without an adjacent // SAFETY: comment.",
        "Code inside an allowed module with an adjacent // SAFETY: comment is exempt.",
        "Move the unsafe operation into a dedicated module and document the upheld safety invariant.",
        "A SAFETY comment is a review prompt, not proof of soundness."
    ),
    rule!(
        "blocking-in-async",
        Severity::Advisory,
        "async functions and async blocks",
        "Calling blocking OS I/O or thread sleep directly inside async code can stall executor worker threads.",
        "An async fn directly calls std::fs::read_to_string or std::thread::sleep.",
        "Synchronous functions or calls wrapped in spawn_blocking are exempt.",
        "Use async I/O or offload blocking work to spawn_blocking.",
        "Short blocking operations on dedicated or single-threaded executors may be acceptable."
    ),
    rule!(
        "forbidden-call-path",
        Severity::Advisory,
        "configured static call-path policies",
        "A caller reaching a prohibited target across helper layers can violate runtime or architectural invariants.",
        "A configured source function reaches a configured target function via statically resolved calls.",
        "A caller with no resolved path to the target does not qualify.",
        "Break the call chain by injecting a boundary adapter or moving the work off the restricted path.",
        "Static call paths do not prove runtime reachability or latency."
    ),
    rule!(
        "sans-io-boundary",
        Severity::Error,
        "modules named in sans_io_policies",
        "Logic that performs IO, reads the clock or waits needs a real environment to run and test.",
        "A core function calls Instant::now(), names a TcpStream, is async, or calls a helper that reads a file.",
        "Plain data such as SocketAddr, an Instant or generator passed in, and generic Read or Write are not IO.",
        "Take data, time and randomness as input and return effects for the caller to perform.",
        "Types are read from syntax, so some method calls, macros and unlisted external crates are not traced."
    ),
    rule!(
        "restricted-use",
        Severity::Error,
        "operations named in restricted_uses",
        "A shortcut around the module that owns an operation compiles and passes tests, so the design erodes unnoticed.",
        "Code outside the storage module writes a file when only storage may use std::fs.",
        "The owning modules, tests and written exceptions may use the operation.",
        "Call the module that owns the operation, or record an exception with its reason.",
        "Types are read from syntax; use a .method entry where the type of a receiver is not written nearby."
    ),
    rule!(
        "disabled-guardrail",
        Severity::Advisory,
        "crate-wide lint allows, [lints] inheritance and nested Clippy configuration",
        "A check that is switched off for a whole crate still looks active in the workspace configuration.",
        "A crate root allows a lint the workspace denies, skips the workspace lints, or has a clippy.toml that drops root bans.",
        "An allow with a reason, an allow on one item, and lints the workspace does not deny are fine.",
        "Narrow the allow to the items that need it, give a reason, or restore the shared configuration.",
        "Attribute reasons need Rust 1.81; command-line lint flags are not visible."
    ),
    rule!(
        "kitchen-sink-trait",
        Severity::Advisory,
        "Rust trait definitions",
        "Oversized traits force every implementation and test double to implement unrelated capabilities.",
        "A trait declares at least the configured threshold of required methods.",
        "A focused trait with fewer required methods is exempt.",
        "Split the trait along caller-facing capabilities so consumers depend only on what they use.",
        "Cohesive protocol or visitor traits may intentionally declare many methods."
    ),
    rule!(
        "test-isolation-hazard",
        Severity::Advisory,
        "integration tests and #[cfg(test)] modules",
        "Mutating process-global state or sharing hardcoded temp paths causes flaky, order-dependent tests.",
        "A test calls std::env::set_var, uses /tmp/, declares a mutable static, or uses bare #[ignore].",
        "Tests using tempfile::TempDir, isolated state, or #[ignore = \"reason\"] are exempt.",
        "Use per-test temporary directories, injected configuration, and documented ignore reasons.",
        "Explicitly serialized integration tests may intentionally mutate process state."
    ),
    rule!(
        "long-function",
        Severity::Advisory,
        "Rust functions and methods",
        "A long span can hide separable caller-facing steps.",
        "A function spans at least 60 physical lines.",
        "A 59-line function remains below the threshold.",
        "Name and extract a cohesive step when it clarifies callers.",
        "Length alone does not prove poor design."
    ),
    rule!(
        "deep-nesting",
        Severity::Advisory,
        "Rust function bodies",
        "Deep control flow makes a decision path harder to review.",
        "A function reaches depth four in decisions or loops.",
        "Three levels or transparent expressions do not qualify.",
        "Name a decision or return early when it clarifies the invariant.",
        "Some nested checks are best audited together."
    ),
    rule!(
        "stringly-lifecycle",
        Severity::Advisory,
        "structs with lifecycle fields",
        "Text status and optional fields can permit invalid combinations.",
        "A status String and two Option fields are paired with two status literals.",
        "An ordinary name String with optional metadata is excluded.",
        "Parse into an enum carrying variant-specific data.",
        "A validated wire or storage DTO may intentionally use this shape."
    ),
    rule!(
        "error-string-erasure",
        Severity::Advisory,
        "public library results",
        "Converting an error to text can erase causes and partial outcomes.",
        "A public Result<_, String> function propagates an error converted with to_string.",
        "A CLI presentation function prints an error.",
        "Return a structured error or result carrying the partial outcome.",
        "Text is appropriate at presentation boundaries."
    ),
    rule!(
        "pass-through-wrapper",
        Severity::Advisory,
        "public free and inherent functions",
        "A forwarding layer may add no behavior for callers.",
        "A public wrapper directly returns a call with exactly forwarded parameters.",
        "A wrapper validates or transforms an argument.",
        "Use the target directly or give the wrapper a real contract.",
        "Compatibility facades may intentionally remain."
    ),
    rule!(
        "hot-path-collection-scan",
        Severity::Advisory,
        "configured hot paths",
        "Scanning history can make one request grow with prior work.",
        "A named authorization function iterates its history parameter.",
        "A keyed lookup does not iterate the collection.",
        "Measure growth and consider a reconciled index if needed.",
        "A source scan is not a measured latency or complexity bound."
    ),
    rule!(
        "function-similarity",
        Severity::Advisory,
        "selected production functions",
        "An agent can independently rebuild logic it did not know existed.",
        "Two bodies of at least 8 statements, counted inside loops and branches too, retain the same structure after local renaming.",
        "A shared match shape with different operations is not enough.",
        "Compare callers and tests, then choose one owner when behavior is shared.",
        "Independent replay and distinct boundary contracts can justify duplication."
    ),
    rule!(
        "committed-outcome-erasure",
        Severity::Advisory,
        "configured transport outcome branches",
        "A post-commit publication failure must not hide a structured receipt from callers.",
        "A named export error branch returns only an error.",
        "A structured result includes the receipt in the failure variant.",
        "Return the receipt and publication status as data across the transport.",
        "The policy asserts post-commit meaning; syntax does not prove commit order."
    ),
    rule!(
        "request-history-scan-path",
        Severity::Advisory,
        "configured request-to-scanner call paths",
        "A request that reaches a full-history scanner may grow with accumulated records.",
        "A named request reaches a named full-history scanner through resolved calls.",
        "A keyed lookup without a path to the scanner does not qualify.",
        "Measure decoded records at increasing history sizes before changing the path.",
        "The policy asserts scanner meaning; the tool does not measure latency."
    ),
    rule!(
        "boolean-state-machine",
        Severity::Advisory,
        "non-test structs with multiple mutated boolean flags",
        "Tracking lifecycle phases across independent boolean flags allows invalid combinations that an enum would rule out.",
        "A struct declares three or more bool or AtomicBool fields and module functions mutate at least two of them.",
        "A CLI/Deserialize config struct or immutable fact struct whose booleans are set once at construction is exempt.",
        "Replace mutually dependent lifecycle flags with a state enum carrying variant-specific data.",
        "Orthogonal runtime toggles that vary independently may legitimately remain separate booleans."
    ),
    rule!(
        "wildcard-internal-enum-match",
        Severity::Advisory,
        "non-test match expressions over workspace-defined enums",
        "A catch-all wildcard arm on an internal enum silences compiler exhaustiveness checks when new variants are added.",
        "A match over a workspace enum handles two or more variants and falls back to _ while omitting remaining variants.",
        "Exhaustive matches, single-variant extractors, #[non_exhaustive] enums, *Error enums, and external enums are exempt.",
        "Match every workspace enum variant explicitly so future variants are checked at every dispatch site.",
        "Intentional default fallbacks over broad internal catalogs may retain an explicit wildcard."
    ),
    rule!(
        "weak-test-assertion",
        Severity::Advisory,
        "test functions in integration tests and #[cfg(test)] modules",
        "Tests without assertions, uninspected .is_err() checks, or tautologies can pass while the guarded behavior is broken.",
        "A #[test] only calls unwrap(), checks foo().is_err() without inspecting the error, or asserts x.len() >= 0.",
        "Tests delegating to assertion helpers, matching specific error variants, or marked #[should_panic] are exempt.",
        "Assert concrete output properties and match specific expected error variants or codes.",
        "Intentional smoke tests that only verify non-panicking construction may be retained or ignored per file."
    ),
    rule!(
        "micro-helper-duplication",
        Severity::Advisory,
        "small production free functions across distinct modules",
        "Agents frequently re-invent 3-to-7-statement utility helpers per file instead of reusing an existing workspace helper.",
        "Two free functions in different modules have identical normalized syntax below function-similarity's 8-statement floor.",
        "Same-module helpers, &self methods, trait impls, 1-2 statement wrappers, and helpers with differing calls are exempt.",
        "Extract or reuse one shared utility helper when both sites own the same representation rule.",
        "Deliberately decoupled crates or independent boundary parsers may keep separate small helpers."
    ),
];

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    pub(crate) analysis: Analysis,
    #[serde(default)]
    pub(crate) rules: BTreeMap<String, String>,
    #[serde(default)]
    pub(crate) review: Review,
    #[serde(default)]
    pub(crate) crate_policies: Vec<CratePolicy>,
    #[serde(default)]
    pub(crate) transitive_crate_policies: Vec<TransitiveCratePolicy>,
    #[serde(default)]
    pub(crate) module_policies: Vec<ModulePolicy>,
    #[serde(default)]
    pub(crate) type_boundary_policies: Vec<TypeBoundaryPolicy>,
    #[serde(default)]
    pub(crate) facade_policies: Vec<FacadePolicy>,
    #[serde(default)]
    pub(crate) hot_path_policies: Vec<HotPathPolicy>,
    #[serde(default)]
    pub(crate) outcome_policies: Vec<OutcomePolicy>,
    #[serde(default)]
    pub(crate) history_path_policies: Vec<HistoryPathPolicy>,
    #[serde(default)]
    pub(crate) call_path_policies: Vec<CallPathPolicy>,
    #[serde(default)]
    pub(crate) sans_io_policies: Vec<SansIoPolicy>,
    #[serde(default, rename = "restricted_uses")]
    pub(crate) restricted_use_policies: Vec<RestrictedUsePolicy>,
    #[serde(default)]
    pub(crate) effect_result_policies: Vec<EffectResultPolicy>,
    #[serde(default)]
    pub(crate) per_file_ignores: BTreeMap<String, Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Analysis {
    pub target: Option<String>,
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default = "yes")]
    pub default_features: bool,
}

impl Default for Analysis {
    fn default() -> Self {
        Self {
            target: None,
            features: Vec::new(),
            default_features: true,
        }
    }
}

fn yes() -> bool {
    true
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Review {
    #[serde(default)]
    pub compatibility_facades: Vec<String>,
    #[serde(default)]
    pub independent_similarity_pairs: Vec<[String; 2]>,
    #[serde(default)]
    pub ambient_allowed_modules: Vec<String>,
    #[serde(default)]
    pub internal_modules: Vec<String>,
    #[serde(default)]
    pub unsafe_allowed_modules: Vec<String>,
    #[serde(default)]
    pub allowed_macros: Vec<String>,
    pub module_hub_fan_in: Option<usize>,
    pub module_hub_fan_out: Option<usize>,
    pub kitchen_sink_trait_methods: Option<usize>,
    pub boolean_state_fields: Option<usize>,
    pub wildcard_enum_max_variants: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CratePolicy {
    pub name: String,
    pub packages: Vec<String>,
    #[serde(default)]
    pub forbidden: Vec<String>,
    #[serde(default)]
    pub allowed: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransitiveCratePolicy {
    pub name: String,
    pub packages: Vec<String>,
    pub forbidden: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModulePolicy {
    pub name: String,
    pub modules: Vec<String>,
    #[serde(default)]
    pub forbidden: Vec<String>,
    #[serde(default)]
    pub allowed: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TypeBoundaryPolicy {
    pub name: String,
    pub modules: Vec<String>,
    pub forbidden: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FacadePolicy {
    pub name: String,
    pub facade: String,
    #[serde(default)]
    pub internal_prefixes: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HotPathPolicy {
    pub name: String,
    pub functions: Vec<String>,
    pub collections: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutcomePolicy {
    pub name: String,
    pub functions: Vec<String>,
    pub outcome_fields: Vec<String>,
    pub receipt_fields: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HistoryPathPolicy {
    pub name: String,
    pub requests: Vec<String>,
    pub scanners: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CallPathPolicy {
    pub name: String,
    pub from: Vec<String>,
    pub to: Vec<String>,
    #[serde(default)]
    pub reason: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SansIoPolicy {
    #[serde(default = "sans_io_name")]
    pub name: String,
    pub modules: Vec<String>,
    /// Crates, modules or items to treat as IO besides the built-in ones.
    #[serde(default)]
    pub forbidden: Vec<String>,
    /// IO this core may use, and functions or modules not to look into.
    #[serde(default)]
    pub allowed: Vec<String>,
    #[serde(default)]
    pub allow_async: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestrictedUsePolicy {
    pub name: String,
    /// Paths, or `.method` for a method of any type.
    pub uses: Vec<String>,
    /// The modules that may use them.
    #[serde(default)]
    pub only_in: Vec<String>,
    /// Where to look; the whole workspace when empty.
    #[serde(default)]
    pub modules: Vec<String>,
    pub reason: String,
    #[serde(default)]
    pub exceptions: Vec<UseException>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UseException {
    /// A module, function or type.
    #[serde(rename = "in")]
    pub within: String,
    pub reason: String,
}

fn sans_io_name() -> String {
    "sans-IO core".to_string()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EffectResultPolicy {
    pub name: String,
    pub callees: Vec<String>,
}

impl Config {
    pub fn load(root: &Path) -> Result<Self, Diagnostic> {
        let path = root.join("deeplint.toml");
        let content = match std::fs::read_to_string(&path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => {
                return Err(Diagnostic::new(
                    "config-read",
                    error.to_string(),
                    Some("deeplint.toml".into()),
                ));
            }
        };
        let config: Self = toml::from_str(&content).map_err(|error| {
            let error = error.to_string();
            let error = error.trim_end();
            Diagnostic::new(
                "config-parse",
                format!("{error}\nSee `deeplint-rs skills configure-rules` for the settings."),
                Some("deeplint.toml".into()),
            )
        })?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), Diagnostic> {
        validate_features(&self.analysis.features)?;
        validate_rules(&self.rules)?;
        validate_policies(self)?;
        validate_review(&self.review)?;
        validate_ignores(&self.per_file_ignores)
    }

    pub fn severity(&self, rule: &str) -> Severity {
        self.rules
            .get(rule)
            .and_then(|v| Severity::parse(v))
            .unwrap_or_else(|| {
                RULES
                    .iter()
                    .find(|entry| entry.id == rule)
                    .map_or(Severity::Advisory, |entry| entry.default)
            })
    }

    pub fn ignored(&self, rule: &str, path: &str) -> bool {
        self.per_file_ignores
            .iter()
            .any(|(pattern, rules)| rules.iter().any(|r| r == rule) && glob_match(pattern, path))
    }

    pub fn analysis(&self) -> &Analysis {
        &self.analysis
    }

    pub fn review(&self) -> &Review {
        &self.review
    }

    pub fn hot_path_policies(&self) -> &[HotPathPolicy] {
        &self.hot_path_policies
    }

    pub fn outcome_policies(&self) -> &[OutcomePolicy] {
        &self.outcome_policies
    }

    pub fn history_path_policies(&self) -> &[HistoryPathPolicy] {
        &self.history_path_policies
    }

    pub fn call_path_policies(&self) -> &[CallPathPolicy] {
        &self.call_path_policies
    }

    pub fn sans_io_policies(&self) -> &[SansIoPolicy] {
        &self.sans_io_policies
    }

    pub fn restricted_use_policies(&self) -> &[RestrictedUsePolicy] {
        &self.restricted_use_policies
    }

    pub fn effect_result_policies(&self) -> &[EffectResultPolicy] {
        &self.effect_result_policies
    }
}

pub fn valid_feature(feature: &str) -> bool {
    !feature.is_empty()
        && feature.split('/').count() <= 2
        && feature.split('/').all(|part| {
            !part.is_empty()
                && part.chars().all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '_' | '-' | '+')
                })
        })
}

fn glob_match(pattern: &str, path: &str) -> bool {
    if let Some((before, after)) = pattern.split_once('*') {
        path.starts_with(before) && path.ends_with(after)
    } else {
        pattern == path
    }
}

fn validate_features(features: &[String]) -> Result<(), Diagnostic> {
    let mut seen = BTreeSet::new();
    for feature in features {
        if !valid_feature(feature) || !seen.insert(feature) {
            return Err(Diagnostic::new(
                "invalid-feature",
                format!("analysis.features contains invalid or duplicate feature {feature:?}"),
                Some("deeplint.toml".into()),
            ));
        }
    }
    Ok(())
}

fn validate_rules(rules: &BTreeMap<String, String>) -> Result<(), Diagnostic> {
    for (name, value) in rules {
        if !RULES.iter().any(|rule| rule.id == name) {
            return Err(Diagnostic::new(
                "unknown-rule",
                format!("rules.{name}: unknown rule"),
                Some("deeplint.toml".into()),
            ));
        }
        if Severity::parse(value).is_none() {
            return Err(Diagnostic::new(
                "invalid-severity",
                format!("rules.{name} = {value:?}; allowed: error, advisory, off"),
                Some("deeplint.toml".into()),
            ));
        }
    }
    Ok(())
}

fn validate_policy(
    name: &str,
    first: &[String],
    second: &[String],
    seen: &mut BTreeSet<String>,
) -> Result<(), Diagnostic> {
    if name.trim().is_empty()
        || first.is_empty()
        || second.is_empty()
        || first
            .iter()
            .chain(second)
            .any(|part| part.trim().is_empty())
        || !seen.insert(name.to_string())
    {
        return Err(Diagnostic::new(
            "invalid-policy",
            format!("policy {name:?} needs a unique nonempty name and nonempty lists"),
            Some("deeplint.toml".into()),
        ));
    }
    Ok(())
}

fn validate_allow_or_forbid_policy(
    name: &str,
    subjects: &[String],
    forbidden: &[String],
    allowed: &[String],
    seen: &mut BTreeSet<String>,
) -> Result<(), Diagnostic> {
    let has_rule = !forbidden.is_empty() || !allowed.is_empty();
    let any_blank = subjects
        .iter()
        .chain(forbidden)
        .chain(allowed)
        .any(|part| part.trim().is_empty());
    if name.trim().is_empty()
        || subjects.is_empty()
        || !has_rule
        || any_blank
        || !seen.insert(name.to_string())
    {
        return Err(Diagnostic::new(
            "invalid-policy",
            format!(
                "policy {name:?} needs a unique nonempty name, subjects, and forbidden or allowed lists"
            ),
            Some("deeplint.toml".into()),
        ));
    }
    Ok(())
}

fn validate_policies(config: &Config) -> Result<(), Diagnostic> {
    let mut names = BTreeSet::new();
    validate_boundary_policies(config, &mut names)?;
    validate_behavioral_policies(config, &mut names)
}

/// The name is optional, so only the paths need checking.
fn validate_sans_io_policies(policies: &[SansIoPolicy]) -> Result<(), Diagnostic> {
    let is_valid = |policy: &&SansIoPolicy| {
        let listed = [&policy.modules, &policy.forbidden, &policy.allowed];
        !policy.modules.is_empty() && listed.into_iter().flatten().all(|p| !p.trim().is_empty())
    };
    match policies.iter().find(|policy| !is_valid(policy)) {
        None => Ok(()),
        Some(policy) => Err(Diagnostic::new(
            "invalid-policy",
            format!(
                "sans-IO policy {:?} needs modules and no empty paths",
                policy.name
            ),
            Some("deeplint.toml".into()),
        )),
    }
}

fn validate_restricted_uses(
    policies: &[RestrictedUsePolicy],
    names: &mut BTreeSet<String>,
) -> Result<(), Diagnostic> {
    for policy in policies {
        let scope = [policy.only_in.as_slice(), &policy.modules].concat();
        validate_policy(&policy.name, &policy.uses, &scope, names)?;
        let exceptions = policy.exceptions.iter();
        let has_blank = exceptions
            .flat_map(|exception| [&exception.within, &exception.reason])
            .chain([&policy.reason])
            .any(|text| text.trim().is_empty());
        if has_blank {
            return Err(Diagnostic::new(
                "invalid-policy",
                format!(
                    "restricted use {:?} and each of its exceptions need a reason",
                    policy.name
                ),
                Some("deeplint.toml".into()),
            ));
        }
    }
    Ok(())
}

fn validate_boundary_policies(
    config: &Config,
    names: &mut BTreeSet<String>,
) -> Result<(), Diagnostic> {
    for policy in &config.crate_policies {
        validate_allow_or_forbid_policy(
            &policy.name,
            &policy.packages,
            &policy.forbidden,
            &policy.allowed,
            names,
        )?;
    }
    for policy in &config.transitive_crate_policies {
        validate_policy(&policy.name, &policy.packages, &policy.forbidden, names)?;
    }
    for policy in &config.module_policies {
        validate_allow_or_forbid_policy(
            &policy.name,
            &policy.modules,
            &policy.forbidden,
            &policy.allowed,
            names,
        )?;
    }
    validate_sans_io_policies(&config.sans_io_policies)?;
    validate_restricted_uses(&config.restricted_use_policies, names)?;
    for policy in &config.type_boundary_policies {
        validate_policy(&policy.name, &policy.modules, &policy.forbidden, names)?;
    }
    for policy in &config.facade_policies {
        let blank_prefix = policy
            .internal_prefixes
            .iter()
            .any(|part| part.trim().is_empty());
        if policy.name.trim().is_empty()
            || policy.facade.trim().is_empty()
            || blank_prefix
            || !names.insert(policy.name.clone())
        {
            return Err(Diagnostic::new(
                "invalid-policy",
                format!(
                    "facade policy {:?} needs a unique nonempty name and facade",
                    policy.name
                ),
                Some("deeplint.toml".into()),
            ));
        }
    }
    Ok(())
}

fn validate_behavioral_policies(
    config: &Config,
    names: &mut BTreeSet<String>,
) -> Result<(), Diagnostic> {
    for policy in &config.hot_path_policies {
        validate_policy(&policy.name, &policy.functions, &policy.collections, names)?;
    }
    for policy in &config.outcome_policies {
        validate_policy(
            &policy.name,
            &policy.functions,
            &policy.outcome_fields,
            names,
        )?;
        if policy.receipt_fields.is_empty()
            || policy
                .receipt_fields
                .iter()
                .any(|field| field.trim().is_empty())
        {
            return Err(Diagnostic::new(
                "invalid-policy",
                format!("outcome policy {:?} needs receipt_fields", policy.name),
                Some("deeplint.toml".into()),
            ));
        }
    }
    for policy in &config.history_path_policies {
        validate_policy(&policy.name, &policy.requests, &policy.scanners, names)?;
    }
    for policy in &config.call_path_policies {
        validate_policy(&policy.name, &policy.from, &policy.to, names)?;
    }
    for policy in &config.effect_result_policies {
        if policy.name.trim().is_empty()
            || policy.callees.is_empty()
            || policy.callees.iter().any(|c| c.trim().is_empty())
            || !names.insert(policy.name.clone())
        {
            return Err(Diagnostic::new(
                "invalid-policy",
                format!(
                    "effect result policy {:?} needs a unique nonempty name and callees",
                    policy.name
                ),
                Some("deeplint.toml".into()),
            ));
        }
    }
    Ok(())
}

fn validate_review(review: &Review) -> Result<(), Diagnostic> {
    for pair in &review.independent_similarity_pairs {
        if pair[0].trim().is_empty() || pair[1].trim().is_empty() || pair[0] == pair[1] {
            return Err(Diagnostic::new(
                "invalid-similarity-pair",
                "similarity pair needs two distinct nonempty names",
                Some("deeplint.toml".into()),
            ));
        }
    }
    if review.module_hub_fan_in == Some(0) || review.module_hub_fan_out == Some(0) {
        return Err(Diagnostic::new(
            "invalid-review-threshold",
            "module_hub_fan_in and module_hub_fan_out must be positive integers",
            Some("deeplint.toml".into()),
        ));
    }
    if review.kitchen_sink_trait_methods == Some(0) {
        return Err(Diagnostic::new(
            "invalid-review-threshold",
            "kitchen_sink_trait_methods must be a positive integer",
            Some("deeplint.toml".into()),
        ));
    }
    if review.boolean_state_fields == Some(0) || review.wildcard_enum_max_variants == Some(0) {
        return Err(Diagnostic::new(
            "invalid-review-threshold",
            "boolean_state_fields and wildcard_enum_max_variants must be positive integers",
            Some("deeplint.toml".into()),
        ));
    }
    Ok(())
}

fn validate_ignores(ignores: &BTreeMap<String, Vec<String>>) -> Result<(), Diagnostic> {
    for (pattern, rules) in ignores {
        if pattern.starts_with('/')
            || pattern.contains("..")
            || rules
                .iter()
                .any(|name| !RULES.iter().any(|rule| rule.id == name))
        {
            return Err(Diagnostic::new(
                "invalid-ignore",
                format!("invalid per_file_ignores entry {pattern:?}"),
                Some("deeplint.toml".into()),
            ));
        }
    }
    Ok(())
}
