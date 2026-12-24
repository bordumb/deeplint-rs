# deeplint-rs initial specification

deeplint-rs is a Rust command-line tool that gives coding agents source evidence and review guidance about workspace architecture and readability. Its implementation is written in Rust. It analyzes Cargo manifests and Rust source without compiling or executing the target project. A finding is a reviewable claim supported by source locations; a diagnostic explains why some requested evidence could not be analyzed. A run may contain both.

This is a Rust design, not a translation of deeplint-py's Python checks. Cargo package dependencies, Rust module paths, re-exports, conditional compilation and macros determine what a source-level conclusion can mean. The first release reports declared structure and bounded source-level maintainability signals only. Runtime calls, test coverage, dead code and health scores require a separately specified observation contract.

Design inputs include `capgate/AGENTS.md` and `capgate/docs/specs/0011_refactoring_rules.md`. They describe costly failures involving partial results after committed actions, repeated history scans, stringly typed lifecycle state, error-string transport, duplicated decisions, shallow wrappers and tests that cannot run independently. The rules below aim to point a reviewer to evidence without claiming that syntax alone proves a transaction safe or a refactor correct.

## Acceptance criteria

Exercise the installed `deeplint-rs` binary against disposable Cargo workspaces. Test each rule with a minimal positive case and a plausible counterexample; assert rule identity, source position, evidence and review guidance.

| Scenario | Expected result |
| --- | --- |
| Two workspace crates declare a disallowed dependency, while a similarly named crate is allowed. | One `forbidden-crate-dependency` finding at the manifest entry, with policy, dependency kind, Cargo package identity and rename when present. No prefix false positive. |
| A source module imports from a forbidden sibling through `super`, while a similarly named allowed module is used. | One `forbidden-module-use` finding at the `use` item with resolved source and destination and the named policy. |
| Two modules import named items from each other. A third `use` is a glob whose destination cannot be resolved to one module. | One `module-use-cycle` finding with an ordered closed witness and sites for its edges. The glob does not create an invented edge. |
| The same module declarations are scanned with two selected feature sets, one of which excludes a `#[cfg(feature = "extra")]` import. | Findings and their recorded analysis context reflect the active feature set. A disabled item creates no edge. |
| A function spans 59 physical lines and another spans 60; both reach control-flow depth four. | Both get `deep-nesting`; only the latter gets `long-function`. Their default text and NDJSON messages state what to inspect, when a change helps the caller and when keeping the code is reasonable. |
| A macro invocation, an unreadable selected file and a readable file with a finding coexist. | Preserve the readable finding. Emit diagnostics for the unreadable file and any macro evidence gap relevant to a requested rule. The summary is partial and the exit status is 2. |
| A Cargo workspace has renamed dependencies, `src/lib.rs`, `src/main.rs`, an integration test target and an external path dependency. | Cargo identities and target kinds remain distinct. External source is not silently treated as workspace source. |
| Run with one and then several analysis workers. | NDJSON bytes, exit status and saved source locations are identical. |
| A rule is set to `off`, then to `error`; a malformed severity is configured. | The disabled rule produces no finding; promotion changes the finding and exit status; the malformed setting produces a diagnostic identifying the key, value and allowed choices. |
| A struct has `status: String` and two optional fields whose validity depends on that status; another struct has an unrelated `name: String` and optional metadata. | `stringly-lifecycle` identifies the first struct, its fields and the status literals used with it. No finding for the ordinary metadata struct. |
| A public library operation converts an error to a string inside its result path; a CLI prints an error at its presentation boundary. | `error-string-erasure` identifies the conversion and result signature only in the library operation. It asks whether callers need the variant or a partial outcome. |
| A public function only forwards its parameters to another function; another wrapper validates a value or owns a transaction boundary before calling. | `pass-through-wrapper` reports the exact forwarding path for the first function and exempts the behavior-bearing wrapper. |
| A configured hot-path function scans an entire history collection and another function reads one keyed entry. | `hot-path-collection-scan` reports the collection and scan site for the first function. It asks for measured scaling rather than asserting a complexity bound from syntax alone. |
| Two production functions in different crates implement the same sequence with renamed locals; two others share a standard `match` shape but call different operations. | `function-similarity` reports one pair for the first case, with both locations, score and matching structure. It does not report the second pair. A copied test fixture is outside the default population. |

