# Architecture report: rusqlite

Commit `4bb1677` · 24 December 2026 · deeplint-rs 0.1.0 · settings: `modern-full` and six more features, target `aarch64-apple-darwin` (see [What was checked](#what-was-checked))

## The short version

rusqlite is a careful, thin wrapper around SQLite. Its modules are small, its errors are typed, and almost every callback stops a Rust panic before it reaches C code. The weak spot is what happens to a failure at that border: in several places it is replaced by "all is well". Start with `finish()`, which can return `Ok` after a commit failed and the data was rolled back.

The scan gave 511 findings, but most of the problems below came from reading the code around them. None of the Rust code was run.

| Fix first | Problem | Where | Size |
| --- | --- | --- | --- |
| 1 | Swallowed commit error. `finish()` says `Ok` when the data was thrown away. | [`src/transaction.rs:223`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/transaction.rs#L223) | Small |
| 2 | Overwritten error code. The code a custom SQL function returns never reaches the caller. | [`src/functions.rs:72-78`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/functions.rs#L72-L78) | Small |
| 3 | Fail-open callbacks. A panic in a commit hook lets the commit go ahead. | [`src/hooks/mod.rs:520`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/hooks/mod.rs#L520) | Medium |
| 4 | Uncaught panic across C. A panic in a reader or writer kills the process. | [`src/session.rs:775`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/session.rs#L775) | Small |
| 5 | Crash on a recoverable error. Text over the size limit panics. | [`src/util/sqlite3_str.rs:63-66`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/util/sqlite3_str.rs#L63-L66) | Small |

## Scorecard

| Theme | Verdict | Why |
| --- | --- | --- |
| Failures | Needs work | Problems 1 to 7 lose an error, crash on one, or never stop. |
| Safety and concurrency | Needs work | The unsafe code looks sound where read, but the thread-safety promises have no stated reason. |
| Tests | Fine | Broad and specific, except for checks placed inside callbacks that hide failures. |
| Structure | Fine | The modules depend on each other in a circle, but no cost was found. |
| Responsibilities | Fine | Eight long functions, all easy to follow. |
| Types and state | Fine | The catch-all matches are deliberate and correct. |
| Guardrails and build | Fine | Two features exclude each other, for a real reason. |

## Failures

### 1. Swallowed error: `finish()` hides a failed commit

With `DropBehavior::Commit`, `finish()` tries to commit. If that fails, it rolls back and returns the result of the *rollback*. The rollback normally works, so the caller gets `Ok(())` and the data is gone. The documentation promises the opposite: `finish()` "allows callers to see any errors that occur".

- **Evidence:** [`src/transaction.rs:223`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/transaction.rs#L223) for transactions and [`src/transaction.rs:347-349`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/transaction.rs#L347-L349) for savepoints. The promise is at [`src/transaction.rs:210-211`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/transaction.rs#L210-L211). Found by reading. The SQL half was confirmed with the `sqlite3` shell: a commit that breaks a deferred foreign key fails, the rollback after it succeeds, and no row is left. No test calls `finish()`.
- **Fix:** keep the rollback, but return the commit error. `Drop` ignores the result, so it does not change.
- **Why you might leave it:** code that sees `Ok` today will start to see errors. That is what the documentation already says, so it is a bug fix.

### 2. Overwritten error code: custom SQL functions always report a generic error

When a custom function or a virtual table column fails, rusqlite sets the error code first and the message second. SQLite resets the code to `SQLITE_ERROR` whenever a message is set, so the code is lost. A function that returns "busy" looks like any other failure, and a caller cannot decide to retry. The `SQLITE_CONSTRAINT_FUNCTION` code that rusqlite picks for ordinary errors never arrives either.

The same mistake sits in two copies of the same logic.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    A1["report_error, SQL functions"] --> C1["1. set code"]
    B1["result_error, table columns"] --> C1
    C1 --> D1["2. set message, resets code"] --> E1["Caller sees SQLITE_ERROR"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    A2["report_error, SQL functions"] --> S2["one shared helper"]
    B2["result_error, table columns"] --> S2
    S2 --> D2["1. set message"] --> C2["2. set code"] --> E2["Caller sees the real code"]
  end
  current ~~~ suggested
```

- **Evidence:** [`src/functions.rs:72-78`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/functions.rs#L72-L78), [`src/functions.rs:81-87`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/functions.rs#L81-L87), [`src/vtab/mod.rs:1601-1607`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/vtab/mod.rs#L1601-L1607) and [`src/vtab/mod.rs:1614-1620`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/vtab/mod.rs#L1614-L1620). The bundled SQLite documents the reset (`libsqlite3-sys/sqlite3/sqlite3.c:6898`) and does it (`sqlite3.c:95384`). Found by reading; a rule flagged both functions, but for another reason. No test checks the code.
- **Fix:** swap the two calls, in one helper that both places use. Setting the code second keeps the message (`sqlite3.c:95578`). Add a test that returns a "busy" error from a function.
- **Why you might leave it:** callers that match on the generic code will see a different one. Mention it in the release notes.

### 3. Fail-open callbacks: a panic is read as "go ahead"

rusqlite catches a panic in the user's callback, which is right. It then returns a default value, which SQLite often reads as "carry on". The user's check crashed, but the work it guarded goes through.

| Callback | After a panic | Result |
| --- | --- | --- |
| Commit hook, [`src/hooks/mod.rs:520`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/hooks/mod.rs#L520) | "do not roll back" | The transaction is committed. |
| Changeset filter, [`src/session.rs:731-741`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/session.rs#L731-L741) | "skip this table" | `apply()` returns `Ok` with changes missing. |
| Session filter, [`src/session.rs:69-75`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/session.rs#L69-L75) | "do not track" | Changes to the table are not recorded. |
| Virtual table `eof()`, [`src/vtab/mod.rs:1396-1402`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/vtab/mod.rs#L1396-L1402) | "no more rows" | The query ends early and looks complete. |
| Update hook, [`src/hooks/mod.rs:611-619`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/hooks/mod.rs#L611-L619) | nothing | One row change is never announced. |
| Collation, [`src/collation.rs:88-90`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/collation.rs#L88-L90) | "less than" | Sorting is unreliable. The code has a `FIXME`. |
| Authorizer, [`src/hooks/mod.rs:734`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/hooks/mod.rs#L734) | error | Correct: the action is refused. |

Users do not even need to panic. rusqlite itself panics in the update hook and in both filters when a table name is not valid UTF-8 ([`src/hooks/mod.rs:760`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/hooks/mod.rs#L760)).

- **Evidence:** found by reading. One rule finding covers the UTF-8 panic. SQLite's meaning of zero was checked in its source for the commit hook and both filters.
- **Fix:** make the commit hook roll back after a panic. For the changeset filter and `eof()`, remember the panic and report it as `Error::UnwindingPanic` from `apply()` or the next cursor call. Document what the other hooks do.
- **Why you might leave it:** a hook used only for logging would now block commits when it panics. If that is not acceptable, documenting the current behavior is the minimum.

### 4. Uncaught panic across C: session streams can kill the process

The streaming session functions call the user's `Read` or `Write` directly from a C callback. If that code panics, Rust aborts the whole process. The other callbacks that run user closures catch the panic. The user's I/O error is also replaced by a bare read or write code, so its message is lost.

- **Evidence:** [`src/session.rs:775`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/session.rs#L775) and [`src/session.rs:795`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/session.rs#L795). Two `TODO` comments already mention the lost error. Found by reading.
- **Fix:** wrap both calls in `catch_unwind`, as the filter 40 lines above does. Store the original error next to the stream and return it at the end.
- **Why you might leave it:** readers and writers rarely panic. The fix is two lines, though.

### 5. Crash on a recoverable error: long text panics in `write_text`

`Assign::write_text()` lets a type write its text piece by piece. When the total passes SQLite's length limit, SQLite empties its buffer and records "too big". `write()` then subtracts the old length from zero and panics. The caller should get a "too big" error.

- **Evidence:** [`src/util/sqlite3_str.rs:63-66`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/util/sqlite3_str.rs#L63-L66), used by the public function at [`src/types/assign.rs:331`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/types/assign.rs#L331). SQLite empties the buffer at `sqlite3.c:34238`. Reported by `library-panic-surface`; the path was read, not run.
- **Fix:** after the append, ask SQLite for the error with `sqlite3_str_errcode` and return it. The subtraction is then not needed.
- **Why you might leave it:** the default limit is about one billion bytes. The crash matters to programs that lower it to protect themselves.

### 6. Crash on a recoverable error: a bad column name panics

SQLite does not check that names in a database file are valid UTF-8. `column_names()`, `columns()` and `columns_with_metadata()` panic on such a name. So does `row.get()`, when it builds the error for a wrong column type. A program that opens files from strangers can be crashed by one of them.

- **Evidence:** [`src/column.rs:82`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/column.rs#L82), [`src/column.rs:184-190`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/column.rs#L184-L190), [`src/column.rs:201-215`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/column.rs#L201-L215) and [`src/row.rs:291`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/row.rs#L291). Only `column_name()` documents the panic ([`src/column.rs:134-136`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/column.rs#L134-L136)). Two rule findings cover `columns()` and `columns_with_metadata()`; the other two places were found by reading.
- **Fix:** in `row.get()`, replace bad bytes in the name, since it is only used in a message. Add a `# Panics` section to the three listing methods now, and consider versions that return a `Result`.
- **Why you might leave it:** valid names are the normal case, and changing the return types would break callers. The `row.get()` fix breaks nobody.

### 7. Endless loop: `generate_series` wraps around at the largest integer

`next()` adds the step without checking for overflow. In a normal release build, a series that ends at the largest 64-bit integer wraps to the smallest one. That is still below the end, so the query never stops. For example, `generate_series(9223372036854775806, 9223372036854775807)` should give two rows.

- **Evidence:** [`src/vtab/series.rs:243-250`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/vtab/series.rs#L243-L250) and the end test at [`src/vtab/series.rs:253-258`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/vtab/series.rs#L253-L258). Found by reading. A debug build reports an error instead.
- **Fix:** use `checked_add` and `checked_sub`, and mark the cursor as finished on overflow. Lines [`src/vtab/series.rs:214`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/vtab/series.rs#L214) and [`src/vtab/series.rs:234`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/vtab/series.rs#L234) need the same care.
- **Why you might leave it:** few people count that high. It matters if users can choose the numbers.

## Safety and concurrency

### 8. Missing safety argument: `Send` and `Sync` are promised without a reason

Eight hand-written lines tell the compiler that a type may move between threads. None says why. One comment even sends the reader to an explanation at `InterruptHandle` that does not exist. If someone adds a field that is not thread-safe, the compiler will stay silent.

- **Evidence:** [`src/inner_connection.rs:27`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/inner_connection.rs#L27), [`src/lib.rs:332`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/lib.rs#L332), [`src/lib.rs:1328-1329`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/lib.rs#L1328-L1329), [`src/cache.rs:63`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/cache.rs#L63), [`src/vtab/array.rs:76`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/vtab/array.rs#L76), [`src/vtab/csvtab.rs:70`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/vtab/csvtab.rs#L70) and [`src/vtab/series.rs:57`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/vtab/series.rs#L57). The dead reference is at [`src/inner_connection.rs:30`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/inner_connection.rs#L30). Seven findings from `unsafe-outside-allowed-modules`.
- **Fix:** write one `// SAFETY:` sentence at each. Start with `Connection` and `InterruptHandle`. The threading check at [`src/inner_connection.rs:440-466`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/inner_connection.rs#L440-L466) is a large part of the answer.
- **Why you might leave it:** the promises look correct, and a test already checks that `Connection` stays `Send`. The missing part is the reason, not the behavior.

### 9. Memory leak: `deserialize()` drops the buffer on a bad schema name

`deserialize()` gives up ownership of the database buffer before it checks the schema name. If the name contains a zero byte, the function returns early and nobody frees the buffer.

- **Evidence:** ownership is given up at [`src/serialize.rs:182`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/serialize.rs#L182) and the early return is at [`src/serialize.rs:210`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/serialize.rs#L210). Found by reading.
- **Fix:** convert the name first, then call `into_raw()`.
- **Why you might leave it:** schema names are nearly always constants such as `main`.

## Tests

### 10. Test that cannot fail: checks inside a trace callback

`trace_v2()` and `null_sql()` do their checks inside the trace callback. rusqlite catches panics there, so a failed check prints a message and the test still passes. The second half of `wal_hook()` has the same gap for its checks on the log size.

- **Evidence:** [`src/trace.rs:233-258`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/trace.rs#L233-L258), [`src/trace.rs:279-283`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/trace.rs#L279-L283) and [`src/hooks/mod.rs:921-927`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/hooks/mod.rs#L921-L927). The panic is dropped at [`src/trace.rs:166`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/trace.rs#L166) and [`src/hooks/mod.rs:417`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/hooks/mod.rs#L417). Found by reading.
- **Fix:** set a flag as the last line of the callback and check it after the query, as `test_update_hook` does ([`src/hooks/mod.rs:818-828`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/hooks/mod.rs#L818-L828)).
- **Why you might leave it:** they still catch crashes. They do not check what they appear to check.

## What is good

- **Panics are stopped at the C border.** The SQL function, authorizer and most virtual table callbacks turn a panic into a proper error. Problem 3 is about the few that do not.
- **Callback memory has one owner.** `set_clientdata` ([`src/inner_connection.rs:332-375`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/inner_connection.rs#L332-L375)) replaces and frees hook data in a safe order, and says why.
- **Errors are typed.** No public function returns a bare string as its error, and no rule found a hidden fallback.
- **The interrupt lock is explained.** The comment at [`src/inner_connection.rs:17-22`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/inner_connection.rs#L17-L22) is the model for problem 8.
- **CI is broad.** It covers Windows, Linux, macOS, WebAssembly, SQLCipher, an address sanitizer and the oldest supported Rust version.

## Leave alone

| Finding | Count | Why |
| --- | --- | --- |
| Unsafe code without a `// SAFETY:` comment, where read | 316 | Wrapping C is the job of this crate. Each site is a thin call or a private helper for one, and nothing unsound was seen. |
| Panics in library code | 23 | A check just above rules them out, they need a message over 2 GiB, or the user asked for the panic. |
| Tests with weak checks | 33 | The good case is checked beside the bad one, or the test only has to compile or not crash. |
| `static` flags in tests | 12 | False alarm. Each is declared inside its own test, so no other test can reach it. |
| Catch-all matches | 9 | Every other column type means "wrong type", which is the right answer. |
| Long or nested functions | 11 | Mostly tables with one line per case. `CsvTab::connect()` has 148 lines, but reads as a list of steps. |
| Busy modules, and one circle of 19 modules | 8 | Everything refers to `Connection` and `Result` in the crate root. No change was found that this makes expensive. |
| Wildcard exports | 4 | C bindings and three small modules. |
| Features that exclude each other | 3 | A loadable extension cannot reach these SQLite calls. The build error says so. |
| One forwarding function, one shared test log, one unrecognized check | 3 | A documented alias, a test that runs in its own process, and a test that does check its result. |

## What was checked

The scan is **partial**: four places could not be analyzed, so a missing finding proves nothing there. They are the generated C bindings (`libsqlite3-sys/src/lib.rs:32`) and three conditional attributes ([`src/lib.rs:779`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/src/lib.rs#L779), [`examples/persons/main.rs:22`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/examples/persons/main.rs#L22), [`tests/deny_single_threaded_sqlite_config.rs:7`](https://github.com/rusqlite/rusqlite/blob/4bb1677afb1cbce971dc95cf396ace6c04bfd3b2/tests/deny_single_threaded_sqlite_config.rs#L7)). The attributes do not hide code. The last two only affect WebAssembly.

| Theme | Findings | To fix | Keep | False alarm | Not read |
| --- | --- | --- | --- | --- | --- |
| Failures | 27 | 4 | 23 | 0 | 0 |
| Safety and concurrency | 401 | 7 | 316 | 0 | 78 |
| Tests | 47 | 0 | 34 | 13 | 0 |
| Structure | 12 | 0 | 12 | 0 | 0 |
| Responsibilities | 12 | 0 | 12 | 0 | 0 |
| Types and state | 9 | 0 | 9 | 0 | 0 |
| Guardrails and build | 3 | 0 | 3 | 0 | 0 |
| **Total** | **511** | **11** | **409** | **13** | **78** |

- **Not a count of problems.** Eleven findings led to four of the ten problems (3, 5, 6 and 8). The other six came from reading.
- **Only counted:** 78 unsafe sites, mostly in `src/vtab/mod.rs` (26) and `src/types/to_sql.rs` (12).
- **Clean:** repeated code and growth had no findings.
- **Not checked:** boundaries and IO. Those rules need the project's own design rules, and rusqlite has no `deeplint.toml`.
- **Features left out:** SQLCipher, `loadable_extension`, `in_gecko` and the WebAssembly options. An extra scan for Linux was also partial and was not compared.
- **Not possible:** the copy has one commit, so nothing here uses the project's history. The diagram was not rendered.

To repeat the run, put this in `deeplint.toml` in a scratch copy of the project:

```toml
[analysis]
features = ["modern-full", "session", "preupdate_hook", "chrono", "rusqlite-macros", "fallible_uint", "pointer"]

[review]
allowed_macros = ["benchmark_group", "benchmark_main", "self_cell", "bitflags::bitflags", "bitflags", "single_tuple_impl", "impl_for_array_ref", "tuples_try_from_row", "from_sql_integral", "from_i64", "try_from_i64"]
```

```sh
deeplint-rs check --format ndjson --target aarch64-apple-darwin > ../report.ndjson
```

The verdict for each finding is in `ledger.ndjson`, next to this report. The numbers in it are line numbers in `report.ndjson`.
