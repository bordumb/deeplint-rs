# Configuring `deeplint-rs` for a Rust Repository

This guide summarizes configuration patterns learned from field-testing `deeplint-rs` across 12 real-world Rust repositories (`ripgrep`, `fd`, `just`, `axum`, `reqwest`, `bytes`, `serde_json`, `clap`, `anyhow`, `rusqlite`, `BLAKE3`, `ratatui`).

## 1. Start with the zero-config baseline

Run `deeplint-rs check --format ndjson` before writing `deeplint.toml`. Out of the box, `deeplint-rs` is tuned to minimize noise on clean repos:
- `unsafe-outside-allowed-modules` checks only for missing `// SAFETY:` / `/// # Safety` comments until you explicitly configure `review.unsafe_allowed_modules`.
- `non-additive-feature` exempts `#[cfg(not(feature = "std"))]` (`no_std` fallback), no-op `macro_rules!` logging shims, and non-production (`test`/`example`/`bench`) targets.
- `overbroad-pub-visibility` checks `bin` targets (not `example`/`bench`) and configured `review.internal_modules`.
- `workspace-dependency-drift` compares matching dependency kinds across multi-crate workspaces only.

Inspect the final `summary` record first:
- If `diagnostics > 0` (`status: "partial"`, exit `2`), triage `macro-unavailable` and `cfg-unavailable` diagnostics before trying to use `deeplint-rs compare` (which requires `status: "complete"`).

## 2. Moving from `partial` to `complete` (for CI and `compare`)

Real-world Rust repos frequently use module-level macros that do not define hidden imports (e.g., test-generator macros like `rgtest!`, `automod::dir!`, `bitflags!`, or iterator delegators like `delegate_iterator!`). Once you have verified a macro does not hide architectural edges, allowlist it in `[review]`:

```toml
[review]
allowed_macros = ["bitflags", "delegate_iterator", "rgtest", "automod::dir"]
```

For feature-heavy or cross-platform repos, pin the primary review build context explicitly in `[analysis]` so every run and `compare` baseline uses the same target and feature set:

```toml
[analysis]
target = "x86_64-unknown-linux-gnu"
features = ["full"]
default_features = true
```

## 3. Recommended `deeplint.toml` Archetypes

### Multi-crate layered workspace (e.g., `ripgrep`, `clap`, `axum`, `ratatui`)
Prefer **allowlist** (`allowed = [...]`) policies on core/domain crates and modules over blocklists (`forbidden = [...]`), so newly added adapter crates cannot accidentally creep into the core:

```toml
[[crate_policies]]
name = "Core crate depends only on types"
packages = ["my-core"]
allowed = ["my-types"]

[[transitive_crate_policies]]
name = "No transitive HTTP or DB clients in core"
packages = ["my-core"]
forbidden = ["reqwest", "sqlx"]

[[module_policies]]
name = "Domain module depends only on domain and model"
modules = ["my_core::domain"]
allowed = ["my_core::domain", "my_core::model"]

[[facade_policies]]
name = "External callers must go through storage facade"
facade = "my_core::storage"
```

### FFI, Crypto, and `unsafe`-heavy libraries (e.g., `rusqlite`, `BLAKE3`, `bytes`, `anyhow`)
Quarantine `unsafe` to explicit modules and ignore `-sys` FFI crates where every function is an external binding:

```toml
[review]
unsafe_allowed_modules = ["my_crate::ffi", "my_crate::platform"]

[per_file_ignores]
"libfoo-sys/src/*.rs" = ["unsafe-outside-allowed-modules", "wildcard-reexport"]
```

### Async services and HTTP/RPC frameworks (e.g., `axum`, `reqwest`)
Use `[[call_path_policies]]` to catch synchronous helpers called from async handlers (beyond direct stdlib calls already caught by `blocking-in-async`), and `[[type_boundary_policies]]` to keep transport types out of domain APIs:

```toml
[[call_path_policies]]
name = "Async handlers must not reach blocking disk helpers"
from = ["my_app::api::handle_request"]
to = ["my_app::storage::load_from_disk"]
reason = "blocking I/O stalls async executor threads"

[[type_boundary_policies]]
name = "Keep HTTP and JSON wire types out of domain API"
modules = ["my_app::domain"]
forbidden = ["reqwest", "serde_json", "my_app::transport"]
```

### CLI applications and command runners (e.g., `fd`, `just`, `ripgrep/crates/core`)
- Binary crates (`src/main.rs`) are already exempt from library-only rules (`error-string-erasure`, `opaque-library-error`, `library-panic-surface`, `ambient-global-state`).
- If a CLI crate also has a `[lib]` target with a dedicated bootstrap/config module that reads `std::env::var`, allowlist only that module:

```toml
[review]
ambient_allowed_modules = ["my_cli::bootstrap", "my_cli::config"]
```

### Legacy or parser-heavy codebases (e.g., `serde_json`, `clap_builder`, `just`)
When adopting `deeplint-rs` on an existing codebase with large parsers or many internal `.expect()` invariants:
1. Keep boundary policies (`forbidden-crate-dependency`, `forbidden-transitive-crate-dependency`, `forbidden-module-use`, `boundary-type-leakage`, `facade-boundary-bypass`) at `error`.
2. Leave noisy baseline advisories at `advisory` (or `off` only if deliberately not tracked) and gate PRs using `deeplint-rs compare base.ndjson candidate.ndjson` so regressions (`added` findings, `unsafe` count growth, `#[allow]` growth, and new module edges) are caught without requiring a big-bang rewrite.
3. Use `[per_file_ignores]` for generated fixtures or intentional test-suite helpers rather than disabling a rule globally.
4. Tune structural review thresholds in `[review]` when your domain types legitimately exceed defaults (for example, `boolean_state_fields = 4`, `wildcard_enum_max_variants = 24`, or `independent_similarity_pairs = [["crate_a::parse_tag", "crate_b::parse_tag"]]` for `function-similarity` and `micro-helper-duplication`).