## First release

| Entry point | Contract |
| --- | --- |
| `deeplint-rs check [PATH ...]` | Analyze a Cargo package or workspace, defaulting to the current directory. Paths may select workspace manifests, package roots or Rust source files. |
| `deeplint-rs explain RULE` | Show a rule's scope, default severity, evidence, rationale, positive example, counterexample, possible improvement and limits without opening a project. |
| `deeplint-rs check --format ndjson` | Write deterministic UTF-8 records to stdout for agents and CI. |

The binary and its analysis engine are Rust. Cargo may be invoked as a subprocess for project metadata, but target build scripts, tests and binaries are not run. A scan leaves `Cargo.lock` as it was: if Cargo has to create or update it to read the metadata, the earlier state is put back. The supported input is an ordinary Cargo workspace with local Rust source and manifests. A source file may belong to several targets; analyze each target context separately and deduplicate only identical findings with identical evidence. A file that cannot be assigned to any target produces a diagnostic. `--jobs N` accepts a positive integer; `1` is serial.

## Analysis model

1. Locate the selected manifest and workspace root using Cargo metadata. Parse `Cargo.toml` and configuration at the boundary into typed values. Keep package identity (`name`, version, manifest path), dependency identity, target kind, module identity and source location separate. A renamed dependency's source spelling and Cargo package identity are both retained.
2. Analyze the requested Cargo context: target triple, selected packages, target kinds, default features and explicitly selected features. Record that context in the summary and each finding's evidence. When a `cfg` expression cannot be decided from this context, mark its evidence unavailable instead of treating the item as active or inactive. Do not claim one feature context represents all builds.
3. Build a module inventory from crate roots, inline `mod` items, ordinary out-of-line modules and literal `#[path = "..."]` declarations. Module identity is crate target plus module path, not filename: inline modules can share a file, and library and binary targets can have different module trees. Resolve `crate`, `self` and `super` relative to the containing module. Track `use` trees, aliases, and literal `pub use` as declared edges. Preserve the original site for each edge.
4. Resolve only destinations supported by the module and item inventory. A `use` of an item in a module contributes a module edge to the owning module. A glob import or unresolved external path does not create a guessed internal edge. `include!`, generated source, procedural macro expansion and macro-generated declarations are outside the first-release source inventory. Report a bounded diagnostic when their absence could affect a requested rule. A `macro_rules!` definition alone does not generate declarations and does not make a run partial; a module-level macro invocation may. Do not turn uncertainty into a positive finding or a claim of absence.
5. Parse selected readable files once and share syntax positions, module facts, control-flow spans and function bodies across rules. Never execute target source. Retain findings from successfully parsed files when another file fails. The domain graph and rule evaluation consume typed facts without filesystem or Cargo calls; adapters own I/O and syntax conversion.
6. Order records by workspace-relative slash-separated path, one-based line and column, then rule or diagnostic code, with stable content tie-breaks. Independent workers must produce byte-identical output.

An import edge points from the module containing `use` to the module that owns the imported item. It is a declared source dependency, not an observed call. A Cargo dependency edge points from the declaring package to the depended-on package. Keep these graph types distinct. Package and module names are matched by segments, so `shop::domain` does not match `shop::domain_tools`.

## Rules

