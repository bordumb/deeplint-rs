# Spec 0009 — Signal over volume

A first run should show a short list worth reading. This spec overrides the rule lists and output order of earlier specs.

## What belongs in the program

1. **No overlap.** A rule that Clippy or the compiler covers is removed, even if their version is off by default. `skills/configure-rules/clippy.md` names the replacement. Check a claim of overlap by running the lint: Clippy skips some code, such as `assert_eq!(x, x)` inside tests, and such cases stay here.
2. **Default rules** find something Clippy cannot, and in field tests a fair share of their findings led to a fix, or they rarely fire.
3. **Optional rules** find something Clippy cannot, but almost never led to a fix. Their registry default is `off`.

`RULES` in `src/config.rs` holds all three decisions. Its order is the order of a report.

## Acceptance criteria

| Case | Result |
| --- | --- |
| `check` finds several things | Errors first, then findings by the position of their rule in `RULES`. Within `function-similarity`, the pair with more copied lines comes first; within `micro-helper-duplication`, the longer helper. Then path, line and column. Diagnostics follow all findings. |
| An optional rule finds something | The finding is not shown. The text ends with a `not shown` line, and the NDJSON summary has `not_shown`, both with counts per rule. The exit status does not change. |
| `check --all` | Shows those findings as advice. `not_shown` is empty. |
| `deeplint.toml` sets an optional rule | The setting wins with or without `--all`. |
| `deeplint.toml` or `explain` names a removed rule | Exit 2, with the lint to use instead. |
| `compare` gets one report made with `--all` and one without | Rejected, because hidden findings would look fixed. |
| `compare` gets a report with a removed or unknown rule | Rejected, because its findings would look fixed. |
| Code in `examples/` or `benches/` repeats other code | Not reported by the two reuse rules. A module of that name under `src/` is ordinary code. |

## Measurements

Verdicts come from agents that triaged 1,994 findings in 12 well-kept open source projects; 149 were `fix`. Overlap is the share of findings where Clippy 0.1.94 reported the same place, with equal limits.

| Rule | Fix | Overlap | Decision |
| --- | --- | --- | --- |
| `long-function` | 21 of 367 | 70%; Clippy does not count comments and blank lines | removed |
| `deep-nesting` | 9 of 86 | 100% | removed |
| `library-panic-surface` | 15 of 241 | 92% | removed |
| `unsafe-outside-allowed-modules` | 66 of 556 | 99% | removed |
| `overbroad-pub-visibility` | 0 of 102 | 84% | removed |
| `wildcard-internal-enum-match` | 1 of 30 | 92% | removed |
| `boolean-state-machine` | 0 of 5 | same idea, other limit | removed |
| `test-isolation-hazard`, ignored tests | 19 of 21 | 100% | that part removed |
| `weak-test-assertion`, any error accepted | 4 of 107 | about half | that part removed |
| `workspace-dependency-drift` | 0 of 145 | none, except undeclared features | optional |
| `weak-test-assertion`, no assertion | 5 of 148 | none | optional |
| `module-use-cycle` | 1 of 28 | none | optional |
| `module-coupling-hub`, `ambient-global-state`, `pass-through-wrapper`, `wildcard-reexport` | 0 of 78 | none | optional |
| `non-additive-feature` | 1 of 38 | none | optional |
| `function-similarity`, `micro-helper-duplication`, `silent-fallback`, `opaque-library-error` | 7 of 17 | none | default |

A rule with few findings has a weak measurement. Move a rule when new field tests say so.

Result on the same 12 projects: 1,582 findings before, 29 by default after, and 398 with `--all`. One reviewer that did not know the expected answer judged the 29: 9 `fix` (6 separate changes), 19 `keep` and 1 `linter-gap`. That is 31%, against 7% of the earlier findings. Both numbers depend on the reviewer's judgment, and most projects had fewer than six findings.
