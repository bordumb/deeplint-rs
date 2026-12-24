# Spec 0003 — Extended architectural linting, Rust-specific signals, and structural comparison deltas

This extends [Spec 0001](0001_initial_spec.md) and [Spec 0002](0002_comparison_and_boundary_signals.md). All analysis remains pure Rust over Cargo metadata, manifests, and `syn` ASTs without compiling or executing target code. Every rule has a single entry in the shared registry (`explain`, configuration validation, severity overrides, `per_file_ignores`, and reporting) and frames findings as reviewable evidence with a credible reason to retain the original design.

## Acceptance criteria

Exercise the installed `deeplint-rs` binary against disposable Cargo workspaces with minimal positive cases and plausible counterexamples for every rule and for `compare` structural deltas.

| Scenario | Expected result |
| --- | --- |
| A `crate_policies` or `module_policies` entry sets `allowed = [...]` and a package/module depends on an unlisted dependency or module. | `forbidden-crate-dependency` or `forbidden-module-use` fires at the manifest/import site with `mode: "allowed"` and the allowed list. Allowed dependencies and self-module imports produce no finding. |
| Package `core` depends on `helper`, which depends on `reqwest`, and a `transitive_crate_policies` entry forbids `reqwest` for `core`. | `forbidden-transitive-crate-dependency` reports the deterministic shortest chain `["core", "helper", "reqwest"]` anchored at `core`'s manifest entry for `helper`. An unrelated package produces no finding. |
| A module has fan-in ≥ 4 and fan-out ≥ 4 across resolved internal `use` edges; a leaf module has high fan-in and zero fan-out. | `module-coupling-hub` reports only the hub with sorted `importers` and `imports` lists. |
| A `pub fn` signature or `pub struct` field in a configured boundary module exposes a type imported from a forbidden crate or module. | `boundary-type-leakage` identifies the policy, owner, leaked type, resolved type, and position (`parameter`, `return`, or `field`). Private functions and allowed types produce no finding. |
| A non-test library module calls `std::env::var` or defines a `static` `OnceLock`/`Mutex` outside `ambient_allowed_modules`. | `ambient-global-state` reports the site and ambient construct; an allowed bootstrap module or binary target is exempt. |
| A `pub struct` exposes `pub` fields alongside a fallible constructor or validator (`new -> Result`, `validate`, `TryFrom`); a plain DTO has no validator, and a validated struct keeps fields private/`pub(crate)`. | `invariant-bypass-pub-fields` flags only the first struct, naming its `pub_fields` and `validators`. |
| A binary crate declares `pub fn helper()`, a non-prelude module has `pub use inner::*`, and an external module imports `shop::storage::sqlite::Row` when `shop::storage` is a configured facade. | `overbroad-pub-visibility`, `wildcard-reexport`, and `facade-boundary-bypass` report each violation with exact sites; `fn main()`, prelude globs, facade-internal imports, and facade re-exports are exempt. |
| Source uses `#[cfg(not(feature = "a"))]` or `#[cfg(all(feature = "a", feature = "b"))] compile_error!(...)`; a workspace member uses an undeclared feature or drifts from another member's version/`default-features` or `[workspace.dependencies]`. | `non-additive-feature` and `workspace-dependency-drift` report the exact sites and conflicting/undeclared values; additive `#[cfg(feature = "a")]`, declared features, and `workspace = true` inheritance are exempt. |
| A public library function returns `anyhow::Result` or `Box<dyn Error>`, calls `.unwrap()`/`panic!()`, or discards a configured effect callee via `let _ = commit()`, `_ = commit()`, `drop(commit())` or `commit().ok()`, also from another workspace crate. | `opaque-library-error`, `library-panic-surface`, and `discarded-effect-result` report each case; binary targets, test code, and handled results are exempt. |
| Non-test code uses `unsafe` outside `unsafe_allowed_modules` or without an adjacent `// SAFETY:` comment. | `unsafe-outside-allowed-modules` reports the site, kind, module membership, and `has_safety_comment`; allowed modules with `// SAFETY:` are exempt. |
| An `async fn` directly calls `std::fs::read_to_string` or `std::thread::sleep` (outside `spawn_blocking`), or a configured `call_path_policies` source reaches a target through resolved calls. | `blocking-in-async` and `forbidden-call-path` report the call site and path; calls inside `spawn_blocking` and unlinked functions are exempt. |
| A trait declares 10 or more required methods; another trait has fewer required methods or default methods. | `kitchen-sink-trait` flags only the oversized trait with its method counts and names. |
| A `tests/` integration test or inline `#[cfg(test)]` module calls `std::env::set_var`, uses `"/tmp/..."`, declares a mutable `static`, or uses bare `#[ignore]`. | `test-isolation-hazard` flags each hazard; `#[ignore = "reason"]` and isolated tests are exempt. |
| Two complete `check --format ndjson` reports are compared with `deeplint-rs compare`. | `compare` emits a deterministic `comparison-structure` record showing added/removed crate deps, added/removed module edges, coupling changes, `unsafe` count delta, `#[allow(...)]` count delta, and per-module `pub` item count changes. Legacy reports without `structure` still compare cleanly. |