| Rule | Default | Trigger and evidence |
| --- | --- | --- |
| `forbidden-crate-dependency` | `error` when a policy matches | A selected package declares a direct normal, build or dev dependency prohibited by a named policy. Anchor at the manifest entry. Include declaring and destination Cargo package identities, dependency kind, rename, optional status and active target/feature context. No transitive inference. |
| `forbidden-module-use` | `error` when a policy matches | A resolved `use` or `pub use` from a selected module enters a prohibited module prefix, in the workspace, `std` or another crate. Anchor at the import. Include the policy, importer, resolved destination and original path. Type-only distinctions from Python do not apply. |
| `module-use-cycle` | `advisory` | Emit one finding per strongly connected component of at least two selected internal modules connected by resolved `use` edges. Provide a real closed path and one import site for each edge. Ignore self-edges and unknown destinations. This is a coupling review, not a Rust compilation failure. |
| `long-function` | `advisory` | A function, method or free function body and signature span at least 60 physical source lines. Include owner, start line, end line and inclusive line count. Exclude attributes and trailing standalone comments; include intervening blank and comment lines. Analyze nested functions independently. |
| `deep-nesting` | `advisory` | A function body reaches four or more nested statement-level `if`, `else if`, `match`, `for`, `while` or `loop` constructs. Include owner, maximum depth and the ordered construct path. `else if` replaces the preceding decision at the same depth; match arms inherit their `match` depth. Closures and nested functions start their own depth. Expressions, `?`, `await`, `unsafe` and macro token bodies add no depth. |
| `stringly-lifecycle` | `advisory` | A struct has a `String` field named `status`, `state` or `phase`, at least two `Option` fields, and code in the same module compares the lifecycle field with at least two distinct string literals. Report the field declarations and literal sites. Ask whether an enum with variant-specific data would rule out invalid combinations; retain the shape when it is a wire or storage record parsed into a validated internal type at ingress. |
| `error-string-erasure` | `advisory` | A public library function returning `Result<_, String>` directly returns `Err(e.to_string())`, `Err(format!(...))` or propagates a direct `.map_err(|e| e.to_string())?`. Report its signature and conversion site. Ask whether the caller needs an error variant, cause, receipt ID or partial outcome; retain string formatting in a presentation adapter. Do not report binary-target CLI functions or infer that all strings are unsafe. |
| `pass-through-wrapper` | `advisory` | A public free or inherent method has a body consisting solely of returning one resolved call whose arguments are exactly its parameters in declaration order, with no validation, transformation, side effect, state transition or other statement. Report wrapper, callee and call site. Exclude trait implementations, re-exports, configured compatibility facades and macro-expanded bodies. Ask what stable contract the wrapper owns before removing it. |
| `hot-path-collection-scan` | `advisory` for configured hot paths | A function named by a hot-path policy directly loops over or calls `iter()`/`into_iter()` on a named history collection parameter. Report the function, parameter and scan site. A keyed lookup without collection iteration is a counterexample. This is a source signal to benchmark at increasing history sizes, not a claim that every call scans every record or that an index would preserve correctness. |
| `function-similarity` | `advisory` | Two eligible production functions have a high, deterministic structural similarity score after local and parameter renaming. Report both qualified names, paths, spans, score and matching statement ranges. Ask whether they implement one business rule that should have one owner; retain separate functions when boundary contracts, error semantics or deliberate independent verification differ. |

For a cycle, start at the lexicographically first module identity in the component, explore neighbors in order and choose the first simple path back to the start. Duplicate imports use the earliest site. A partial file selection can only produce a cycle whose every module and edge is selected and resolved. `forbidden-module-use` may still report a selected import to an unselected but indexed module; indexing its path does not require analyzing its body.

Every readability finding must include measured evidence, a concrete question for the coding agent, a change that would improve a caller, and a case where retaining the current structure is appropriate. This guidance stays in text and NDJSON when severity changes. A reviewer may leave an advisory open.

These maintainability rules deliberately use bounded syntax patterns. A rule may omit a case when types, aliases, macros or call targets cannot be resolved. It must not guess a lifecycle relationship, effect boundary or complexity class from a field name alone. Existing Rust compiler and Clippy diagnostics remain their own source of truth; deeplint-rs focuses on architectural evidence and caller-facing review questions.

### Function similarity

Inventory free functions, inherent methods and trait methods in selected production targets across the workspace, including private functions and separate crates. Retain qualified name, target, source span and body. Exclude test targets, `#[cfg(test)]` items, generated or macro-expanded bodies and functions whose active `cfg` is unknown. A partial file selection compares only functions from selected files and records that scope; a default workspace check compares all discoverable production functions in the chosen Cargo context.

