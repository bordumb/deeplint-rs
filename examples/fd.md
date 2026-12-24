# Architecture report: fd

Commit `d5e53849` · 2026-12-24 · deeplint-rs 0.1.0 · default settings (no `deeplint.toml`), default features, target `aarch64-apple-darwin`

## The short version

fd is a healthy, compact codebase: small focused modules, one two-line `unsafe` block, and careful handling of hostile file names. Its main weakness is errors that vanish: a failed write can end with exit code 0, and files whose metadata cannot be read are dropped without a word, even with `--show-errors`. Fix the lost write first. It is a small change in one function.

Everything here comes from reading the code. Nothing was built or run.

| Fix first | Problem | Where | Size |
| --- | --- | --- | --- |
| 1 | Swallowed write error. `--max-results` can lose output and still report success. | [`src/walk.rs:280`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/walk.rs#L280) | Small |
| 2 | Swallowed metadata error. Filters drop unreadable files silently, even with `--show-errors`. | [`src/dir_entry.rs:94`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/dir_entry.rs#L94) | Large |
| 6 | Shotgun surgery. The "keep raw bytes in a pipe" rule was fixed for `--format` but not for coloured output. | [`src/output.rs:126`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/output.rs#L126) | Small |
| 7 | God function. `spawn_senders()` holds seven filters and three other jobs in one closure. | [`src/walk.rs:441`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/walk.rs#L441) | Medium |
| 8 | Cyclic dependency. Twelve of 23 modules lean on each other in a loop. | [`src/dir_entry.rs:61`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/dir_entry.rs#L61) | Large |

Size: Small is one function. Medium is one module. Large crosses modules or crates. Numbers 2 and 8 are Large only because they touch several modules; each step is small.

## Scorecard

| Theme | Verdict | Why |
| --- | --- | --- |
| Failures | Needs work | Four places lose an error or a warning, and one crashes on an error. |
| Responsibilities | Needs work | One closure does most of the search work; the other long functions are fine. |
| Repeated code | Needs work | The rule for writing file names to a pipe lives in three functions that disagree. |
| Structure | Needs work | One import loop covers half the modules, but three small moves break it. |
| Types and state | Fine | Two findings, both sound designs. |
| Safety and concurrency | Strong | One tiny `unsafe` block, and it is correct. |
| Tests | Fine | Broad end-to-end tests. Output and filter decisions have few unit tests. |

## Failures

### 1. Swallowed write error: `ReceiverBuffer::stop()`

fd can lose results and still say it succeeded. Output goes through a `BufWriter`, which holds text back until it is flushed. When `--max-results` is reached in streaming mode, `stop()` returns success without flushing. The writer is then dropped, and Rust ignores any write error during a drop. On a full disk, a script gets a cut-off list and exit code 0.

Two nearby paths also hide errors. `flush()` turns every failure into exit code 1 with no message, so "disk full" looks like a broken pipe. `print()` ignores a broken pipe, so the search goes on until a later flush notices.

- **Evidence:** Found by reading. [`src/walk.rs:219`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/walk.rs#L219) returns through `stop()` before the flush at line 235. [`src/walk.rs:280`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/walk.rs#L280) only flushes, through `stream()`, in buffering mode. [`src/walk.rs:294`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/walk.rs#L294) drops the error text, and [`src/walk.rs:251`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/walk.rs#L251) skips `BrokenPipe`. Without `--max-results`, the last batch is flushed, so the exit code is right.
- **Fix:** Call `self.flush()?` in `stop()` in both modes. In `flush()`, print the error unless it is `BrokenPipe`. In `print()`, return on `BrokenPipe` instead of going on.
- **Why you might leave it:** It needs a failing output and a search that has started streaming, which means over 1,000 results or 100 ms. That is rare, but the fix is a few lines and silent data loss is the worst way to fail.

### 2. Swallowed metadata error: `DirEntry::metadata()`

`--show-errors` promises to show problems such as missing permissions. It does not do so here. `metadata()` turns every error into `None`, and the owner, size and time filters treat `None` as "no match". Someone who runs `fd --size +1G --show-errors` to find large files is never told that some files could not be checked. `--type empty` has the same gap for folders it cannot open.

- **Evidence:** Found by reading. The errors are dropped at [`src/dir_entry.rs:94`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/dir_entry.rs#L94) and [`src/filesystem.rs:106`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/filesystem.rs#L106). The silent skips are at [`src/walk.rs:532`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/walk.rs#L532), [`src/walk.rs:545`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/walk.rs#L545) and [`src/walk.rs:565`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/walk.rs#L565). A `WorkerResult::Error` channel already exists and is used for walk errors at [`src/walk.rs:488`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/walk.rs#L488).
- **Fix:** Keep the `Result` in the cached metadata. When a filter needs metadata and gets an error, send it through the existing error channel. The receiver already hides it unless `--show-errors` is set.
- **Why you might leave it:** Files often disappear during a search, so `--show-errors` would get noisier. That can be handled by skipping `NotFound`.

### 3. Swallowed parse error: ignore files

fd discards one kind of ignore-file error on purpose, but does not say why. The `ignore` crate reports a `Partial` error when some lines of a file could not be used. fd matches that case and does nothing. A user with bad patterns in their `--ignore-file` gets no hint, and files they meant to hide show up.

- **Evidence:** Found by reading: [`src/walk.rs:376`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/walk.rs#L376) and [`src/walk.rs:388`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/walk.rs#L388). Which mistakes arrive as `Partial` depends on the `ignore` crate, which I did not open.
- **Fix:** Print it, at least with `--show-errors`. If silence is wanted, add a comment with the reason.
- **Why you might leave it:** The explicit arm suggests a choice, perhaps to accept ignore files written for other tools. The clone has one commit, so its history could not be checked.

### 4. Crash on a recoverable error: `Opts::normalize_path()`

With `--absolute-path`, fd resolves each search folder and calls `unwrap()` twice. The folder was checked just before, but it can vanish or become unreadable in between. The user then sees a panic instead of an error message.

- **Evidence:** Found by reading: [`src/cli.rs:755`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/cli.rs#L755). The caller, `search_paths()`, already returns a `Result`.
- **Fix:** Return a `Result` from `normalize_path()` and pass the error up.
- **Why you might leave it:** The time window is tiny. This is polish, not a priority.

### 5. Incomplete guard: `--and` without a main pattern

fd warns when a pattern contains `/`, because such a pattern can never match a file name. The check runs only if the main pattern is present. `fd --and a/b` skips it, searches, and finds nothing. That is the silent failure the check was written to stop.

- **Evidence:** Found by reading. The `if let` at [`src/main.rs:180`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/main.rs#L180) wraps the `--and` patterns too, while `run()` accepts them alone at [`src/main.rs:98`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/main.rs#L98). The existing test always gives a main pattern.
- **Fix:** Loop over `opts.pattern.iter()` chained with the `--and` patterns, without the outer `if`. Add a test.
- **Why you might leave it:** Few people use `--and` alone. The fix makes the code shorter, though.

## Repeated code

### 6. Shotgun surgery: how a file name is written to a pipe

Unix file names may contain bytes that are not valid text. fd wants to pass those bytes on unchanged when its output goes to a pipe. That decision is made in three functions, and they disagree. Version 10.5.2 fixed it for `--format` only. With `--color=always` the bytes are still replaced by `�`, so the next tool gets the name of a file that does not exist.

| Output | Raw bytes in a pipe? | Where |
| --- | --- | --- |
| Plain | Yes, but not with `--path-separator` | [`src/output.rs:218`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/output.rs#L218) |
| `--format` | Yes | [`src/output.rs:95`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/output.rs#L95) |
| Coloured | Never | [`src/output.rs:126`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/output.rs#L126) |

- **Evidence:** Found by reading. The rule `long-function` flagged `print_entry_colorized()` for its 64 lines, which are fine; the fault is what it does with the name. The earlier fix is recorded in `CHANGELOG.md` under 10.5.2 (#2189). I found no test that uses `--color=always`.
- **Fix:** Add one helper that takes the name as an `OsStr` and decides between raw bytes and cleaned-up text. Use it in all three functions. Split the coloured path into folder and name before converting it to text.
- **Why you might leave it:** Coloured output is mostly for people, not programs, and such names are rare. But the project has already decided this matters, and fixed it one copy at a time.

## Responsibilities

### 7. God function: `WorkerState::spawn_senders()`

`spawn_senders()` does too much. It has 158 lines, almost all in one closure. The closure rescues broken symlinks, applies seven filters (depth, name, extension, type, owner, size, time), computes colours and sends results. It names a `WalkState` in 19 places, and 14 of them mean "skip this and go on". That is how the lost errors in number 2 stay hidden: a skip for "too small" looks just like a skip for "could not read".

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    A1["spawn_senders: 158 lines"] --> B1["rescue broken symlinks"]
    A1 --> C1["7 filters, inline"]
    A1 --> D1["colours"]
    A1 --> E1["send result"]
    C1 -. "metadata error is lost" .-> F1["skip"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    A2["spawn_senders"] --> B2["rescue broken symlinks"]
    A2 --> C2["check_entry: 7 filters"]
    A2 --> D2["colours"]
    A2 --> E2["send result"]
    C2 --> F2["skip"]
    C2 -- "metadata error" --> E2
  end
  current ~~~ suggested
```

- **Evidence:** [`src/walk.rs:441`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/walk.rs#L441) to line 598, reported by `long-function` and read in full. The six unit tests in `walk.rs` all cover `search_str_for_entry()`. The filter chain is reachable only by running the whole program.
- **Fix:** Move lines 496 to 576 into `check_entry(entry, patterns, config)`, which returns keep, skip or error. Do it together with number 2.
- **Why you might leave it:** This is the hottest code in fd, and the order matters: cheap name checks come before slow metadata reads. Keep the order and measure before and after. The end-to-end tests cover the filters well, so this is about finding faults, not a known wrong result.

## Structure

### 8. Cyclic dependency: twelve modules in one loop

Half of fd's modules form one import loop. deeplint-rs reports eight of them. The real number is twelve, because it misses the re-export of `job` in `exec`. The cost shows in `DirEntry`: to ask for its display path, you must pass a whole `Config` with 35 fields, though it reads only one yes/no value. That method protects users from file names that start with `-`, and it has no unit test.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    W1["walk"] --> X1["exec"]
    X1 -. "re-exports" .-> J1["job"]
    J1 -. "WorkerResult" .-> W1
    J1 --> C1["config"]
    C1 --> X1
    J1 --> X1
    D1["dir_entry"] -. "one yes/no value" .-> C1
    D1 --> S1["filesystem"]
    S1 -. "is_empty" .-> D1
    C1 --> T1["filetypes, cli"]
    T1 --> D1
    T1 --> X1
    T1 --> S1
  end
  subgraph suggested ["Suggested"]
    direction LR
    W2["walk"] --> X2["exec"]
    W2 --> J2["job, owns WorkerResult"]
    J2 --> X2
    J2 --> C2["config"]
    J2 --> D2["dir_entry"]
    C2 --> X2
    C2 --> T2["filetypes, cli"]
    T2 --> D2
    T2 --> X2
    T2 --> S2["filesystem"]
    D2 --> S2
  end
  current ~~~ suggested
```

Dotted arrows are the links to remove. To stay readable, the picture leaves out `output`, `hyperlink`, `fmt` and `fmt::input`, which are also in the loop, and some direct links such as `walk` to `config`.

The effect can be counted. Reach is the share of modules that an average module depends on, directly or not, counting itself. $R(m)$ is the set of modules that $m$ depends on, and $N = 23$ is the number of modules in the program:

$$\text{reach} = \frac{1}{N^2} \sum_{m} \lvert R(m) \rvert = \frac{277}{529} \approx 52\% \quad\longrightarrow\quad \frac{135}{529} \approx 26\%$$

The three moves below cut it in half, and no loop is left.

- **Evidence:** `module-use-cycle` at [`src/cli.rs:14`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/cli.rs#L14). I added the missing link by hand from [`src/exec/mod.rs:18`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/exec/mod.rs#L18). With only the links the tool saw, reach is 205/529, or 39%. The removable links are at [`src/dir_entry.rs:61`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/dir_entry.rs#L61), [`src/filesystem.rs:103`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/filesystem.rs#L103) and [`src/exec/job.rs:3`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/exec/job.rs#L3).
- **Fix:** Three moves. Pass `strip_cwd_prefix` to `stripped_path()` and `into_stripped_path()` instead of `Config`. Make `is_empty()` a method of `DirEntry`. Move `exec/job.rs` out of `exec`, and put `WorkerResult` in it.
- **Why you might leave it:** Rust compiles loops inside one crate without trouble, and fd is small enough to hold in your head. The first move pays off alone, because it makes `stripped_path()` testable. The other two can wait.

## What is good

- **Terminal safety.** [`src/sanitize.rs:8`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/sanitize.rs#L8) stops file names from sending control codes to the terminal. A type wraps the text, so callers do not repeat the rule.
- **Safe commands.** [`src/dir_entry.rs:61`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/dir_entry.rs#L61) keeps `./` in front of names that start with `-`, so tools do not read them as options.
- **Broken symlinks.** [`src/walk.rs:643`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/walk.rs#L643) recovers path and depth from an error chain, and explains why each case is handled or not.
- **Comments that give reasons.** The thread limit at [`src/cli.rs:991`](https://github.com/sharkdp/fd/blob/d5e53849ce96ee1dd8a9a8daa50942bc820d7811/src/cli.rs#L991) says what breaks without it.
- **End-to-end tests.** They check exact output and error text, each in its own temporary folder.
- **Strict CI.** Clippy runs with warnings as errors.

## Leave alone

| Finding | Count | Why |
| --- | --- | --- |
| `overbroad-pub-visibility` | 53 | fd is one program with private modules. Nobody outside can use these items. |
| `weak-test-assertion` | 12 | Each test uses an input that only the intended check can reject. |
| `long-function`, other than number 7 | 10 | Six are lists of test cases. The rest are help text, one settings record, platform choices, and printing in order. |
| `deep-nesting` | 2 | `poll()` is one state machine. `execute_batch()` builds, runs and merges in a straight line. |
| `module-coupling-hub` | 1 | `Config` is the settings record. Number 8 removes the harmful link. |
| `boolean-state-machine` | 1 | `FileTypes` is a set of requested types. Any mix is valid. |
| `wildcard-internal-enum-match` | 1 | The last arm also takes case-insensitive fixed and exact patterns, which become regexes on purpose. |
| `unsafe-outside-allowed-modules` | 1 | It restores the default Ctrl-C action. A `// SAFETY:` comment would help readers. |
| `test-isolation-hazard` | 1 | The deleted working folder is what the test is about. Other tests use absolute paths. |

## What was checked

**Counts.** The scan was complete: 84 advisory findings, 0 errors, 0 diagnostics. After triage: 2 to fix (numbers 7 and 8) and 82 to keep. Numbers 1, 2, 3, 4, 5 and 6 were found by reading and are not in those counts.

| Theme | Findings |
| --- | --- |
| Structure | 55 |
| Responsibilities | 13 |
| Tests | 13 |
| Types and state | 2 |
| Safety and concurrency | 1 |

**Clean in the scan:** Repeated code, Failures, Growth, and Guardrails and build. "Clean" means no rule fired; problems 1, 2, 3, 4, 5 and 6 show the limit of that.

**Not checked:** Boundaries and IO. Its rules need project settings, and fd has none.

**Opened:** every place with a finding, and nearly all of `src/`. Not read in full: the option definitions in `cli.rs`, the end of `fmt/mod.rs`, some unit tests, and most of `tests/tests.rs`.

**Other targets.** Scans for `x86_64-unknown-linux-gnu` (84 findings) and `x86_64-pc-windows-msvc` (81) were also complete and showed no new kind of problem.

**Tool gap.** `module-use-cycle` missed the link made by `pub use self::job::{batch, job}`, so it undercounts the loop.

**If you act on this:** `CONTRIBUTING.md` asks for an issue before a pull request, for a human who understands the change, and for AI use to be stated. Messages to maintainers must be written by a person.

**Diagrams** were not rendered; no Mermaid tool was available.

To repeat the run, from the project folder:

```sh
deeplint-rs check --format ndjson > ../report.ndjson
deeplint-rs check --target x86_64-unknown-linux-gnu --format ndjson > ../report-linux.ndjson
deeplint-rs check --target x86_64-pc-windows-msvc --format ndjson > ../report-windows.ndjson
```

The verdict for each finding is in `ledger.ndjson`, next to this report.
