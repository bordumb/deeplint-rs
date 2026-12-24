# Architecture report: clap

Commit `275db34` · 2026-12-24 · deeplint-rs 0.1.0 · default settings, default features, target `aarch64-apple-darwin`

## The short version

clap is in good shape. The crates have clear jobs, almost no `unsafe`, and nearly every `unwrap` is backed by a check close by. The main problem is **copied rules that no longer agree**: parsing and updating a derived struct behave differently, and so do two ways of naming a subcommand. Start with the two small fixes to error handling (numbers 7 and 8), then repair the update path.

Everything here was read from the code. Nothing was built or run, so confirm each behavior with a test before you change it.

| Fix first | Problem | Where | Size |
| --- | --- | --- | --- |
| 7 | **Crash on a recoverable error**. A failed write panics inside a function that returns `io::Result`. | [`generator/mod.rs:248`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_complete/src/aot/generator/mod.rs#L248) | Small |
| 3 | **Diverged copies**. Updating a struct with a subcommand or an optional group does not follow the parsing rules. | [`args.rs:224`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_derive/src/derives/args.rs#L224) | Medium |
| 8 | **Dead guardrail**. Three derive errors can never appear, so a wrong attribute is ignored. | [`item.rs:377`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_derive/src/item.rs#L377) | Small |
| 9 | **Silent data loss**. An option can vanish from `--help`. | [`help_template.rs:497`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/output/help_template.rs#L497) | Small |
| 1 | **God function**. `Parser::parse()` does six jobs in 429 lines. | [`parser.rs:77`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/parser/parser.rs#L77) | Medium |

## Scorecard

| Theme | Verdict | Why |
| --- | --- | --- |
| Structure | Strong | One small import cycle, and every wildcard re-export is deliberate. |
| Responsibilities | Needs work | Most long functions are simple lists. Two are not. |
| Repeated code | Needs work | Four rules live in two places. In three cases the copies differ. |
| Failures | Needs work | User errors are handled well, but a few failures panic, vanish or mislead. |
| Types and state | Strong | No finding needed a fix. |
| Safety and concurrency | Strong | Six of the eight crates forbid `unsafe`. The one flagged block is explained. |
| Tests | Fine | One test cannot catch a wrong value. |
| Guardrails and build | Fine | The `not(feature)` code supplies fallbacks for features that are off. |

## Responsibilities

### 1. God function: `Parser::parse()`

`Parser::parse()` does too much. It has 429 lines and five levels of nesting. One loop spots subcommands, handles flags, collects option values, picks the positional slot, gathers external subcommands and starts the next parser. These jobs share six changing variables, so a fix to one can disturb the others.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    A1["parse: 429 lines"] --> B1["parse_long_arg"]
    A1 --> C1["parse_short_arg"]
    A1 --> D1["flag results, handled twice"]
    A1 --> E1["positional slot, inline"]
    A1 --> F1["external subcommand, inline"]
    A1 --> G1["parse_subcommand"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    A2["parse: the loop"] --> B2["parse_long_arg"]
    A2 --> C2["parse_short_arg"]
    A2 --> D2["flag_error, shared"]
    A2 --> E2["next_positional"]
    A2 --> F2["parse_external"]
    A2 --> G2["parse_subcommand"]
  end
  current ~~~ suggested
```

The loop and its state stay in `parse()`. Only the steps move.

- **Evidence:** [`parser.rs:77`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/parser/parser.rs#L77), reported by `long-function` and `deep-nesting`. The "equals sign missing" error is built twice, at [line 177](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/parser/parser.rs#L177) and [line 261](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/parser/parser.rs#L261). In the same file, `react()` repeats the "used more than once" rule at lines [1207](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/parser/parser.rs#L1207), [1250](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/parser/parser.rs#L1250) and [1271](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/parser/parser.rs#L1271).
- **Fix:** move the positional choice ([line 320](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/parser/parser.rs#L320)) and the external subcommand branch ([line 435](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/parser/parser.rs#L435)) into their own functions. Give the shared errors and the repeat rule one helper each.
- **Why you might leave it:** the order of the checks is the behavior, and one loop shows that order. Move one step at a time, with no logic change.

### 2. God function: `Item::push_attrs()` in the derive macro

`Item::push_attrs()` has 481 lines. More than half of them, 256 lines, are four near-copies: `default_value_t`, `default_values_t`, `default_value_os_t` and `default_values_os_t`. Each writes the same caching code, with `String` or `OsString`, for one value or many. A change to how defaults are cached must be made in every copy.

- **Evidence:** [`item.rs:426`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_derive/src/item.rs#L426), reported by `long-function`. The copies start at lines [559](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_derive/src/item.rs#L559), [609](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_derive/src/item.rs#L609), [687](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_derive/src/item.rs#L687) and [737](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_derive/src/item.rs#L737).
- **Fix:** move them to two helpers, one for a single value and one for many. Pass in the string type and the conversion.
- **Why you might leave it:** code inside `quote!` is easier to read when it is written out, and these arms look stable.

## Repeated code

### 3. Diverged copies: updating does not follow the parsing rules

`try_update_from()` should [change only what the user typed](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/derive.rs#L82). The derive macro has separate code for parsing and for updating, and the two have drifted apart in three places. People who update an existing struct pay for it.

| The struct has | Parsing | Updating |
| --- | --- | --- |
| A subcommand field | Requires the subcommand's arguments | Still requires them. An enum at the top level does not. |
| `Option<Subcommand>` that is `None`, and no subcommand typed | Stays `None` | Fails with "a subcommand is required" |
| `Option<Args>` that is `None`, and none of its arguments typed | Stays `None` | Fails if the group has a required argument. Otherwise it becomes `Some`. |

- **Evidence:** found by reading. [`args.rs:224`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_derive/src/derives/args.rs#L224) always calls `augment_subcommands`, while flattened fields switch to the update version at [line 251](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_derive/src/derives/args.rs#L251). Parsing checks for presence at lines [470](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_derive/src/derives/args.rs#L470) and [516](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_derive/src/derives/args.rs#L516). Updating skips that check at lines [599](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_derive/src/derives/args.rs#L599) and [632](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_derive/src/derives/args.rs#L632). I found no update test for these three cases in `tests/derive/flatten.rs` or `tests/derive/subcommands.rs`.
- **Fix:** write one failing test per row. Then call `augment_subcommands_for_update` when updating, and reuse the parser's presence checks before building a new value.
- **Why you might leave it:** if the user switches to a different subcommand, its arguments really are required. The later conversion still reports that, but with a plainer error message.

### 4. Diverged copies: two ways to name a subcommand

`_build_subcommand()` and `_build_bin_names_internal()` both work out a subcommand's usage name, binary name and display name. They disagree when the program has no binary name, as with `no_binary_name(true)`. For a command `repl` with a subcommand `ping`, the first gives `ping` and the second gives `repl ping`. The name in the help then depends on which path built it.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    A1["Parsing"] --> B1["_build_subcommand"] --> C1["ping"]
    D1["build, flattened help"] --> E1["_build_bin_names_internal"] --> F1["repl ping"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    A2["Parsing"] --> B2["_build_subcommand"] --> G2["subcommand_names, shared"]
    D2["build, flattened help"] --> E2["_build_bin_names_internal"] --> G2
    G2 --> C2["one agreed name"]
  end
  current ~~~ suggested
```

- **Evidence:** [`command.rs:4526`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/builder/command.rs#L4526) drops the missing parent name. [`command.rs:4597`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/builder/command.rs#L4597) uses the command's name instead. The rules reported the length and nesting. The disagreement was found by reading.
- **Fix:** put the three names in one helper that both functions call. Decide which name is right before you merge them.
- **Why you might leave it:** the difference shows only without a binary name, and any change alters help output that users may have saved in tests.

### 5. Shotgun surgery: the usage line is worked out twice

`write_args()` and `get_required_usage_from()` both expand required arguments, collect groups and sort out positionals. They have 122 and 115 lines, and much of that is the same algorithm. A comment about [issue 2770](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/output/usage.rs#L279) had to be copied along with it. A fix in one can leave the usage line and the "missing argument" error telling different stories.

- **Evidence:** [`usage.rs:254`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/output/usage.rs#L254) and [`usage.rs:378`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/output/usage.rs#L378), reported by `long-function` and `deep-nesting`. The duplication was found by reading.
- **Fix:** share the expansion and group steps. `write_args()` is the case where no parsed values are passed in.
- **Why you might leave it:** the last steps differ on purpose. Share only the first two.

### 6. Diverged copies: escaping in shell completions

The zsh generator has an `escape_help()` function, but positional arguments use their own shorter list of replacements. That list skips backslashes, `$`, backticks and line breaks. Help text with those characters is treated differently for a positional than for a flag. The bash generator also has the same block twice, once for long options and once for short ones.

- **Evidence:** the short list is at [`zsh.rs:666`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_complete/src/aot/shells/zsh.rs#L666) and the full one at [`zsh.rs:430`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_complete/src/aot/shells/zsh.rs#L430), found by reading. The bash blocks start at [`bash.rs:186`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_complete/src/aot/shells/bash.rs#L186), inside a function that `long-function` reported.
- **Fix:** call `escape_help()` for positionals. Use one function for both bash blocks.
- **Why you might leave it:** zsh may treat a positional's message differently, so test it in a real shell. A person must write this one: clap [forbids AI-generated code](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/AI_POLICY.md) for completion scripts.

## Failures

### 7. Crash on a recoverable error: writing files and manual pages

`generate_to()` returns `Result<PathBuf, Error>`, but only creating the file can return an error. If the disk fills up during the write, it panics. Build scripts call this function, so their authors cannot handle the failure. `try_generate()` already exists for this, but `generate_to()` does not use it.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    A1["generate_to"] --> B1["_generate"] --> C1["generate"] --> D1["try_generate"]
    D1 -- "write error" --> E1["panic"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    A2["generate_to"] --> D2["try_generate"]
    D2 -- "write error" --> F2["Err to the caller"]
    G2["generate, no Result"] --> D2
  end
  current ~~~ suggested
```

`_generate` goes away for `generate_to`, which builds the command and calls `try_generate` itself. `generate` still panics, because its signature has no room for an error.

Three public functions have a related problem. They panic on input that their documentation does not mention:

| Function | Panics when |
| --- | --- |
| [`Man::render_version_section()`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_mangen/src/lib.rs#L308) | The command has no version. `render()` checks first, this one does not. |
| [`find_subcommand_with_path()`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_complete/src/aot/generator/utils.rs#L30) | The path is wrong. |
| [`subcommands()`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_complete/src/aot/generator/utils.rs#L47) | The command was not built first. |

- **Evidence:** [`generator/mod.rs:248`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_complete/src/aot/generator/mod.rs#L248), found by reading. `library-panic-surface` reported the three functions and a further `expect` in the fish generator at [`fish.rs:277`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_complete/src/aot/shells/fish.rs#L277). That one also breaks `try_generate()`.
- **Fix:** call `try_generate()` from `generate_to()`, and return the error from the fish helper. Skip the version section when there is no version. Add a `# Panics` note to the other two.
- **Why you might leave it:** a failed build script stops the build either way. The error would only be cleaner.

### 8. Dead guardrail: three derive errors can never appear

The derive macro means to reject `flatten = ...`, `subcommand = ...` and `external_subcommand = ...` with "does not accept a value". Each check sits in a branch that runs only when there is no value, so it never fires. On an enum variant, `#[command(flatten = true)]` is silently ignored, and the variant becomes an ordinary subcommand.

- **Evidence:** found by reading. The branches at lines [376](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_derive/src/item.rs#L376), [389](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_derive/src/item.rs#L389) and [397](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_derive/src/item.rs#L397) contradict the checks inside them. A later step [ignores these names](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_derive/src/item.rs#L878) without a word.
- **Fix:** remove the `if attr.value.is_none()` condition from the three branches, as `from_global` does. Add a case to `tests/derive_ui`.
- **Why you might leave it:** code that compiles today would stop compiling. That code is already not doing what it says.

### 9. Silent data loss: an option can vanish from `--help`

Help sorts options in a map whose key is the display order plus a short text. Two options with the same key overwrite each other, and only the last one is printed. The key for `-V` is `v1`, and so is the key for a long option `--v1`. With `next_display_order(None)`, which gives alphabetical help, a `--v1` option disappears behind `-V, --version`.

- **Evidence:** found by reading. The overwrite is at [`help_template.rs:497`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/output/help_template.rs#L497) and the key is built at [`help_template.rs:1096`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/output/help_template.rs#L1096). `clap_mangen` [copied the key](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_mangen/src/render.rs#L513) but sorts a list, so it loses nothing.
- **Fix:** sort a list here too. The order stays the same and nothing can be dropped.
- **Why you might leave it:** it needs equal display orders and an unlucky name. By default, each option gets its own order.

### 10. Misleading error: "short flag" for a long flag

When a long flag clashes with a subcommand's long flag, the message says it "conflicts with the short flag". The developer is sent to look for the wrong thing.

- **Evidence:** found by reading. The word is fixed at [`debug_asserts.rs:461`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/builder/debug_asserts.rs#L461). Four tests expect the wrong text, starting at [`flag_subcommands.rs:483`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/tests/builder/flag_subcommands.rs#L483).
- **Fix:** use the `short_or_long` value that the function already has, and correct the four tests.
- **Why you might leave it:** only developers see it, and the message names the right flag.

## Tests

### 11. Test that cannot fail on a wrong answer: `rev_iter`

`rev_iter` reads indices and values in reverse, then prints them with `dbg!`. It never compares them with anything. If the order were wrong, the test would still pass.

- **Evidence:** [`arg_matches.rs:1981`](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_builder/src/parser/matches/arg_matches.rs#L1981), reported by `weak-test-assertion`.
- **Fix:** replace the final `dbg!` calls with `assert_eq!` on the expected pairs.
- **Why you might leave it:** it still proves that the iterators can be reversed, which may have been the whole point.

## What is good

- **Errors for users, panics for developers.** [CONTRIBUTING.md](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/CONTRIBUTING.md) states this rule, and the parser follows it. Mistakes in a command definition are caught by debug-only checks.
- **Contained `unsafe`.** Six of eight crates forbid it. In `clap_lex`, the callers of the unsafe helper explain [why it is sound](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/clap_lex/src/lib.rs#L457).
- **Input can be injected.** The functions that read the process arguments have versions that take a list, so tests do not need a real process.
- **Error messages are tested.** Compile errors from the derive macro and the output of the examples are compared with saved files.

## Leave alone

| Finding | Count | Why |
| --- | --- | --- |
| Long functions in the library | 38 | One linear job: a `match` with a short arm per case, or a template for generated code. |
| Long functions in examples, benchmarks and tests | 15 | One command definition, or a tutorial meant to be read in one go. Three findings are the same shared test helper. |
| Long functions in `debug_asserts.rs`, with nesting | 4 | Flat lists of independent checks. |
| Deep nesting elsewhere | 18 | Short searches whose depth follows the data. |
| Panics backed by a check | 26 | The line or its caller guarantees the value. |
| Panics in `generate()` | 7 | The method cannot return an error. `try_generate()` can. |
| Panics in debug checks | 4 | They are the project's stated policy. |
| `not(feature)` code | 18 | Fallbacks for features that are off, or previews of version 5. |
| Reads of the environment | 7 | Reading it is the documented purpose of these functions. |
| Weak tests | 9 | Six do assert, through a helper that the rule cannot see. Three are compile-time checks. |
| Wildcard re-exports | 4 | Deliberate facades. |
| Other | 11 | Three identical tutorial programs, three wildcard matches, and one each of five other rules. |

## What was checked

| Theme | Findings | Fix | Keep | Rule was wrong |
| --- | --- | --- | --- | --- |
| Structure | 5 | 0 | 5 | 0 |
| Responsibilities | 88 | 12 | 76 | 0 |
| Repeated code | 4 | 0 | 4 | 0 |
| Failures | 41 | 4 | 37 | 0 |
| Types and state | 11 | 0 | 11 | 0 |
| Safety and concurrency | 1 | 0 | 1 | 0 |
| Tests | 10 | 1 | 3 | 6 |
| Guardrails and build | 18 | 0 | 18 | 0 |
| **Total** | **178** | **17** | **155** | **6** |

A count of findings is not a count of problems. The 17 findings to fix belong to seven of the problems above. The other four, numbers 3, 8, 9 and 10, were found only by reading.

- **Opened:** every flagged place. Long example and benchmark definitions were skimmed.
- **Not analyzed:** the scan ended as `partial`, with 44 notices. Of these, 39 are conditional attributes such as `deprecated`, and 5 are the `automod::dir!` macro that lists test files. A missing finding proves nothing in those places.
- **Other features:** a second scan with the features of `make test-full` gave the same findings plus two, both fine. The `unstable-v5` and `unstable-dynamic` features were not scanned.
- **Boundaries and IO:** not checked. These rules need settings, and the project has none.
- **Growth:** no finding.
- **Diagrams:** not rendered, because no Mermaid tool was available.
- **Contribution policy:** clap's [AI policy](https://github.com/clap-rs/clap/blob/275db34ea9ac56b0f07bba784ab77a535bb492cc/AI_POLICY.md) allows private analysis like this report. It asks you to reproduce an issue yourself and describe it in your own words, to get permission before an AI-assisted pull request, and to disclose the help.

To repeat the run from the root of the repository:

```sh
deeplint-rs check --format ndjson > ../report.ndjson
deeplint-rs check --format ndjson --feature deprecated --feature derive --feature cargo \
  --feature env --feature unicode --feature string --feature wrap_help \
  --feature unstable-ext > ../report-full.ndjson
```

The verdict on each finding is in `ledger.ndjson`, next to this report.