Create a normalized syntax sequence for each body. Discard comments and formatting; rename parameters and locally bound identifiers by binding order; retain control-flow constructs, operators, type names, literal values and resolved call targets. Unresolved calls retain their written path, never a guessed identity. Nested named functions are separate candidates; exclude every top-level statement that contains a closure from this rule. An exact normalized sequence is an exact structural match. For near matches, use the multiset Dice score of consecutive five-element normalized syntax windows, on a scale from zero to one. Number parameters and locals by first use inside each window, so that an extra variable in one copy does not change the windows around it. Compare only bodies with at least eight statements, counted at every depth of nested blocks, and 30 normalized elements, a length ratio of at least 0.75, and at least one shared window. Emit a finding at score 0.85 or greater. These thresholds are versioned rule defaults, checked against fixtures rather than tuned to one repository.

Use an inverted index of window fingerprints to generate candidate pairs, then calculate exact scores; avoid comparing every function against every other function. Sort qualifying pairs by score and source identity, retain at most three matches per function, and emit one finding per retained unordered pair. Give the two longest matching statements at any depth, without overlap, and any differing literals or calls in the evidence so an agent can inspect the actual overlap. A finding is a prompt to compare semantics, tests and callers, not an instruction to merge. Similar control flow can protect distinct security boundaries, and independently implemented replay may intentionally mirror live logic.

## Configuration

Read `deeplint.toml` at the workspace root. CLI selections override the corresponding run context; rule severities are `error`, `advisory` or `off`.

```toml
[analysis]
target = "x86_64-unknown-linux-gnu"
features = ["shop/extra"]
default_features = true

[rules]
module-use-cycle = "advisory"
long-function = "off"

[review]
compatibility_facades = ["shop_core::legacy::submit"]

[[crate_policies]]
name = "Keep the core independent of HTTP"
packages = ["shop-core"]
forbidden = ["reqwest"]

[[module_policies]]
name = "Keep the domain independent of adapters"
modules = ["shop_core::domain"]
forbidden = ["shop_core::adapters"]

[[hot_path_policies]]
name = "Authorization must not rescan the log"
functions = ["shop_runtime::state::authorize"]
collections = ["history"]

[per_file_ignores]
"crates/shop/tests/fixtures/*.rs" = ["long-function"]
```

Policy names are unique and nonempty. Prefix lists are nonempty and match exact path segments or descendants. Package policies compare Cargo package identities, not the local dependency alias. Module policies compare resolved module identities, not the textual spelling of `use`. Hot-path functions and compatibility facades are exact resolved symbols; unknown or ambiguous symbols produce configuration diagnostics. Hot-path collection names must be parameters of the named function. Reject unknown settings, malformed feature selections, invalid target triples, unknown rules and invalid severities with actionable diagnostics. A path outside the workspace is an input error. Suppressions for the first release are exact rule IDs in root-relative per-file configuration; source comments are deferred until their placement and rationale syntax are specified. A suppressed finding does not remove graph facts used by other rules.

## Reports and exit status

Text shows location, effective severity, rule, measured evidence and review guidance. NDJSON emits a `finding` or `diagnostic` record for each result and exactly one final `summary`, including empty and partial runs. Every record has `schema_version` and `type`. Locations are workspace-relative, slash-separated, one-based lines and one-based Unicode scalar columns. Missing locations are `null`; they are never invented from a neighboring item. Evidence names the analysis context needed to interpret the result.

```jsonl
{"schema_version":1,"type":"finding","rule":"long-function","severity":"advisory","path":"crates/shop/src/lib.rs","line":8,"column":1,"message":"Review this 60-line function: can a caller-facing step be named and extracted? Keep it together if the sequence is easier to verify as one unit.","evidence":{"owner":"shop::checkout","start_line":8,"end_line":67,"line_count":60,"context":{"target":"x86_64-unknown-linux-gnu","features":["shop/extra"]}}}
{"schema_version":1,"type":"summary","status":"complete","errors":0,"advisories":1,"diagnostics":0}
```

An unavailable source or failed requested analysis makes the summary `partial`. Counts use effective severities before any display filtering. Exit `0` for complete analysis without error findings, `1` for complete analysis with an error finding, and `2` for input errors or incomplete analysis. `explain` exits `2` for an unknown rule. Diagnostics use stable machine-readable codes and a reason. Reports must not imply that an unobserved call, unused API or safe behavior was proved by source analysis.

