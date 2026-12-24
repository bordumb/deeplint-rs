# Architecture report: ripgrep

Commit [`3e85c6c`](https://github.com/BurntSushi/ripgrep/commit/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f) · 2026-12-24 · deeplint-rs 0.1.0 · default settings, default features, target `aarch64-apple-darwin`

## The short version

ripgrep is in good shape: small crates, careful errors, and comments that explain the odd parts. The main problem is in the `ignore` crate, where the single-threaded and parallel directory walkers each carry their own copy of the same policy, and the copies have drifted. Fix the single-threaded walker first: with a minimum depth set, it skips ignore files and can crash. Then correct the `grep-cli` default that promises to avoid a deadlock but does not.

Nothing was built or run. Every problem below comes from reading the code.

| Fix first | Problem | Where | Size |
| --- | --- | --- | --- |
| 1 | Unbalanced stack. The single-threaded walker loses ignore rules, and can panic, when `min_depth` is set. | [`crates/ignore/src/walk.rs:1265`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/walk.rs#L1265) | Medium |
| 2 | Broken contract. `async_stderr` is documented as on by default, but it is off. | [`crates/cli/src/process.rs:83`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/cli/src/process.rs#L83) | Small |
| 3 | Shotgun surgery. The "skip this entry?" policy lives in both walkers and has drifted. | [`crates/ignore/src/walk.rs:1918`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/walk.rs#L1918) | Medium |
| 4 | Duplicated precedence rule. `matched_ignore()` writes out the same step twice. | [`crates/ignore/src/dir.rs:590`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/dir.rs#L590) | Small |
| 5 | Dead guardrail. A check in two printers can never fire. | [`crates/printer/src/standard.rs:737`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/printer/src/standard.rs#L737) | Small |

## Scorecard

| Theme | Verdict | Why |
| --- | --- | --- |
| Structure | Fine | Crates are layered cleanly. The module cycles stay inside one crate each and cost nothing we could find. |
| Responsibilities | Fine | 34 long functions, but most are one ordered procedure or a flat list of cases. |
| Repeated code | Needs work | Skip policy, ignore precedence and context reporting are each written more than once. |
| Failures | Needs work | One reachable panic and one misleading deadlock promise. The other flagged unwraps we read are sound. |
| Types and state | Fine | One wildcard hides missing shell completions. One doc comment contradicts the code. |
| Tests | Fine | Broad coverage. Two tests cannot fail and one has been switched off. |
| Guardrails and build | Fine | Version minimums differ between crates, but each dependency we compared resolves to one version. |

## Failures

### 1. Unbalanced stack: `Walk::next()` forgets directories it never saw

The single-threaded walker keeps a stack of ignore rules. It pushes when it enters a directory and pops when it leaves. With `min_depth` set, `walkdir` hides the shallow directories, so the push never happens, but the pop still does.

Two things go wrong for users of the `ignore` crate:

- **Rules go missing.** With `min_depth(Some(2))`, the root's own `.gitignore` and `.ignore` are never loaded. Files they exclude are returned. The parallel walker loads them, so the two disagree.
- **It can panic.** With `standard_filters(false)`, links not followed, and `min_depth(Some(1))`, the stack has only its base. The last pop calls `unwrap()` on nothing.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    A1["walkdir"] -->|"deep entries only"| B1["Walk::next"]
    B1 -->|"enter: push, deep directories only"| C1["Ignore rule stack"]
    B1 -->|"leave: pop, every directory"| C1
  end
  subgraph suggested ["Suggested"]
    direction LR
    A2["walkdir"] -->|"every entry"| B2["Walk::next"]
    B2 -->|"enter: push, every directory"| C2["Ignore rule stack"]
    B2 -->|"leave: pop, every directory"| C2
    B2 --> D2["Depth check"] -->|"deep entries only"| E2["Caller"]
  end
  current ~~~ suggested
```

The caller is not drawn in "Current" because the depth check happens before `Walk::next()` there.

- **Evidence:** `min_depth` is handed to `walkdir` at [`crates/ignore/src/walk.rs:634`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/walk.rs#L634). Leave events come from depth alone at [`crates/ignore/src/walk.rs:1344`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/walk.rs#L1344). The pop is [`crates/ignore/src/walk.rs:1265`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/walk.rs#L1265), which `library-panic-surface` flagged. When every filter is off, no parent rules are added: [`crates/ignore/src/dir.rs:208`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/dir.rs#L208). The existing test at [`crates/ignore/src/walk.rs:2563`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/walk.rs#L2563) has no ignore files and keeps the default filters, so it misses both. That `walkdir` hides shallow entries is inferred from what that test expects; its source is not in this repository.
- **Fix:** stop passing `min_depth` to `walkdir`. Let `Walk::next()` see every directory, load its rules, and hold back shallow entries, as the parallel walker does at [`crates/ignore/src/walk.rs:1813`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/walk.rs#L1813). Add an ignore file and a filters-off case to the test.
- **Why you might leave it:** the `rg` program never sets `min_depth`, so only library users are affected. That limits the reach, not the fault.

### 2. Broken contract: `async_stderr` is off, and the docs say it is on

`CommandReaderBuilder` runs a child process and reads its output. Its docs say error output is read on a separate thread by default, to prevent deadlocks. The type derives `Default`, so the flag starts as `false`.

A child that fills its error pipe then waits for a reader. The reader is waiting for the child's normal output. Both hang. `DecompressionReaderBuilder` makes the same promise and inherits the same default.

- **Evidence:** found by reading. Derived default at [`crates/cli/src/process.rs:83`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/cli/src/process.rs#L83). Promises at [`crates/cli/src/process.rs:131`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/cli/src/process.rs#L131), [`crates/cli/src/process.rs:146`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/cli/src/process.rs#L146), [`crates/cli/src/decompress.rs:349`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/cli/src/decompress.rs#L349) and [`crates/cli/src/decompress.rs:382`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/cli/src/decompress.rs#L382). `rg` turns the flag on for `--pre` and `-z` at [`crates/core/search.rs:56`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/core/search.rs#L56) and [`crates/core/search.rs:74`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/core/search.rs#L74), but `--hostname-bin` uses the default at [`crates/core/flags/hiargs.rs:1517`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/core/flags/hiargs.rs#L1517).
- **Fix:** write `Default` by hand with `async_stderr: true`. That corrects both builders.
- **Why you might leave it:** each command would start one more thread, and most commands print little to stderr. If that matters more, correct the docs and set the flag for `--hostname-bin`.

## Repeated code

### 3. Shotgun surgery: both walkers decide what to skip

The parallel and single-threaded walkers each check the ignore rules, the stdout file, the size limit and the caller's filter. A comment in one tells the reader to go and look at the other. The copies already differ:

- **When the stdout check fails on a directory,** the parallel walker reports the error and drops the directory. The single-threaded one reports it, still descends, and never pushes that directory's rules. The later pop then removes the wrong rules, as in problem 1.
- **When a file is too large,** the parallel walker still calls the caller's filter. The other does not.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    A1["Walk, one thread"] --> B1["skip_entry: 4 checks"]
    C1["Worker, parallel"] --> D1["generate_work: same 4 checks"]
    E1["IncrementalIgnore"] --> F1["Own checks, no directory entry"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    A2["Walk, one thread"] --> B2["Shared skip check: 4 checks"]
    C2["Worker, parallel"] --> B2
    E2["IncrementalIgnore"] --> F2["Own checks, no directory entry"]
  end
  current ~~~ suggested
```

`IncrementalIgnore` stays separate. It checks bare paths and has no directory entry to share, so some repetition remains.

- **Evidence:** found by reading. `skip_entry()` is [`crates/ignore/src/walk.rs:1175`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/walk.rs#L1175) and the parallel copy starts at [`crates/ignore/src/walk.rs:1951`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/walk.rs#L1951). The early return without a push is [`crates/ignore/src/walk.rs:1270`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/walk.rs#L1270). On Unix the stdout check rarely fails, because inode numbers are compared first. Elsewhere every directory goes on to be opened: [`crates/ignore/src/walk.rs:2199`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/walk.rs#L2199).
- **Fix:** move the four checks into one function that takes the rules and an entry, and call it from both walkers. On an error for a directory, the single-threaded walker should also skip the directory and push an empty rule set.
- **Why you might leave it:** the walkers are tuned separately, and the order of checks matters for speed. One shared function can keep that order.

### 4. Duplicated precedence rule: `matched_ignore()` says it twice

This 137-line function decides which ignore file wins. It has one loop for directories inside the search and another for directories above it. Both loops contain the same four checks and the same "stop at a git repository" step. Only the path differs.

Anyone who changes how git boundaries work must edit both. If they miss one, `rg` ignores different files depending on where it was started.

- **Evidence:** the loops start at [`crates/ignore/src/dir.rs:605`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/dir.rs#L605) and [`crates/ignore/src/dir.rs:670`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/dir.rs#L670). They agree today. Flagged by `long-function` and `deep-nesting`.
- **Fix:** put the five partial results in a small struct with one `visit(ig, path)` method. Call it from both loops.
- **Why you might leave it:** this is hot code, and the copies have not drifted. An inlined method should cost nothing, but measure it with the existing benchmarks.

### 5. Dead guardrail: the "empty match at the end" check never fires

The standard and JSON printers both remove a trailing empty match after collecting matches. The helper that collects them already stops before that point, so there is never anything to remove. The two copies even compare against different limits.

Let $s$ be where a match starts, and $r_0$ and $r_1$ the start and end of the searched range. The helper only passes on matches with $s < r_1$. The printer stores $s - r_0$, then asks if that is at least $r_1$ (standard) or the buffer length $n$ (JSON):

$$s - r_0 \le s < r_1 \le n$$

So the answer is always no. A reader who trusts the comment will believe a case is handled here when it is not.

- **Evidence:** the checks are [`crates/printer/src/standard.rs:737`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/printer/src/standard.rs#L737) and [`crates/printer/src/json.rs:673`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/printer/src/json.rs#L673). The helper stops at [`crates/printer/src/util.rs:564`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/printer/src/util.rs#L564) and [`crates/printer/src/util.rs:574`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/printer/src/util.rs#L574). `library-panic-surface` flagged the unwraps inside; the dead condition was found by reading.
- **Fix:** delete both checks. If they were meant to catch a real case, write that test first.
- **Why you might leave it:** it does no harm at run time.

### 6. Copy-paste: three functions report context lines

`sink_before_context()`, `sink_after_context()` and `sink_other_context()` share the same steps: check for binary data, count lines, report, and move the position. They differ in one label, and one of them also lowers a counter. A change to line counting or binary detection must be made three times.

- **Evidence:** [`crates/searcher/src/searcher/core.rs:543`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/searcher/src/searcher/core.rs#L543), [`crates/searcher/src/searcher/core.rs:572`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/searcher/src/searcher/core.rs#L572) and [`crates/searcher/src/searcher/core.rs:604`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/searcher/src/searcher/core.rs#L604). `function-similarity` scored the pairs 0.89 to 0.97.
- **Fix:** one `sink_context(buf, range, kind)`. Lower the counter in the "after" case only.
- **Why you might leave it:** they are short, sit side by side, and have not drifted.

## Types and state

### 7. Misleading contract: `is_within_depth()` contradicts its docs

The docs say this method is always `true` for a file. The code returns `false` for a file that is too shallow or too deep. A caller who trusts the docs will read a depth result as an ordinary match.

- **Evidence:** found by reading. The promise is [`crates/ignore/src/incremental.rs:569`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/incremental.rs#L569). The code is [`crates/ignore/src/incremental.rs:299`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/incremental.rs#L299) and [`crates/ignore/src/incremental.rs:303`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/incremental.rs#L303). The tests check this method for directories and stdin, not for files outside the limits.
- **Fix:** correct the docs, and add a test for a file outside the limits.
- **Why you might leave it:** `is_ignore()` is right in both cases, and most callers need only that.

### 8. Hidden gap: Nushell completions drop two kinds of value

Each flag says what kind of value it takes. The Nushell generator handles three of the five kinds and sends the rest to a wildcard, which offers a plain string. `--encoding`, `--pre` and `--hostname-bin` lose their completions. The Fish generator covers both kinds. The compiler cannot warn about the gap because of the wildcard.

- **Evidence:** [`crates/core/flags/complete/nushell.rs:59`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/core/flags/complete/nushell.rs#L59), against [`crates/core/flags/complete/fish.rs:33`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/core/flags/complete/fish.rs#L33) and [`crates/core/flags/complete/fish.rs:41`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/core/flags/complete/fish.rs#L41). Flagged by `wildcard-internal-enum-match`.
- **Fix:** name every kind. Offer a path for programs and a list for encodings.
- **Why you might leave it:** the encoding list uses shell patterns that work in Fish and Zsh, so Nushell needs its own expanded list. Naming the kinds is still free.

## Tests

### 9. Tests that cannot fail: `scratch()` and `available_shorts()`

`scratch()` prints search results and checks none of them. `available_shorts()` prints unused flag letters. Both show up as passing tests, but neither would notice wrong output.

- **Evidence:** [`crates/searcher/src/searcher/glue.rs:1495`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/searcher/src/searcher/glue.rs#L1495) and [`crates/core/flags/defs.rs:7994`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/core/flags/defs.rs#L7994). Flagged by `weak-test-assertion`.
- **Fix:** delete `scratch()` or compare its output. Mark `available_shorts()` as ignored, with a reason that says it is a tool for maintainers.
- **Why you might leave it:** they are cheap, and `scratch()` would still catch a crash on invalid UTF-8.

### Not decided: a test that is switched off

`candidate_lines()` is ignored until "inner literal extraction works" ([`crates/regex/src/matcher.rs:661`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/regex/src/matcher.rs#L661)). That feature now exists and is used at [`crates/regex/src/matcher.rs:78`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/regex/src/matcher.rs#L78). Run the test with `--ignored`: if it passes, switch it back on.

## What is good

- **Clean layers.** `grep-matcher` depends on no other crate in the project. The searcher, printers and regex engines build on it.
- **Honest comments.** Known compromises are written down next to the code, such as the memory-map risk at [`crates/core/flags/hiargs.rs:249`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/core/flags/hiargs.rs#L249).
- **Shared walker tests.** `assert_paths()` runs both walkers on the same input ([`crates/ignore/src/walk.rs:2356`](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/crates/ignore/src/walk.rs#L2356)). It is the right place to add the missing cases for problems 1 and 3.
- **Flag checks.** Tests over the whole flag list reject duplicate names, bad characters and missing variable names.

## Leave alone

| Finding | Count | Why |
| --- | --- | --- |
| Long or deeply nested functions | 46 | Read in full. Most are one procedure or one arm per case. `HiArgs::from_low_args()` has 223 lines, but it is a list of separate decisions and a field-by-field copy that the compiler checks. |
| Different dependency minimums | 39 | The crates are published separately, so each states its own minimum. |
| Tests that only check for an error | 39 | Each input has one intended way to fail, and the test does fail if the call succeeds. Includes two smoke tests that fail if a call errors. |
| Unwraps in library code | 32 | The value was checked just before, comes from constant input, or is promised by a documented contract. |
| Module cycles, hubs and visibility | 8 | All inside one crate, around shared types or a deliberate facade. |
| Environment variables | 5 | Reading `PATH` and git's variables is what these functions are for. |
| Other enum wildcards and flag structs | 5 | The default is right in each case, and the flags are independent facts. |
| Test isolation | 2 | One path is never opened. One counter exists to keep tests apart. |
| Repeated JSON serializers | 1 | Each one spells out a separate message type. |
| Pass-through function | 1 | `build_literals()` is public API. |

## What was checked

**Findings:** 190, all advisory. 11 to fix, 178 to keep, 1 undecided. The 11 fall under problems 1, 4, 5, 6, 8 and 9. Problems 2, 3 and 7 were found by reading.

| Theme | Findings |
| --- | --- |
| Responsibilities | 49 |
| Tests | 44 |
| Guardrails and build | 39 |
| Failures | 35 |
| Types and state | 11 |
| Structure | 8 |
| Repeated code | 4 |

**Opened:** the code at every finding, and the callers or helpers behind each problem. **Only counted:** nothing.

**Clean:** no findings for unsafe code or async code. No finding for the other default checks in the themes above, such as swallowed errors and oversized traits.

**Not checked:** Boundaries and IO, and Growth. Those rules need project settings, and the project has none.

**Not analyzed:** the scan was `partial`, with 13 diagnostics. Eight are the `rgtest!` macro, which wraps the integration tests, so test rules did not look inside them. One is a benchmark macro. Four are the optional `arbitrary` feature in `globset`. In a scratch copy with both macros allowed, the count was still 190 and only the four `arbitrary` diagnostics remained. Windows-only code and the `pcre2` feature were not scanned separately.

**Before you contribute any of this:** the project's [AI policy](https://github.com/BurntSushi/ripgrep/blob/3e85c6c148fdce38a99ceeb9d2780dc7b03b4a4f/AI_POLICY.md) bans autonomous agents from contributing. It also asks people to describe issues in their own words. The clone has one commit, so history could not be used as evidence.

**Repeat the run** from the workspace root. The verdict for every finding is in `ledger.ndjson`, next to this report:

```sh
deeplint-rs check --format ndjson > ../report.ndjson
```
