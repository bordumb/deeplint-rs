# Spec 0005 — Hidden failures, avoidable panics, and reuse candidates

These signals target two habits that leave code correct on the happy path but harder to live with: turning a failure into a normal-looking value, and rebuilding a function that already exists.

## Acceptance criteria

Exercise the installed binary against disposable workspaces and git repositories.

| Scenario | Expected result |
| --- | --- |
| A parse, decode or read becomes an ordinary value: `parse().unwrap_or(0.0)`, `Err(_) => 0`, `unwrap_or_else(\|_\| 7)`, `fs::read(p).unwrap_or_default()`, or the `else` of `let Ok(n) = …` and `if let Ok(n) = …`. | `silent-fallback` reports the function once, with a site for each case: `shape: "default-value"`, `operation`, `fallback`, and any adjacent `comment`. |
| The same failure removes an item: `filter_map(\|r\| r.parse().ok())`, `.map(\|r\| r.parse()).flatten()`, or `let Ok(n) = … else { continue }`. | `silent-fallback` reports `shape: "dropped-item"`. |
| An optional input is parsed inside `and_then`, so absent and malformed input end in the same default. | The site has `absent_and_malformed_merged: true`. |
| The failure stays visible: it is returned as `None` or an error, used, logged, answers a yes/no probe, keeps the original input, uses a default the caller passed in, or falls back to a name such as `FALLBACK_ID` or `Unknown`. | No finding. |
| A comment inside the expression or directly above it or its statement, or the function's summary doc, explains the failure. An unrelated comment, a `# Errors` section, or "returns an error when …" does not. | Explained sites are exempt; the others are reported. |
| A library function calls `unwrap()`, `expect("failed to …")`, `partial_cmp().unwrap()`, `todo!()`, or panics on a read or on its own parameter. | `library-panic-surface` labels each site `unwrap`, `expect-restates-failure`, `float-ordering`, `runtime-input`, `panic!`, `todo!` or `unimplemented!`. |
| `expect()` states an invariant, a lock is poisoned, the input is a literal, `write!` targets a local `String`, the panic is documented under `# Panics` (unfinished code is still reported), `expect` is given something other than text, or the function is a bare `#[test]`. | No finding. |
| `deeplint-rs similar --base REF` runs after a function was rebuilt under another name, committed or not. | Up to three existing functions are ranked, with the calls, types, words and literals they share. |
| A function was moved, reformatted or lightly edited. | It is not treated as new, even when a move comes with a light edit and the same name. A copy that leaves its original in place is new. |
| A file does not parse on either side, `REF` is unusable, or there is no repository. | A diagnostic, `status: "partial"` and exit 2. No function in that file is called new. |

## Rules

| Rule | Default | Scope |
| --- | --- | --- |
| `silent-fallback` | `advisory` | Non-test functions, including binaries |
| `library-panic-surface` | `advisory` | Non-test library functions |

`silent-fallback` recognizes standard-library parsing and reading and common data formats. A workspace function that returns `Result` is not recognized, so its hidden failures are missed. So are `if let Ok(v) = …` without an `else`, and code inside macros whose arguments are not expressions. An `expect()` message is taken at its word: the linter cannot check that the invariant holds. The text behind a named constant is not looked up, so `expect(MESSAGE)` is never reported.

## `similar`

```bash
deeplint-rs similar --base main
```

The command compares the working tree, including uncommitted and untracked files, with the merge base of `REF` and `HEAD`. It only reads: nothing is checked out or downloaded, and the index is not refreshed. It does not need Cargo.

A function is reviewed when it is `new`, or `rewritten`: same identity, but less than half of its body tokens survive. Test modules, the `tests`, `benches`, `examples` and `fuzz` directories of a crate, symbolic links, and bodies under 12 tokens are left out. A pair is skipped when one function appears to call the other, both implement the same trait, or both were added to the same file by this change.

NDJSON output has one `candidate` record per suggestion and a final `similar-summary`. These are not findings, so candidates never change the exit status and `compare` does not accept the report. Output is limited to 40 functions, strongest first; `functions_omitted` counts the rest, and `--limit` raises the cap.

Calls are matched by name, not resolved. A common name such as `parse` counts only when written with its type, so a method call to it is not noticed.

Every reviewed function is compared with every existing one, so very large changes are slow: 12,000 new functions against 24,000 took 23 seconds.

A candidate is a question for a reader. On 24 functions rebuilt under new names in ripgrep and just, the original was among the three candidates 22 times. Most suggestions for ordinary new functions are not duplicates.