## Rules

| Rule | Default | Scope |
| --- | --- | --- |
| `forbidden-transitive-crate-dependency` | `error` | Resolved Cargo dependency graph for `[[transitive_crate_policies]]` |
| `module-coupling-hub` | `advisory` | Internal modules exceeding both fan-in and fan-out thresholds (default 4 / 4) |
| `boundary-type-leakage` | `error` | Public signatures and fields in `[[type_boundary_policies]]` |
| `ambient-global-state` | `advisory` | Non-test library code outside `review.ambient_allowed_modules` |
| `invariant-bypass-pub-fields` | `advisory` | Public structs with both `pub` fields and fallible constructors/validators |
| `overbroad-pub-visibility` | `advisory` | `pub` items in `bin` targets or `review.internal_modules` |
| `wildcard-reexport` | `advisory` | Non-test, non-prelude `pub use ...::*` items |
| `facade-boundary-bypass` | `error` | External imports bypassing `[[facade_policies]]` |
| `non-additive-feature` | `advisory` | Negated feature guards and mutually exclusive `compile_error!` feature guards |
| `workspace-dependency-drift` | `advisory` | Workspace dependency version/`default-features`/`workspace = true` drift and undeclared `cfg(feature = ...)` |
| `opaque-library-error` | `advisory` | Public library functions returning `anyhow::Result` or `Box<dyn Error>` |
| `library-panic-surface` | `advisory` | Non-test library functions with an avoidable panic; stated invariants and other cases in Spec 0005 are exempt |
| `discarded-effect-result` | `advisory` | Configured `[[effect_result_policies]]` calls discarded via `let _ =`, `_ =`, `drop(..)` or `.ok()` |
| `unsafe-outside-allowed-modules` | `advisory` | Non-test `unsafe` blocks/items outside `review.unsafe_allowed_modules` or missing adjacent `// SAFETY:` |
| `blocking-in-async` | `advisory` | Blocking stdlib calls inside `async fn` / `async {}` outside `spawn_blocking` |
| `forbidden-call-path` | `advisory` | Configured `[[call_path_policies]]` shortest static call paths |
| `kitchen-sink-trait` | `advisory` | Traits with at least `review.kitchen_sink_trait_methods` (default 10) required methods |
| `test-isolation-hazard` | `advisory` | Process-global mutations, hardcoded `/tmp/` paths, shared mutable statics, and bare `#[ignore]` in tests |

## Configuration additions

```toml
[review]
ambient_allowed_modules = ["shop::bootstrap"]
internal_modules = ["shop::internal"]
unsafe_allowed_modules = ["shop::ffi"]
allowed_macros = ["bitflags", "delegate_iterator"]
module_hub_fan_in = 4
module_hub_fan_out = 4
kitchen_sink_trait_methods = 10

[[crate_policies]]
name = "Core allowlist"
packages = ["shop-core"]
allowed = ["shop-types"]

[[module_policies]]
name = "Domain allowlist"
modules = ["shop::domain"]
allowed = ["shop::domain", "shop::types"]

[[transitive_crate_policies]]
name = "No transitive HTTP in core"
packages = ["shop-core"]
forbidden = ["reqwest"]

[[type_boundary_policies]]
name = "Keep serde_json out of domain API"
modules = ["shop::domain"]
forbidden = ["serde_json", "shop::adapters"]

[[facade_policies]]
name = "Use storage facade"
facade = "shop::storage"

[[effect_result_policies]]
name = "Do not drop commit results"
callees = ["shop::storage::commit"]

[[call_path_policies]]
name = "Async handlers must not call blocking storage"
from = ["shop::api::handle"]
to = ["shop::storage::read_disk"]
reason = "blocking I/O stalls async executor threads"
```

## Structural snapshot and `compare` deltas

`check --format ndjson` adds an optional `structure` object to the final `summary` record (retaining `schema_version: 1` and full backwards compatibility with reports that omit `structure`). It records:
- `crate_dependencies`: sorted list of `"package->dependency(kind)"` for selected packages.
- `module_edges`: sorted list of `"target|from->to"` for resolved internal edges from selected modules (using checkout-independent `package:kind:target_name` target keys).
- `module_coupling`: map from target-qualified module identity (`"target|module"`) to `{ "fan_in": N, "fan_out": M }`.
- `unsafe_sites`: count of non-test `unsafe` sites in selected code.
- `allow_attributes`: count of `#[allow(...)]` attributes in non-test selected code.
- `module_pub_items`: map from target-qualified module identity (`"target|module"`) to count of `pub` items.

When both `base` and `candidate` reports include `structure`, `compare` emits a `comparison-structure` record before `comparison-summary` with sorted added/removed dependencies and edges, changed module coupling entries, `unsafe` and `#[allow]` count deltas, and changed per-module `pub` item counts.
