# Spec 0004 — Anti-slop behavioral, enum-exhaustiveness, test-quality, and micro-helper signals

This extends [Spec 0001](0001_initial_spec.md), [Spec 0002](0002_comparison_and_boundary_signals.md), and [Spec 0003](0003_architecture_and_rust_signals.md). All analysis remains pure deterministic Rust over Cargo metadata, manifests, and `syn` ASTs without compiling or executing target code. Each rule has a single entry in `config::RULES` (`explain`, `[rules]` severity overrides, `[per_file_ignores]`, reporting, and `compare` identity pairing) and frames every finding as reviewable source evidence with a concrete question and a credible reason to retain the existing code.

## Acceptance criteria

Exercise the installed `deeplint-rs` binary against disposable Cargo workspaces with minimal positive cases and plausible counterexamples for all four rules and for `compare` identity pairing.

| Scenario | Expected result |
| --- | --- |
| A non-test struct declares three `bool` (or `AtomicBool`) fields and methods in the same module mutate at least two of them across state transitions; a CLI/config struct or immutable fact struct sets three booleans once at construction. | `boolean-state-machine` flags only the first struct with `bool_fields`, `mutated_fields`, and `option_fields`. The immutable/config struct produces no finding. |
| A non-test function matches on a workspace-defined 4-variant enum (without `#[non_exhaustive]` and not named `*Error`), handles two variants explicitly, and ends with `_ => false`, omitting two variants; another match handles all four variants, matches a single variant as an extractor, or matches an external/`#[non_exhaustive]`/`*Error` enum. | `wildcard-internal-enum-match` flags only the first match at the catch-all arm, listing `resolved_type`, `matched_variants`, and `omitted_variants`. The counterexamples produce no finding. |
| One `#[test]` function only calls `.unwrap()` without any assertion or assertion-bearing helper; a second calls `assert!(do_work().is_err())` without inspecting the error; a third calls `assert_eq!(x.len(), x.len())` or `assert!(x.len() >= 0)`; counterexample tests delegate to a local `check_*` helper with `assert_eq!`, match `Err(MyError::Denied)`, or use `#[should_panic]`. | `weak-test-assertion` flags each of the first three tests with `kind` set to `"no-assertion"`, `"opaque-error-assertion"`, and `"tautological-assertion"` respectively. Counterexample tests produce no finding. |
| Two distinct modules define 4-statement non-test free helper functions with identical normalized AST token sequences after parameter and local-binding renaming (below `function-similarity`'s 8-statement floor); two same-module helpers, `&self` methods, trait impl methods, or helpers calling different operations coexist. | `micro-helper-duplication` reports one unordered pair for the cross-module duplicate helpers and ignores all counterexamples. `deeplint-rs compare` pairs the finding deterministically via `/left/name` and `/right/name`. |

## Rules

| Rule | Default | Scope |
| --- | --- | --- |
| `boolean-state-machine` | `advisory` | Non-test structs with at least `review.boolean_state_fields` (default 3) `bool`/`AtomicBool` fields where at least 2 are mutated after construction |
| `wildcard-internal-enum-match` | `advisory` | Non-test `match` expressions over workspace-defined non-`#[non_exhaustive]`, non-`*Error` enums (`3..=review.wildcard_enum_max_variants`, default 16) matching ≥ 2 variants and omitting ≥ 1 variant behind an unguarded catch-all arm |
| `weak-test-assertion` | `advisory` | Test functions (`#[test]`, `#[*::test]`, `#[rstest]`, `#[test_case]`) with no assertions, uninspected `.is_err()` assertions, or tautological assertions |
| `micro-helper-duplication` | `advisory` | Selected non-test free functions (`3..=7` statements at any depth, ≥ 24 normalized tokens, outside `function-similarity`) across distinct modules with identical normalized syntax sequences |

### Assertion helpers in other modules

`weak-test-assertion` follows calls to assertion helpers defined in other test-only modules of the same Cargo target: `#[cfg(test)]` modules and modules of a test target. It also recognizes helper functions declared inside the test body. It resolves module paths, aliases, re-exports, globs and function-scoped imports. A method call counts only when the test names the helper's type, or obtains it from a helper function that returns it. A method that merely shares its name with an asserting helper does not count, and neither does an assertion in production code.

These also count as assertions:

- `unwrap_err()` and `expect_err()`, because they fail the test when the call succeeds. A plain `unwrap()` or `expect()` does not count.
- a method named `assert` or `debug_assert`, and starting a `trybuild` or `trycmd` run with `TestCases::new()`
- a `macro_rules!` macro in the same module or in test-only code that asserts, and a function marked `#[cfg(test)]` in a normal module
- a function declared inside the test that asserts or calls an asserting helper, if the test names it
- a helper with an empty body and a trait bound, such as `fn is_send<T: Send>() {}`, because the compiler does the check
- `#[cfg_attr(condition, should_panic)]`

A test that only shows that nothing panics is still reported: it has no assertion.

Helpers in another crate, trait default methods and helpers generated by macros are not resolved, so a test that verifies only through them is still reported.

## Configuration additions

```toml
[review]
boolean_state_fields = 3
wildcard_enum_max_variants = 16
```

`independent_similarity_pairs` in `[review]` applies to both `function-similarity` and `micro-helper-duplication`.
