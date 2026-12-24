# Architecture report: axum

Commit [`b04b298`](https://github.com/tokio-rs/axum/commit/b04b2988591c79793d964ebdac2b50e88eccc648) · 17 December 2026 · deeplint-rs 0.1.0 · no `deeplint.toml`, all features of `axum` and `axum-extra` except `__private_docs`, plus `axum-core/tracing`, target `aarch64-apple-darwin`

The scan ended as `partial`: 64 macro calls could not be looked into. Nothing was built or run. Every problem below comes from reading the code.

## The short version

axum is in good shape. It has no unsafe code, its set-up errors are clear, and most of what the tool reported should stay as it is. The main problem is a handful of small bugs in rarely used paths: two can crash a program, and one makes a valid route always answer 404. Fix those first; each is a few lines. The larger clean-ups, in the routing table and the derive macro, can wait.

| Fix first | Problem | Where | Size |
| --- | --- | --- | --- |
| 1 | **False invariant.** Asking an empty `MethodRouter` for its methods crashes. | [`axum/src/routing/method_routing.rs:722`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/routing/method_routing.rs#L722) | Small |
| 2 | **Side effect inside an assertion.** A nested service crashes in debug builds and reports the wrong route in release builds. | [`axum/src/extract/matched_path.rs:117`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/extract/matched_path.rs#L117) | Small |
| 4 | **Pattern compared with a real path.** Some typed paths can never match. | [`axum-macros/src/typed_path.rs:343`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum-macros/src/typed_path.rs#L343) | Small |
| 5 | **Getter with a side effect.** `axum-extra` can log one upload error twice. | [`axum-extra/src/extract/multipart.rs:249`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum-extra/src/extract/multipart.rs#L249) | Small |
| 9 | **Test that passes for the wrong reason.** Two tests never reach the case they are named after. | [`axum/src/extract/query.rs:182`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/extract/query.rs#L182) | Small |

## Scorecard

| Theme | Verdict | Why |
| --- | --- | --- |
| Failures | Needs work | Errors are typed and clear, but two rare paths crash. |
| Repeated code | Needs work | Three copies of a decision have drifted apart. |
| Responsibilities | Needs work | The list of HTTP methods is written out by hand in ten functions. |
| Structure | Fine | There are import cycles, mostly between a module and its own children. |
| Types and state | Strong | None of the three findings needs a change. |
| Safety and concurrency | Strong | Unsafe code is forbidden for the whole workspace, and none was found. |
| Tests | Fine | Broad coverage. Two tests check the wrong thing. |
| Guardrails and build | Strong | Lints are strict, and CI also tests the lowest allowed dependency versions. |

## Failures

### 1. False invariant: `method_filter()` crashes on an empty router

`MethodRouter::new()` is public, and its documentation says it answers 405 to every request. Calling `method_filter()` on it panics with "can't create a MethodRouter with all-default handlers". That message is wrong, because `new()` creates exactly that. `route_with_tsr` in `axum-extra` makes the same call, so passing it an empty router crashes too.

- **Evidence:** the `expect` is at [`axum/src/routing/method_routing.rs:722`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/routing/method_routing.rs#L722), and `new()` is at [`axum/src/routing/method_routing.rs:815`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/routing/method_routing.rs#L815). The second caller is [`axum-extra/src/routing/mod.rs:400`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum-extra/src/routing/mod.rs#L400). The test at [`axum/src/routing/method_routing.rs:1721`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/routing/method_routing.rs#L1721) does not try an empty router. Reported by `library-panic-surface`.
- **Fix:** decide what an empty router should return and document it. `None` already means "answers every method", so an empty `MethodFilter` may be clearer. `route_with_tsr` must then handle that value.
- **Why you might leave it:** few people ask an empty router for its methods. The crash happens at start-up, not while serving requests.

### 2. Side effect inside an assertion: `MatchedPath` differs between debug and release

`debug_assert!(extensions.remove::<MatchedPath>().is_none())` does two jobs: it checks a rule and it removes a value. Release builds skip the whole line, so the value stays.

The rule can be broken. Take a handler on `/{*path}` that passes its request to a second `Router`, which uses `nest_service("/foo", ...)`. The first router has already stored a `MatchedPath`.

- In a debug build, the request panics.
- In a release build, the old value stays and wins over the new one. A router inside that service then reports `/{*path}/bar` instead of `/{*path}/foo/bar`. Logs and metrics grouped by route would be wrong.

- **Evidence:** [`axum/src/extract/matched_path.rs:117`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/extract/matched_path.rs#L117) has the assertion, and [`axum/src/extract/matched_path.rs:125`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/extract/matched_path.rs#L125) shows that the old value is read first. The regression test at [`axum/src/extract/matched_path.rs:416`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/extract/matched_path.rs#L416) covers this shape with `nest`, but not with `nest_service`. Found by reading, next to a line that `library-panic-surface` reported.
- **Fix:** always call `extensions.remove::<MatchedPath>()`, and drop the assertion. Add the same test with `nest_service`.
- **Why you might leave it:** calling a router from inside a handler is unusual. Issue 1579, linked above that test, shows that people do it.

### 3. Misleading crash location: `route_service` points at axum, not at your code

`Router::route_service` panics when a route is invalid, as documented. Its siblings `route`, `nest`, `nest_service` and `merge` carry `#[track_caller]`, which makes the message show the caller's line. `route_service` does not, so the message shows a line inside axum.

- **Evidence:** [`axum/src/routing/mod.rs:186`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/routing/mod.rs#L186), compared with [`axum/src/routing/mod.rs:178`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/routing/mod.rs#L178) and [`axum/src/routing/mod.rs:237`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/routing/mod.rs#L237). Reported by `library-panic-surface`.
- **Fix:** add `#[track_caller]`.
- **Why you might leave it:** a backtrace gives the same answer. The fix is still one line.

## Repeated code

No rule in this theme reported anything in this scan. All three problems were found by reading. The rules have since been corrected, and now report two of the three copied helpers in problem 5.

### 4. Pattern compared with a real path: some typed paths never match

In a route, `{{` stands for a literal `{`. For a struct without fields, `#[derive(TypedPath)]` compares the request's path with the route text as written. A route `/{{x}}` therefore receives a request for `/{x}`, compares it with `/{{x}}`, and answers 404. The derived `Display` does turn `{{` into `{`, so the type rejects the very address it prints.

- **Evidence:** the comparison is at [`axum-macros/src/typed_path.rs:343`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum-macros/src/typed_path.rs#L343), and the `Display` code is at [`axum-macros/src/typed_path.rs:308`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum-macros/src/typed_path.rs#L308). The router does serve such paths: see [`axum/src/routing/tests/nest.rs:312`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/routing/tests/nest.rs#L312). The derive's own test uses escaped braces only on a struct with fields: [`axum-macros/tests/typed_path/pass/affixed_captures.rs:24`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum-macros/tests/typed_path/pass/affixed_captures.rs#L24).
- **Fix:** let the macro compare with the unescaped text. Add a test that sends a request to such a struct.
- **Why you might leave it:** literal braces in an address are rare. But the macro accepts the route and it then fails without an explanation.

### 5. Getter with a side effect: `MultipartError` can log the same error twice

axum and `axum-extra` each have a `MultipartError`. In axum, `body_text()` only returns text, and the log line is written when the error becomes a response. In `axum-extra`, `body_text()` writes the log line itself. A handler that reads the text and then returns the error logs one rejection twice. A handler that only reads the text logs a rejection that may never be sent.

The two files also share three helper functions of 56 lines in total. Only one of those lines differs.

- **Evidence:** [`axum-extra/src/extract/multipart.rs:249`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum-extra/src/extract/multipart.rs#L249) and [`axum/src/extract/multipart.rs:246`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/extract/multipart.rs#L246). The shared helpers start at [`axum/src/extract/multipart.rs:261`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/extract/multipart.rs#L261) and [`axum-extra/src/extract/multipart.rs:270`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum-extra/src/extract/multipart.rs#L270).
- **Fix:** move the log call into `into_response`, as axum does. Then consider one shared, hidden home for the three helpers.
- **Why you might leave it:** the log line is at `TRACE` level, so few people see it. Sharing the helpers would add hidden API between two published crates.

### 6. Dropped setting: a range response forgets the file name

`FileStream::file_name()` promises a `Content-Disposition` header. `into_response()` sends it, but `into_range_response()` ignores the name without saying so. `try_range_response()` has the same gap. A client that asks for `bytes=0-` gets the whole file without its download name.

- **Evidence:** the name is set at [`axum-extra/src/response/file_stream.rs:86`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum-extra/src/response/file_stream.rs#L86). The range response is built at [`axum-extra/src/response/file_stream.rs:136`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum-extra/src/response/file_stream.rs#L136) and never reads it. The full response does, at [`axum-extra/src/response/file_stream.rs:407`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum-extra/src/response/file_stream.rs#L407).
- **Fix:** build the shared headers in one helper and use it for full and single-range responses. If the difference is intended, say so in the documentation.
- **Why you might leave it:** a browser that resumes a download already knows the name.

## Responsibilities

### 7. Shotgun surgery: the ten HTTP methods are listed in ten functions

`MethodRouter` has one field per HTTP method. Ten functions in the same file spell out all ten: `fmt`, `method_filter`, `new`, `with_state`, `on_endpoint`, `layer`, `route_layer`, `merge_for_path`, `call_with_state` and `clone`. `QUERY` was added recently and had to go into every one.

In six of them the compiler complains if a method is missing. In four it does not: `fmt`, `on_endpoint`, `route_layer` and `merge_for_path`. Forgetting a method in `merge_for_path` would silently drop the other router's handler.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    M1["New HTTP method"] --> C1["6 functions the compiler checks"]
    M1 --> D1["fmt"]
    M1 --> E1["on_endpoint: 130 lines"]
    M1 --> F1["route_layer"]
    M1 --> G1["merge_for_path"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    M2["New HTTP method"] --> T2["One method table"]
    T2 --> C2["6 functions the compiler checks"]
    T2 --> D2["fmt"]
    T2 --> E2["on_endpoint"]
    T2 --> F2["route_layer"]
    T2 --> G2["merge_for_path"]
  end
  current ~~~ suggested
```

The six checked functions are drawn as one box. The public builder functions, such as `query` and `query_service`, still need one line each and are not drawn.

- **Evidence:** the four unchecked functions are at [`axum/src/routing/method_routing.rs:598`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/routing/method_routing.rs#L598), [`axum/src/routing/method_routing.rs:888`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/routing/method_routing.rs#L888), [`axum/src/routing/method_routing.rs:1074`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/routing/method_routing.rs#L1074) and [`axum/src/routing/method_routing.rs:1116`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/routing/method_routing.rs#L1116). No test in this file exercises `QUERY`. `long-function` reported `on_endpoint`; the rest was found by reading.
- **Fix:** start with a test that loops over every method and checks add, merge and `route_layer`. Then, if wanted, generate the lists from one macro table.
- **Why you might leave it:** HTTP methods are added very rarely, and plain code is easier to read than a macro. The test alone removes most of the risk.

### 8. God function: `extract_fields()` writes nine versions of the same code

`extract_fields()` has 239 lines. It handles three kinds of field (plain, `Option`, `Result`) in three positions (a middle field of `FromRequest`, the last field, any field of `FromRequestParts`). Each combination has its own block of generated code. The rule for turning a rejection into an error is written out four times.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    A1["extract_fields: 239 lines"] --> B1["Option: 3 templates"]
    A1 --> C1["Result: 3 templates"]
    A1 --> D1["Plain: 3 templates"]
    B1 --> E1["Error rule: 2 copies"]
    D1 --> F1["Error rule: 2 copies"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    A2["extract_fields"] --> B2["Field kind: Option, Result, Plain"]
    A2 --> P2["Position: 3 ways to call the extractor"]
    B2 --> E2["Error rule: 1 copy"]
  end
  current ~~~ suggested
```

- **Evidence:** the function starts at [`axum-macros/src/from_request/mod.rs:412`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum-macros/src/from_request/mod.rs#L412). The error rule is repeated at lines 482, 556, 609 and 634. Reported by `long-function`.
- **Fix:** work out the field's kind once, and give it its trait and its "after" step. Then write one template per position. That is three templates instead of nine.
- **Why you might leave it:** nothing is broken today, and the macro has a large set of compile tests. Merged templates can also change where compiler errors point, so check the saved error messages.

## Tests

### 9. Test that passes for the wrong reason: invalid queries are never tested

`test_try_from_uri_with_invalid_query` sends `foo=hello&bar=invalid` and expects an error. Its struct names the fields `_foo` and `_bar`, so the error is about a missing `_foo`. The test would still pass with a valid `bar=42`. The same test was copied into `axum-extra`.

- **Evidence:** [`axum/src/extract/query.rs:182`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/src/extract/query.rs#L182) and [`axum-extra/src/extract/query.rs:356`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum-extra/src/extract/query.rs#L356). Both only check `is_err()`. Reported by `weak-test-assertion`.
- **Fix:** name the fields `foo` and `bar`, and check that the message mentions `bar`.
- **Why you might leave it:** another test in axum's file does check a bad number through a real request. It uses the same code underneath.

## Guardrails and build

### 10. Out-of-date warning: the "DO NOT update" note names the wrong version

A comment in `axum-extra/Cargo.toml` explains why `serde_html_form` stays at 0.2. It says axum uses 0.3.x, but axum now uses 0.4.0. The reason for the old version still holds.

- **Evidence:** [`axum-extra/Cargo.toml:125`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum-extra/Cargo.toml#L125) and [`axum/Cargo.toml:135`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum/Cargo.toml#L135). Found while checking a `workspace-dependency-drift` finding.
- **Fix:** correct the number, or leave the number out.
- **Why you might leave it:** it is only a comment. But it is there to stop a mistake, so it should be right.

Two smaller slips, both found by reading:

- The error text at [`axum-macros/src/debug_handler.rs:41`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/axum-macros/src/debug_handler.rs#L41) says "please add set it explicitly".
- `Serve` prints its executor in debug output, but `WithGracefulShutdown` leaves it out: [`tower-serve/src/serve.rs:722`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/tower-serve/src/serve.rs#L722).

## What is good

- **No unsafe code.** The workspace forbids it, and the scan found none.
- **Panics are mostly deliberate.** Set-up mistakes such as overlapping routes fail at start-up with a message that says what to do.
- **Request-time failures are typed.** Extractors return named rejections with a status code.
- **Compile errors are tested.** The macros have saved copies of the messages users will see, and CI runs them on a fixed nightly compiler.
- **Hard timing behaviour is tested.** `tower-serve` tests shutdown, connection age and grace periods with a paused clock.
- **Changes stay fairly local in axum.** A change to an average module can reach about 21% of the crate's 41 modules:

  $$\text{reach} = \frac{1}{N^2} \sum_{m} \lvert R(m) \rvert = 0.21, \quad N = 41$$

  $R(m)$ is the set of modules that $m$ depends on, directly or not, including itself. $N$ is the number of modules. In `axum-core` the figure is 65% of 19 modules, which is expected for a small core of connected types. Macros hide some imports, so the real figures may be higher.

## Leave alone

| Finding | Count | Why |
| --- | --- | --- |
| `workspace-dependency-drift` | 53 | These crates are published separately, and each states the lowest version it needs. The two `serde_html_form` versions are deliberate. Some lines are reported twice. |
| `library-panic-surface` | 43 | Documented set-up panics, values checked just before, constant input, or test helpers. |
| `weak-test-assertion` | 31 | 21 do check something, inside a macro, a helper or a nested handler. The other 10 only need to compile, not panic, or fail for one clear reason. |
| `long-function` | 18 | Mostly templates for generated code, or checks that read well from top to bottom. |
| `module-use-cycle`, `module-coupling-hub` | 11 | Usually a parent module that re-exports its children. The largest cycle, seven modules around `axum::routing`, is the router itself. |
| `test-isolation-hazard` | 3 | Each counter is declared inside one test, so no other test can touch it. |
| `deep-nesting` | 3 | Short validation code. |
| `wildcard-reexport` | 2 | One mirrors `axum-core` on purpose. The other is a hidden test helper. |
| `ambient-global-state` | 2 | A debugging switch, and a clock used to make a separator string differ. |
| `silent-fallback` | 1 | Answering 416 to a bad range is the intended result, and it is tested. |
| `invariant-bypass-pub-fields` | 1 | The type has no rule that its public fields could break. |

## What was checked

| Theme | Findings | Fix | Keep | Tool was wrong |
| --- | --- | --- | --- | --- |
| Failures | 46 | 2 | 44 | 0 |
| Responsibilities | 23 | 2 | 21 | 0 |
| Structure | 13 | 0 | 13 | 0 |
| Types and state | 3 | 0 | 3 | 0 |
| Tests | 36 | 2 | 10 | 24 |
| Guardrails and build | 53 | 0 | 53 | 0 |
| **Total** | **174** | **6** | **144** | **24** |

- **Problems and findings are different counts.** The 6 "fix" findings lead to problems 1, 3, 7, 8 and 9. Problems 2, 4, 5, 6 and 10 were found while reading.
- **Opened:** the code or manifest line behind every finding. For the import cycles and hubs, only the import lines were read. The rest of the code was not reviewed.
- **No findings:** Repeated code, Safety and concurrency, and Growth. The scan was partial, and it also missed the copies in problem 5, so this proves little. The corrected rules now report eight pairs of repeated code with the same features. They were not reviewed for this report, and its counts are from the original scan.
- **Not checked:** Boundaries and IO. Those rules need a `deeplint.toml`, and the project has none.
- **Not analyzed:** code created by 64 module-level macro calls, such as `define_rejection!` and `all_the_tuples!`. Other targets and the `examples/` workspace were not scanned either.
- **Not confirmed by running:** the behaviour in problems 1, 2, 4, 5, 6 and 9. A short test for each would settle it. The diagrams were not rendered.
- **Before you act on this:** axum's [`CONTRIBUTING.md:32`](https://github.com/tokio-rs/axum/blob/b04b2988591c79793d964ebdac2b50e88eccc648/CONTRIBUTING.md#L32) requires issues, pull request descriptions, comments and documentation to be written by a person. Do not paste this report upstream.

To repeat the scan, run this in the repository, with one `--feature` for each feature of `axum` and `axum-extra`, plus `axum-core/tracing`:

```sh
deeplint-rs check --format ndjson --feature axum/ws --feature axum-extra/multipart ... > ../full.ndjson
```

The complete list is in `features.txt`, and the verdict on every finding is in `ledger.ndjson`. Both are next to this report. With default features only, the scan gives 158 findings instead of 174.
