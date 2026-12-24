# Architecture report: anyhow

Commit `d31ea48` (version 1.0.105) · 2026-12-24 · deeplint-rs 0.1.0 · default settings, default features, target `aarch64-apple-darwin`

## The short version

anyhow is in very good shape. Its unsafe core is small, regular and tested for memory errors in CI. The main problem is a misplaced token in the `ensure!` macro: conditions with nested generics, such as `.collect::<Vec<_>>()`, lose the compared values from their error message. Fix that one token first, then close the test gaps that let it through.

The code was read, not run. deeplint-rs did not report problems 1, 2, 5 and 7; they were found by reading.

| Fix first | Problem | Where | Size |
| --- | --- | --- | --- |
| 1 | Misplaced macro token. `ensure!` drops the compared values when a condition has nested generics. | [`src/ensure.rs:626`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/ensure.rs#L626) | Small |
| 4 | Stale test gate. The backtrace test is skipped on every compiler except nightly. | [`tests/test_backtrace.rs:4`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/tests/test_backtrace.rs#L4) | Small |
| 3 | Test that cannot fail for the right reason. No test reads a custom `ensure!` message. | [`tests/test_macros.rs:46`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/tests/test_macros.rs#L46) | Small |
| 2 | Misleading documentation. `Error::backtrace` recommends a feature that does nothing. | [`src/error.rs:403`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/error.rs#L403) | Small |
| 5 | Untested build. CI compiles the no-std version but never runs a test on it. | [`.github/workflows/ci.yml:42`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/.github/workflows/ci.yml#L42) | Medium |

## Scorecard

| Theme | Verdict | Why |
| --- | --- | --- |
| Correct results | Needs work | One macro bug and one outdated piece of documentation. Both are small. |
| Tests | Needs work | Broad and careful, but with three specific gaps. |
| Safety and concurrency | Fine | Sound as far as I could read. Some unsafe functions do not state their rules. |
| Guardrails and build | Fine | CI is strong. One build probe uses an older Rust edition than the crate. |
| Failures | Strong | The one reported panic cannot happen. |
| Structure | Strong | One deliberate cycle between the crate root and `error`. |
| Responsibilities | Strong | Only three long functions, all of them flat lists of test cases. |
| Boundaries and IO | Not checked | These rules need project settings, and there are none. |

## Correct results

### 1. Misplaced macro token: `ensure!` loses values for nested generics

When `ensure!(a == b)` fails, the message normally ends with both values, such as `(2 vs 3)`. To do that, a macro splits the condition into a left side, an operator and a right side. One of its rules puts a closing `>>` outside the left side instead of inside it. The split then fails, and the macro falls back to a message without values.

This affects any comparison where two generic lists close together. For example, `ensure!(it.collect::<Vec<_>>().len() == 3)` should end in `(2 vs 3)`, but the values are missing. The condition is still evaluated correctly, so no wrong result gets through. The person reading the error pays: they do not see what the values were.

- **Evidence:** found by reading. [`src/ensure.rs:626`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/ensure.rs#L626) has `{($($buf)*) $rangle $($parse)*}`. The matching rule at [`src/ensure.rs:578`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/ensure.rs#L578) has `{($($buf)* $rangle) $($parse)*}`. The extra item no longer fits the three-part pattern at [`src/ensure.rs:106`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/ensure.rs#L106), so the catch-all at [`src/ensure.rs:879`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/ensure.rs#L879) takes over. I traced this by hand and did not run it. A script that compared the simple token-moving rules found no other misplaced token. No test in `tests/test_ensure.rs` closes two nested generic lists with `>>`.
- **Fix:** move `$rangle` inside the parentheses on line 626. Add a test such as `ensure!(Vec::<Vec<u8>>::new().len() == 1)` that expects `(0 vs 1)`. The existing helper checks for ` vs ` on every compiler, so this test would not depend on nightly.
- **Why you might leave it:** the check itself still works and only the message is poorer. That is a weak reason, because the fix moves one token.

### 2. Misleading documentation: `Error::backtrace` recommends a feature that does nothing

The documentation says that on compilers older than Rust 1.65, `backtrace()` needs the `backtrace` feature. It shows the `Cargo.toml` lines to copy. The crate now requires Rust 1.68, and its own `Cargo.toml` says that this feature "HAS NO EFFECT". Readers may add a useless setting, or think that they need one.

- **Evidence:** found by reading. The advice is at [`src/error.rs:403`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/error.rs#L403) to line 412. The feature is at [`Cargo.toml:17`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/Cargo.toml#L17) to line 19, and the minimum Rust version is at [`Cargo.toml:12`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/Cargo.toml#L12). "If using Rust 1.65" also remains in [`README.md:78`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/README.md#L78) and [`src/lib.rs:131`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/lib.rs#L131), where it is now always true.
- **Fix:** delete the "Stability" section and the "If using Rust 1.65" condition. Say instead that `backtrace()` needs the default `std` feature.
- **Why you might leave it:** the extra feature is harmless, and old lockfiles may still use old compilers. But those builds get an older anyhow with its own documentation.

## Tests

### 3. Weak assertion: no test reads a custom `ensure!` message

`ensure!(condition, "message {}", value)` is a common way to call this macro. Only one test makes such a call fail, and it only checks that some error came back. If the macro dropped the message or its values, the tests would still pass. The forms that take a plain message or an error value are never made to fail at all.

- **Evidence:** `weak-test-assertion` at [`tests/test_macros.rs:46`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/tests/test_macros.rs#L46). The three forms with a message are at [`src/ensure.rs:920`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/ensure.rs#L920) to line 934. All 101 `assert_err` lines in `tests/test_ensure.rs` cover the form without a message.
- **Fix:** compare the text at line 46 with `This is not correct, v: 1`. Add one failing case for a plain message and one for an error value, and downcast the second to its type.
- **Why you might leave it:** `ensure!` passes messages to the same internal macro as `bail!`, and `bail!` messages are tested. The step from `ensure!` to that macro is not.

### 4. Stale test gate: the backtrace test only runs on nightly

`test_backtrace` is replaced by an empty, ignored test on stable and beta, with the reason "requires nightly". That is no longer true. `Error::backtrace()` exists on every supported compiler when `std` is on. Most users run stable, which has its own code for finding a backtrace through layers of context, and no test calls the public method there.

Even on nightly, the test throws the result away. It only shows that the call does not panic.

- **Evidence:** `weak-test-assertion` at [`tests/test_backtrace.rs:6`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/tests/test_backtrace.rs#L6). The ignored version is at lines 3 to 6. The method is at [`src/error.rs:413`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/error.rs#L413), and the stable-only code is at [`src/error.rs:816`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/error.rs#L816) to line 820 and [`src/error.rs:900`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/error.rs#L900) to line 911. Debug printing does reach that code through [`src/fmt.rs:48`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/fmt.rs#L48), but no test checks what it finds. I also expect the Miri memory check to miss it, because Miri runs on a nightly compiler ([`.github/workflows/ci.yml:131`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/.github/workflows/ci.yml#L131)).
- **Fix:** remove the nightly gate. Then add a case with `.context(...)` that checks that the outer error returns the same backtrace as the original one. Comparing the address before and after adding context works without turning backtraces on.
- **Why you might leave it:** the stable-only code is only 17 lines and is used every time an error is printed with `{:?}`. A crash there would be noticed. A wrong backtrace would not.

### 5. Untested build: the no-std version is compiled but never run

The README says that without `std`, almost all of the API "works the same way". CI checks that this version compiles, but no job runs a test on it. Its code differs: backtraces are removed, and the error trait comes from another place. Before Rust 1.81, the crate even uses its own replacement trait.

- **Evidence:** found by reading. [`.github/workflows/ci.yml:42`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/.github/workflows/ci.yml#L42) and [`.github/workflows/ci.yml:68`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/.github/workflows/ci.yml#L68) run `cargo check --no-default-features`. The only test commands are at lines 41 and 133, both with default features. The differences are at [`src/lib.rs:269`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/lib.rs#L269) to line 283 and [`src/backtrace.rs:4`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/backtrace.rs#L4) to line 43.
- **Fix:** add `cargo test --no-default-features` to the stable job. Limit the backtrace test to builds with `std`. I did not try this, so other tests may need the same limit.
- **Why you might leave it:** most of the code is shared with the `std` build, and the compiler catches many mistakes in the rest.

## Safety and concurrency

### 6. Missing safety contracts: 11 unsafe items do not state their rules

An unsafe function has rules that the compiler cannot check, so the caller must know them. The functions that handle erased errors in `error.rs` each state theirs in one line. Ten other unsafe functions do not, and neither do the two lines that declare the internal pointer type `Own<T>` safe to share between threads.

`Own<T>` matters most. It claims to be thread-safe for every `T`. That only holds because `Error::construct` accepts nothing but thread-safe errors, in a different file. Someone who adds a second way to build an `Error` gets no warning from the compiler.

- **Evidence:** `unsafe-outside-allowed-modules`, 11 of its 51 findings.
  - Thread safety: [`src/ptr.rs:13`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/ptr.rs#L13), which also covers line 15. The real guarantee is at [`src/error.rs:284`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/error.rs#L284).
  - Pointer functions: [`src/ptr.rs:44`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/ptr.rs#L44), [`src/ptr.rs:119`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/ptr.rs#L119), [`src/ptr.rs:169`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/ptr.rs#L169) and [`src/ptr.rs:175`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/ptr.rs#L175).
  - Error functions: [`src/error.rs:950`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/error.rs#L950), [`src/error.rs:957`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/error.rs#L957), [`src/error.rs:968`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/error.rs#L968), [`src/error.rs:993`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/error.rs#L993), [`src/fmt.rs:7`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/fmt.rs#L7) and [`src/fmt.rs:20`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/fmt.rs#L20).
- **Fix:** add one `// Safety:` line to each. For `Own<T>`, say that every value comes from `Error::construct`, which requires `Send + Sync`.
- **Why you might leave it:** I found no misuse. All of this is private to the crate, and CI runs Miri. This helps future editors, not today's users.

## Guardrails and build

### 7. Configuration drift: the build probe uses an older Rust edition

Before building, `build.rs` compiles `src/nightly.rs` alone to see whether the compiler supports a nightly feature. It uses the 2018 edition, but the crate is built with 2021. If that file ever uses something that differs between the two, the probe can give the wrong answer. Then the feature is silently lost, or the real build fails.

- **Evidence:** found by reading. [`build.rs:126`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/build.rs#L126) has `--edition=2018`, and [`Cargo.toml:8`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/Cargo.toml#L8) has `edition = "2021"`.
- **Fix:** change the probe to `--edition=2021`.
- **Why you might leave it:** nothing I saw in the 58-line file behaves differently today, and a nightly CI check ([`src/lib.rs:239`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/lib.rs#L239)) would catch a failed probe.

## What is good

- **Unsafe code is contained.** Erased errors go through one function table and three small pointer types. The layout rules that casts depend on are written next to the types ([`src/error.rs:913`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/error.rs#L913) and [`src/error.rs:932`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/error.rs#L932)).
- **Ownership is tested, not assumed.** The tests track when each layer of an error is dropped, for downcasts to the top, middle and bottom layer ([`tests/test_context.rs:120`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/tests/test_context.rs#L120) to line 165).
- **CI checks a lot.** It covers four compiler versions, the minimum supported version, minimal dependency versions, Windows, strict Clippy and Miri.
- **`ensure!` fails safely.** A condition that the macro cannot split is still evaluated as written. This is why problem 1 costs a message and not a wrong result.
- **Odd choices are explained.** Comments say why the code avoids `map_err` ([`src/context.rs:50`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/context.rs#L50)) and why macro dispatch works the way it does ([`src/kind.rs:1`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/kind.rs#L1)).

## Leave alone

| Finding | Count | Why |
| --- | --- | --- |
| Unsafe blocks inside functions that state their rule | 11 | The `// Safety:` line above each function covers the block. |
| Unsafe blocks where an `Error` or `ErrorImpl` passes its own pointer | 14 | The pointer and its function table are always created together. |
| Unsafe blocks inside other unsafe functions | 10 | They pass on the caller's duty. Problem 6 covers the functions themselves. |
| Unsafe code explained in ordinary words | 3 | `construct` and `vtable` state their assumptions, only without the word "Safety". |
| Unsafe blocks in the `ensure!` text buffer | 2 | The length is checked before the copy, and only whole strings are stored. |
| `unwrap()` in `root_cause` ([`src/error.rs:453`](https://github.com/dtolnay/anyhow/blob/d31ea48146d747359f550c4df79914b9c75aeefe/src/error.rs#L453)) | 1 | The chain always contains at least the error itself. |
| Cycle between the crate root and `error` | 1 | The public `Error` type and its internals are one unit. |
| Long test functions | 3 | Flat lists of inputs and expected messages. Splitting them would not help. |
| Error tests that do not look at the error | 2 | One checks that code compiles without the prelude. In the other, only one failure is possible. |
| Tests reported as having no assertion | 4 | False alarms. They check through `trybuild`, `unwrap_err()` or the compiler. |

## What was checked

**Findings.** The scan gave 64 findings, all advisory. After triage, 13 are worth fixing, 47 are fine as they are, and 4 are false alarms. The 13 findings belong to problems 3, 4 and 6. The other four problems were found by reading and are not in these counts.

| Theme | Findings | Fix | Keep | False alarm |
| --- | --- | --- | --- | --- |
| Safety and concurrency | 51 | 11 | 40 | 0 |
| Tests | 8 | 2 | 2 | 4 |
| Responsibilities | 3 | 0 | 3 | 0 |
| Structure | 1 | 0 | 1 | 0 |
| Failures | 1 | 0 | 1 | 0 |

**No findings.** No rule fired for repeated code, types and state, or growth. That is not proof that they are clean. Boundary rules were not checked, because they need settings that this project does not have.

**The scan was partial.** 22 places could not be analyzed fully: 21 depend on build conditions that the tool cannot decide, and one is a test macro. They are in `src/backtrace.rs`, `src/context.rs`, `src/error.rs`, `src/lib.rs`, `src/macros.rs`, `src/wrapper.rs`, `tests/compiletest.rs` and `tests/test_context.rs`. I read those places myself. The scan covered the library and the tests, not `build.rs`.

**Second scan.** A scan without default features gave 48 findings, all of them also in the first scan. It was partial too, with 66 places not fully analyzed.

**Reading.** I opened every flagged place, and read the library code, `build.rs`, the CI file and most of the tests. In `tests/test_ensure.rs` I read the flagged tests only in part and searched the rest. I did not build, test or run anything. The local copy has only one commit, so I could not check when a problem appeared.

**Diagrams.** There are none, because no fix changes how the parts connect.

To repeat the scans, run these in the project folder:

```sh
deeplint-rs check --format ndjson > ../report.ndjson
deeplint-rs check --no-default-features --format ndjson > ../report-nostd.ndjson
```

The verdict for each finding is in `ledger.ndjson`, saved next to this report.