## Implementation boundaries and verification

Use a Rust workspace for the binary, source and Cargo adapters, pure analysis library and reporting. Define typed inputs, outputs and failure modes at each boundary. Keep a shared rule registry for configuration validation, `explain`, detection and report metadata. Store immutable source facts once and pass them to pure graph and rule functions. Cargo invocation and syntax-tree conversion remain adapters; the CLI wires them together. No Python component is part of the tool.

Start implementation with installed-binary fixtures for the acceptance cases. Run `cargo test`, `cargo fmt --check` and `cargo clippy --all-targets --all-features -- -D warnings`. Build the release binary and exercise its text and NDJSON output on a disposable workspace. Document any source constructs that remain unavailable and verify their diagnostics rather than silently skipping them.

## Capgate-derived follow-on contracts

The first release's source checks cover useful signals, but the highest-cost Capgate failures need evidence beyond one syntax tree. Specify and implement these as separate rule families with positive and counterexample fixtures before claiming them in reports:

| Failure mode | Evidence a later rule needs | Required counterexample or limit |
| --- | --- | --- |
| A write commits, then export fails and the transport returns only an error string. | Configured commit and publication operations, an effect-order path through local and transport adapters, public result variants and a test that injects failure after commit. A finding should identify the lost receipt or status field and the caller path. | A pre-commit failure may return an ordinary error. A lost reply is uncertain, not proof of rollback. Static call order alone cannot prove atomicity. |
| Bytes, JSON or CLI strings are revalidated in several layers or forwarded raw after validation. | Named ingress boundaries, validated newtypes with private construction, data-flow from raw input to typed request, and downstream call sites. | A transport adapter may re-encode a typed value. Independent replay must revalidate authoritative bytes and is not duplicate live business logic. |
| Local, socket and MCP adapters make the same business decision differently. | `function-similarity` can nominate candidate pairs; a later rule needs a configured decision owner, resolved calls or duplicated decision branches, and differential fixtures comparing decision, reason and outcome for identical inputs and state. | Adapters may make transport-specific checks; lexical similarity alone is not decision duplication. Independently verified replay may intentionally resemble the live decision. |
| Strings and optional fields permit invalid lifecycle states. | First-release `stringly-lifecycle` sites plus parsing constructors, private-field visibility and round-trip or rejection tests for storage and wire rows. | A raw storage DTO with validated decoding is a legitimate boundary representation. The first-release finding is only a review signal. |
| One authorization or dispatch request revisits all prior records. | Named hot-path functions, call-path evidence to storage reads, and release-mode benchmarks at increasing history sizes with decoded-record counts and latency. Startup replay and export cost must be measured separately. | A required bounded verification may scan a fixed chain. A derived index needs atomic update and replay reconciliation; faster source shape alone does not establish correctness. |
| A regression is buried inside an unrelated integration scenario. | Test inventory, independently runnable test cases, fixture ownership and failure-injection mapping to the behavior they protect. | Cross-component guarantees legitimately need end-to-end tests. Test names or file length alone do not prove isolation. |
| A public API, IPC frame or durable schema changes without compatibility coverage. | Versioned contract declarations, fixture bytes, affected caller and stored-data paths, and mixed-version or rollback tests. | A private refactor with unchanged observable bytes needs no migration finding. |

For security-specific projects, policy checks may later cover fail-closed dispatch, canonical transcript framing, key-bound suite selection and separation of proof claims from host assertions. Such checks require explicit project contracts and negative fixtures; no generic source rule should claim cryptographic or formal correctness.

## Deferred work

- Runtime call observation and coverage need a Rust-specific collection method, scope and reproducibility contract. Source imports must remain distinct from observed calls.
- Public API exposure, unused code and test-boundary rules need a sound account of downstream crates, macro expansion, trait dispatch and generated entry points.
- Cross-context summaries and health history need comparable target, feature and test populations before scores or trends are reported.
- Fix suggestions and automated edits need an explicit safety and formatting contract.
