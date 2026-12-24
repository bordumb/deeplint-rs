# Architecture report: just

Commit `debd90f` (release 1.60.0) · 2026-12-24 · deeplint-rs 0.1.0 · no `deeplint.toml`, default features, `aarch64-apple-darwin`

## The short version

`just` is in good shape: errors are typed, dangerous code is small and explained, and most of what the tool flagged should stay as it is. The main problems are at the edges between features. Markdown justfiles and module aliases each work alone, but break quietly when combined with older features. Start with numbers 1 and 2, which are wrong behavior, then switch on the 19 tests that nothing runs.

Nothing was built or run for this report. Both bugs come from reading the code, so confirm each with a test first.

| Fix first | Problem | Where | Size |
| --- | --- | --- | --- |
| 1 | Leaky abstraction. For a Markdown justfile, `Search.justfile` is a temporary copy, and other code treats it as the user's file. | [`src/search.rs:102`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/search.rs#L102) | Medium |
| 2 | Silently ignored override. An override given through a module alias does not reach settings. | [`src/analyzer.rs:204`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/analyzer.rs#L204) | Medium |
| 3 | Tests that never run. Every signal test, and every parallelism test that checks timing or order, is ignored. | [`tests/signals.rs:57`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/tests/signals.rs#L57) | Small |
| 4 | Split dispatch. `Justfile::run()` picks the subcommand a second time and panics on the ones it does not know. | [`src/justfile.rs:190`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/justfile.rs#L190) | Medium |
| 5 | God function. `Analyzer::justfile()` runs the whole analysis in 450 lines. | [`src/analyzer.rs:44`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/analyzer.rs#L44) | Medium |

## Scorecard

| Theme | Verdict | Why |
| --- | --- | --- |
| Failures | Needs work | Errors are typed and clear, but two feature combinations go wrong. |
| Tests | Needs work | Broad integration tests, but 19 never run automatically. |
| Responsibilities | Needs work | Three functions do several jobs. The other long ones are mostly flat matches or straight pipelines. |
| Repeated code | Fine | One small helper is written twice. |
| Structure | Fine | One flat crate with a shared prelude, used consistently. |
| Types and state | Fine | Four catch-all matches, all harmless. |
| Safety and concurrency | Strong | Three `unsafe` sites, all in one file, all explained. |
| Guardrails and build | Strong | Clippy `all` and `pedantic` are errors. Dependency drift only touches two internal tools. |

## Failures

### 1. Leaky abstraction: `Search.justfile` means two different things

`Search.justfile` is usually the file the user wrote. For a `.md` file it is a copy in a temporary folder that is deleted when `just` exits. Only `--fmt` checks for this. The others use the copy as if it were the original:

- `just --edit --justfile README.md` opens the copy. The user's edits are lost.
- The recipe cache is placed next to the copy, so `[cache]` recipes never hit on the next run.
- With `set fallback`, the search for a parent justfile starts above the *temporary* folder, not above the project. It can miss the real parent, or pick up a file from the system temp folder.
- If fallback lands on a Markdown file and `--verbose` is on, an `unwrap()` fails and `just` panics.

The two fallback cases need `--justfile-name` to include a `.md` name.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    M1["README.md"] --> T1["Search.justfile: temporary copy"]
    T1 --> C1["compile"]
    T1 --> E1["--edit"]
    T1 --> K1["recipe cache"]
    T1 --> F1["parent search"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    M2["README.md"] --> O2["Search.origin: the user's file"]
    O2 --> T2["Search.justfile: temporary copy"]
    T2 --> C2["compile"]
    O2 --> E2["--edit"]
    O2 --> K2["recipe cache"]
    O2 --> F2["parent search"]
  end
  current ~~~ suggested
```

- **Evidence:** Found by reading, not reproduced. The copy is made at [`src/search.rs:102`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/search.rs#L102) and [`src/search.rs:135`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/search.rs#L135). It is used by edit ([`src/subcommand.rs:482`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/subcommand.rs#L482)), the cache ([`src/cache.rs:149`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/cache.rs#L149)), and the parent search ([`src/search.rs:175`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/search.rs#L175)). The panic is at [`src/subcommand.rs:235`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/subcommand.rs#L235); `library-panic-surface` reported that function. `tests/markdown.rs` has no test for edit, cache or fallback.
- **Fix:** Add an `origin` path to `Search`. Use it for editing, the cache folder, the parent search and the "Trying" message. Compile from the copy as today. Standard input has no original file, so `--edit` and the cache need an explicit answer there.
- **Why you might leave it:** The README says the code is written to a temporary folder, and Markdown justfiles are a minor feature. But losing an edit without a warning is worse than refusing it. If the full fix is too much, make `--edit` return an error.

### 2. Silently ignored override: module aliases skip settings

`just` applies command-line overrides in two places, and they look up the module differently. The analyzer compares the path as typed. The compiler follows module aliases. So an override through an alias changes what recipes see, but not what settings see.

Take `mod foo`, `alias f := foo`, and a `foo.just` with `dir := 'a'` and `set working-directory := dir`. `just foo::dir=b foo::bar` runs in `b`. `just f::dir=b f::bar` runs in `a`, while `{{dir}}` prints `b`. There is no error.

- **Evidence:** Found by reading, not reproduced. The exact comparison is at [`src/analyzer.rs:204`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/analyzer.rs#L204), and settings are evaluated at [`src/analyzer.rs:281`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/analyzer.rs#L281). The alias-aware lookup comes later, at [`src/compiler.rs:150`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/compiler.rs#L150). Tests cover overrides through an alias ([`tests/overrides.rs:203`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/tests/overrides.rs#L203)) and overrides used in a setting ([`tests/overrides.rs:227`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/tests/overrides.rs#L227)), but not both together.
- **Fix:** Turn alias paths into real module paths once, before analysis, using the parsed files. Then one lookup is enough. Submodules are analyzed before the parent's aliases are resolved, so this cannot be a one-line change in the analyzer.
- **Why you might leave it:** The README only documents overrides by module path. But a test promises that aliases work, and a wrong working directory is a bad way to find out they partly do not.

## Tests

### 3. Tests that never run: 19 ignored tests for parallelism and signals

Five tests in `tests/parallel.rs` and all 14 in `tests/signals.rs` are marked `#[ignore]`. CI runs `cargo test --all`, which skips them, and the project's own justfile never asks for them. A change that breaks `[parallel]` timing, `--jobs` limits, Ctrl-C handling or `[continue]` would still pass CI. Only one of the 19 says why it is ignored.

- **Evidence:** `test-isolation-hazard`, 19 findings, all opened. See [`tests/parallel.rs:4`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/tests/parallel.rs#L4) and [`tests/signals.rs:57`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/tests/signals.rs#L57). The CI command is at [`.github/workflows/ci.yaml:107`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/.github/workflows/ci.yaml#L107). The one explanation is at [`tests/signals.rs:234`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/tests/signals.rs#L234). Some parsing, output and error tests for these features do run.
- **Fix:** Add a CI job on Linux and macOS that runs `cargo test --test integration -- --ignored --test-threads=1`. Give each `#[ignore]` a reason.
- **Why you might leave it:** These tests sleep and measure time, so they may fail on a busy machine. A separate job that does not block merging still gives a signal. The maintainer may also run them by hand, which the repository does not show.

## Responsibilities

### 4. Split dispatch: `Justfile::run()` chooses the subcommand again

`Subcommand::execute()` already knows which subcommand is running. It then calls `Justfile::run()`, which looks at the configuration and chooses again. That function has 197 lines and holds three separate programs: run recipes, run a command, and print variables. Any other subcommand hits `unreachable!()`, so a wrong call compiles and then panics.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    E1["Subcommand::execute"] --> J1["Justfile::run: 197 lines"]
    J1 --> R1["run recipes"]
    J1 --> C1["run a command"]
    J1 --> V1["print variables"]
    J1 --> P1["other: panic"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    E2["Subcommand::execute"] --> R2["run_recipes"]
    E2 --> C2["run_command"]
    E2 --> V2["evaluate"]
    R2 --> S2["evaluate_scopes"]
    C2 --> S2
    V2 --> S2
  end
  current ~~~ suggested
```

The panic box is gone because each caller names the function it wants. `evaluate_scopes` exists today and is already shared; the top picture leaves it out.

- **Evidence:** `long-function` and `deep-nesting` (five levels) at [`src/justfile.rs:190`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/justfile.rs#L190). The second choice is at [`src/justfile.rs:202`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/justfile.rs#L202) and the panic at [`src/justfile.rs:385`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/justfile.rs#L385). Two of the three branches ignore the `arguments` they are given, so the caller passes an empty list ([`src/subcommand.rs:109`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/subcommand.rs#L109)).
- **Fix:** Split it into `run_recipes`, `run_command` and `evaluate`, each taking only what it needs. `execute()` keeps its own `unreachable!()` for subcommands it handled earlier ([`src/subcommand.rs:128`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/subcommand.rs#L128)); that is a smaller, separate cleanup.
- **Why you might leave it:** The three calls are correct today, and the branches share some setup.

### 5. God function: `Analyzer::justfile()` does the whole analysis

This function turns parsed files into a checked justfile. It has 450 lines, six levels of nesting and 11 parameters besides `self`. It collects items, removes duplicates, applies overrides, evaluates settings, checks recipes, resolves aliases and picks the default recipe. The stages must run in this order, but only their position says so. Number 2 is an ordering problem inside this function.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    A1["Analyzer::justfile: 450 lines, 7 stages"] --> J1["Justfile"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    A2["Analyzer::justfile"] --> B2["collect items"] --> C2["resolve variables and overrides"] --> D2["evaluate settings"] --> E2["check recipes"] --> F2["resolve aliases and default"] --> J2["Justfile"]
  end
  current ~~~ suggested
```

The lower picture groups the seven stages into five steps.

- **Evidence:** `long-function` and `deep-nesting` at [`src/analyzer.rs:44`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/analyzer.rs#L44). The stages start at lines 69, 150, 204, 231, 307, 371 and 436. `analyze()` lists the same 11 parameters only to pass them on ([`src/analyzer.rs:16`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/analyzer.rs#L16)).
- **Fix:** Start with the two cleanest cuts: the item loop and the alias block. Group the parameters that describe one module (name, path, doc, groups, private) into a struct.
- **Why you might leave it:** It reads top to bottom, and many error tests cover it. Splitting adds structs that carry state between steps. Do it when you fix number 2, not on its own.

### 6. Mixed calculation and output: `list_module()`

`Subcommand::list_module()` prints `just --list`. In 331 lines it groups recipes, matches aliases, measures column widths and prints, using 15 print calls. The layout cannot be checked without starting the program and reading its output. That makes each new listing option harder to add safely.

- **Evidence:** `long-function` and `deep-nesting` (five levels) at [`src/subcommand.rs:653`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/subcommand.rs#L653). Widths are computed at [`src/subcommand.rs:742`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/subcommand.rs#L742) and looked up again while printing at [`src/subcommand.rs:921`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/subcommand.rs#L921).
- **Fix:** Build a list of groups and entries first, with widths included. Then print it in a short second function.
- **Why you might leave it:** The integration tests check the exact text, which is what users see. This is the least urgent of the three.

## Repeated code

### 7. Reinvented helper: `cache_status()` rewrites `env_var()`

`Recipe::cache_status()` reads an environment variable with a seven-line `match`. The crate already has `env_var()`, which does exactly the same, including the error. If one changes, the other can be missed.

- **Evidence:** Found by reading; no rule reported the copy. Compare [`src/recipe.rs:557`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/recipe.rs#L557) with [`src/lib.rs:225`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/lib.rs#L225).
- **Fix:** Replace the `match` with `env_var(&name)?`.
- **Why you might leave it:** It is seven lines and correct today.

## What is good

- **Errors carry context.** Failures are enum variants with the path, recipe or source position, not strings. Messages point at the line.
- **A closed pipe is not a crash.** The crate has its own `print!` that ignores a broken pipe and reports other write errors ([`src/print.rs:19`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/src/print.rs#L19)).
- **The dangerous code is contained.** All three `unsafe` sites are in `src/signals.rs`, each with a `SAFETY` comment.
- **The test helper is strict.** `Test` checks exit status, standard output and standard error every time, and the compiler warns if a test is never finished ([`tests/test.rs:6`](https://github.com/casey/just/blob/debd90f78f42da6b74bfd405435ed4c9fe5d84dd/tests/test.rs#L6)).
- **New variants are hard to forget.** Matches on expressions, settings and attributes mostly list every case.

## Leave alone

| Finding | Count | Why |
| --- | --- | --- |
| Other long or nested functions | 83 | Mostly one simple arm per case, such as the 672-line error formatter, or steps in a straight line, such as `run_script()`. Some are tests that are mostly data. |
| Other possible panics | 56 | Each is guarded by an earlier check, a regular expression, or an absolute path. `which()` looks risky, but `PATH` has already been checked as Unicode. |
| Environment reads and statics | 12 | Reading the environment is part of the job. The two statics belong to the signal handler. |
| Tests "without assertions" in `tests/` | 11 | False alarm. They assert through a local `case()` helper. |
| Hubs and import cycles | 9 | Modules import a shared prelude from `lib.rs`. That is the project's style, and splitting it would not separate any behavior. |
| Dependency versions that differ | 8 | They involve two unpublished tools, `action-versions` and `generate-book`. |
| Smoke tests in `src/` | 5 | The call panics if it fails, which is what each test checks. |
| Catch-all matches | 4 | The other cases need no work there. |
| Fallback in shell completion | 1 | If the shell sends no position, completing the last word is right. |

## What was checked

215 findings, all advisory. After triage: 26 to fix, 178 to keep, 11 false alarms. The 26 are four problems and one panic: 19 ignored tests (number 3), two findings each for numbers 4, 5 and 6, and the panic in number 1. Numbers 2 and 7 come only from reading.

| Theme | Findings |
| --- | --- |
| Responsibilities | 89 |
| Failures | 58 |
| Tests | 35 |
| Types and state | 16 |
| Structure | 9 |
| Guardrails and build | 8 |

- **Read:** the code at every finding. The two largest error formatters were skimmed for logic, not read line by line.
- **Clean, with no findings:** Repeated code, Safety and concurrency, Growth.
- **Not checked:** Boundaries and IO, because its rules need settings and the project has none.
- **Not fully analyzed:** the scan ended as `partial`. The tool could not decide three conditions: a test-only derive in `src/positional.rs:3`, a Windows-only item in `tests/lib.rs:216`, and a Windows-only ignore in `tests/shell.rs:12`. Windows code was not scanned. A missing finding there proves nothing.
- **Not run:** no build, no tests, no reproduction. The diagrams were not rendered.

To repeat, from the workspace root:

```sh
deeplint-rs check --format ndjson > ../report.ndjson
```

The verdict for each finding is in `ledger.ndjson`, next to this report.
