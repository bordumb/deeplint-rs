# Spec 0002 — Revision comparison and configured boundary signals

This extends [0001](0001_initial_spec.md). All implementation is Rust. The new rules make review claims about declared source shape, not runtime behavior. `check` keeps its existing report schema and exit contract.

## Acceptance criteria

Exercise the installed binary with disposable Cargo workspaces and saved NDJSON fixtures.

| Scenario | Expected result |
| --- | --- |
| Compare two complete reports with the same analysis context. | `compare BASE CANDIDATE --format ndjson` emits deterministic counts by rule and `production`/`test` scope, plus `added`, `removed` and `persistent` finding identities. It exits 0. |
| A 500-line function moves modules without changing its rule or measurement. | `--move OLD=NEW` pairs the findings and reports the new location and unchanged measurement; no removal/addition is claimed. Without the map, the two identities remain distinct. |
| Reports have different target, features, packages or target kinds, or either is partial. | The comparison emits a diagnostic and exits 2. It never presents an unqualified delta. Malformed NDJSON, duplicate or missing summaries, unsupported schema and duplicate finding identities also exit 2. |
| A configured transport function converts a named post-commit outcome failure into an error without returning the configured receipt as structured data. | `committed-outcome-erasure` identifies the function, outcome field, receipt field and error branch site; its message asks whether the caller can recover the receipt without parsing prose. |
| The same outcome failure returns a structured result containing the receipt; an ordinary pre-commit error is formatted. | Neither produces `committed-outcome-erasure`. This is a configured syntax signal, not proof of commit order. |
| A configured request function directly calls, or has a statically resolved same-workspace call chain to, a configured history scanner. | `request-history-scan-path` gives the ordered call path and source sites. A request calling only a keyed lookup has no finding. Unknown or ambiguous configured symbols produce diagnostics. |
| Two substantial functions duplicate a decision under renamed locals while a replay verifier deliberately mirrors it. | Similarity still warns for the first pair and supports a configured exempt pair for independent verification. Its evidence includes both owners and a score. An exempt pair does not suppress other matches. |

## Comparison contract

`deeplint-rs compare BASE.ndjson CANDIDATE.ndjson [--format text|ndjson] [--move OLD=NEW ...]` reads reports only; it does not run Cargo or alter a checkout. Each input has exactly one final summary, schema version 1, status `complete`, zero diagnostics, and a matching `context`. A finding identity is its rule, scope and owner when evidence has `owner`, plus stable policy or scanner identifiers when present. Similarity pairs use both function names; cycles use their member set. Other findings use rule, scope, path and stable evidence identifiers, excluding source position and measured quantities. The comparison rejects duplicate identities within one report rather than guessing which to pair. `--move` rewrites the candidate owner to the baseline owner for pairing and must be unambiguous. Do not infer moves by a shared leaf name.

Scope is `test` for paths containing a `tests` component, `production` otherwise. The report states this path-based classification so inline `#[cfg(test)]` functions are not silently claimed to be production facts. Each NDJSON comparison record has `schema_version`, `type` and the two input labels. Emit per-rule/scope counts, paired finding status, and a final comparison summary. For a paired finding report old and new sites and whether measured evidence changed; do not interpret a count difference as quality.

## Configured source signals

```toml
[[outcome_policies]]
name = "Keep committed receipts structured"
functions = ["capgate_runtime::transport::encode_legacy_reply"]
outcome_fields = ["export"]
receipt_fields = ["receipt"]

[[history_path_policies]]
name = "Authorization must not load the whole log"
requests = ["capgate_runtime::authorization::Gateway::authorize_parsed_action_tx"]
scanners = ["capgate_runtime::state::load_all_records"]

[review]
independent_similarity_pairs = [["capgate_runtime::live::decide", "capgate_runtime::replay::decide"]]
```

Names are exact qualified function names, lists and policy names are nonempty, and policy names remain globally unique. Configured symbols must resolve to exactly one selected function; failures are diagnostics. An outcome policy examines only named functions. It matches an `if let Err(...) = VALUE.FIELD` branch for a configured outcome field when that branch returns an `Err(...)` and does not construct a returned value containing a configured receipt field. The finding anchors at the branch, includes its literal source shape and states that a user-supplied policy asserts the outcome is post-commit. It must not claim that syntax proves a commit happened. A plain `Err` unrelated to that field is excluded.

A history path policy treats its scanner names as reviewer-supplied declarations of full-history work. From each request, traverse statically resolved direct calls to selected same-workspace functions; use the shortest path, then lexical order for ties. Include the call sites and the scanner name. Unresolved calls are not guessed as paths. This finding asks for decoded-record counts at several history sizes, and explicitly allows startup replay or bounded verification. It does not claim measured latency.

Similarity exemptions are unordered exact pairs. Validate each pair against the selected function inventory. They do not change thresholds or suppress another pair. The comparison and configured signals should be calibrated against Capgate's saved reports and fixtures; zero default findings is not evidence that the corresponding behavior is absent.

## Verification

Add positive and counterexample installed-binary tests for comparison and each new signal. Preserve deterministic serial/parallel `check` output. Run `cargo test`, `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, and `cargo build --release`. Re-run the Capgate reports under the same context when calibration changes check output, and state exactly which signals require explicit configuration.

## Amendment — imported calls, item cfg and size distribution

The Capgate field review exposed three limits that change the result. Treat them as part of this spec:

1. The configured history path resolver follows explicit module imports, aliases and literal glob imports, including a chain of module re-exports such as `use super::*` followed by `use epochs::*`. A glob alone never creates a graph edge; a call edge exists only when the written call resolves to exactly one selected function. Ambiguous names and external targets remain unlinked. Test that a request reaches a scanner through these imports while a same-named function in another module remains separate. Test both an unqualified imported call and its qualified spelling.
2. Evaluate `#[cfg]` on each inherent and trait method before adding it or its nested facts to the inventory. A false condition excludes the method for that target; an undecidable condition produces a `cfg-unavailable` diagnostic and no finding from it. Test Linux-only methods under macOS and Linux target triples, plus a method with unknown cfg. Outer `impl` cfg continues to apply.
3. `compare` emits a `comparison-size` record per `production` and `test` scope with each report's maximum and cumulative `line_count` across `long-function` findings. These are **flagged-function lines**; they do not measure all functions or unique source lines. Zero means no flagged function. Text reports show the same values. Test a large test split into several smaller flagged functions: count may rise while maximum falls, and cumulative flagged lines may rise or fall independently.
