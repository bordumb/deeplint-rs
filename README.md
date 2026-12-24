# deeplint-rs

deeplint-rs is a Rust CLI for source-backed architecture and maintainability findings in Cargo workspaces. It reports declared dependencies, module uses and cycles, readability signals, lifecycle and error-shape signals, configured hot-path scans, and similar function bodies. Each finding includes a source location, measured evidence and a review question. It does not build or execute the analyzed project.

```sh
cargo install --path .
deeplint-rs check
deeplint-rs check crates/shop --format ndjson -n 2
deeplint-rs explain function-similarity
deeplint-rs compare baseline.ndjson candidate.ndjson --format ndjson
```

Put optional policies and severity overrides in `deeplint.toml` at the Cargo workspace root. See [the initial specification](docs/specs/0001_initial_spec.md#configuration) for the format and rule contracts. The default check analyzes the discovered workspace in one target and feature context. Use `--target`, `--feature` and `--no-default-features` to choose another context. `--jobs` controls concurrent reading of target roots; reporting order remains deterministic.

Findings are advisory by default except matched dependency-boundary policies, which are errors. A complete run exits 0 without errors or 1 with errors; input or analysis gaps exit 2. Unknown `cfg` expressions, unreadable source and module-level macros produce diagnostics rather than unsupported claims.

```sh
cargo test
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo build --release
```

See [AGENTS.md](AGENTS.md) for contributor conventions.

See [Spec 0002](docs/specs/0002_comparison_and_boundary_signals.md) for revision comparison, configured committed-outcome and history-path rules, and independent similarity pairs. `compare --move OLD=NEW` pairs a symbol whose module changed; it requires complete reports from the same analysis context. The two source rules require explicit policy entries because the analyzer cannot infer commit meaning or full-history work from syntax alone.

See [Spec 0003](docs/specs/0003_architecture_and_rust_signals.md) for allowlist layering policies, transitive crate dependency checks, module coupling hubs, boundary type leakage, ambient global state, invariant-bypassing `pub` fields, visibility/facade/wildcard hygiene, non-additive features, workspace dependency drift, opaque library errors, library panic surface, discarded effect results, `unsafe` containment, blocking-in-async and general call-path policies, kitchen-sink traits, test-isolation hazards, and structural deltas in `compare`.

See [Spec 0004](docs/specs/0004_behavioral_and_test_quality_signals.md) for anti-slop signals: boolean flag state machines (`boolean-state-machine`), catch-all wildcard matches on workspace enums (`wildcard-internal-enum-match`), hollow/opaque-error/tautological tests (`weak-test-assertion`), and cross-module micro-helper clones (`micro-helper-duplication`).

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this project by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
