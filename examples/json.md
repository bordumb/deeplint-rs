# Architecture report: serde_json

Commit `fb0e084` (release 1.0.157) · 2026-12-24 · deeplint-rs 0.1.0 · no `deeplint.toml`; one scan with default features, one with all five optional features

## The short version

This is careful, well-tested code. Most findings are deliberate choices, and I found no memory-safety problem in the `unsafe` code that was flagged.

The main problem is that the rules for reading a number are written several times, and the copies no longer agree. When input is cut off inside a number that is being *skipped*, the library says "bad JSON" instead of "more data needed". Fix that first. It is small, and one extra test case would have caught it.

| Fix first | Problem | Where | Size |
| --- | --- | --- | --- |
| 1 | Misclassified error. A cut-off number in a skipped field is reported as a syntax error. | [`src/de.rs:1214`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/de.rs#L1214) | Small |
| 2 | Duplicated state machine. Two scanners share 105 of 110 lines. | [`src/de.rs:1102`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/de.rs#L1102) | Medium |
| 4 | Undocumented non-additive feature. `arbitrary_precision` changes which numbers are equal. | [`src/number.rs:21`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/number.rs#L21) | Small |
| 3 | Duplicate macro. The same 25 lines exist under two names. | [`src/value/de.rs:705`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/value/de.rs#L705) | Small |
| 5 | Dead configuration. 15 feature checks can never change the build. | [`src/lib.rs:372`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/lib.rs#L372) | Small |

## Scorecard

| Theme | Verdict | Why |
| --- | --- | --- |
| Failures | Needs work | Errors are precise and carry a position, but truncated numbers are misclassified on two paths. |
| Repeated code | Needs work | The skip scanner and the number rules exist in several copies. |
| Guardrails and build | Fine | CI tests each feature. One feature has a side effect that is not written down. |
| Responsibilities | Fine | Long functions are mostly flat tables or one arm per case. |
| Structure | Fine | Three small cycles, all between types that contain each other. |
| Types and state | Fine | Catch-all matches are safe here. One serializer type allows impossible states. |
| Safety and concurrency | Strong | `unsafe` is rare, small and explained, though not always in the standard form. |
| Tests | Strong | Error text and position are checked exactly. There is one blind spot, described in number 1. |

## Failures

### 1. Misclassified error: a cut-off number is called invalid when it is skipped

The library promises that input which ends too early gives an "EOF" error. Callers who read from a network can then wait for more data and retry ([`src/error.rs:112`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/error.rs#L112)). That works when a number is read into a value. It fails when the number is skipped.

Numbers are skipped in fields your struct does not declare, in `IgnoredAny`, and in `RawValue`. If a chunk ends at `{"unknown": 1.`, a caller who follows the documentation treats good data as corrupt.

| Input ends after | Read as a value | Skipped | Read as `i128` |
| --- | --- | --- | --- |
| `-` | EOF ([`src/de.rs:466`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/de.rs#L466)) | Invalid number ([`src/de.rs:1228`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/de.rs#L1228)) | Invalid number ([`src/de.rs:436`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/de.rs#L436)) |
| `1.` | EOF ([`src/de.rs:556`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/de.rs#L556)) | Invalid number ([`src/de.rs:1249`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/de.rs#L1249)) | not applicable |
| `1e` | EOF ([`src/de.rs:590`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/de.rs#L590)) | Invalid number ([`src/de.rs:1270`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/de.rs#L1270)) | not applicable |

- **Evidence:** found by reading; no rule reported it. The skip functions turn "no more input" into a zero byte, then reject the zero byte as a bad digit. I did not run it. The tests show the intent: every prefix of a valid document must give an EOF error, even when skipped ([`tests/test.rs:636`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/tests/test.rs#L636)). That check leaves out plain numbers. The arrays and objects I read in the tests that use it contain no negative, decimal or exponent number, so the gap stays hidden.
- **Fix:** in `ignore_integer()`, `ignore_decimal()`, `ignore_exponent()` and `scan_integer128()`, return `EofWhileParsingValue` when the input has ended. First add a case such as `[-1.5e3]` to a `test_parse_ok()` call; it should fail before the fix.
- **Why you might leave it:** the error text and category change for some inputs, and someone may match on them. The new answer is the documented one, so this is a bug fix. The extra check runs only when parsing has already failed.

## Repeated code

### 2. Duplicated state machine: `ignore_value()` and `ignore_raw_value()`

Both functions walk over a JSON value without building it. The first has 110 lines, the second 117. Of the first one's 110 lines, 105 are identical in the second. The only real difference is a check on the first key of each object, which stops specially crafted nested `RawValue` input.

A change to the JSON rules must be made in both. If it is made in one, the library can accept a value in one step and reject it in the next. `RawValue` runs both scanners over the same text, one after the other.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    A1["Skipped fields"] --> C1["ignore_value: 110 lines"]
    B1["RawValue: find the end"] --> C1
    D1["RawValue: validate"] --> E1["ignore_raw_value: 117 lines"]
    E1 --> F1["first-key check"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    A2["Skipped fields"] --> C2["ignore_value: one call"]
    B2["RawValue: find the end"] --> C2
    D2["RawValue: validate"] --> E2["ignore_raw_value: one call"]
    C2 --> G2["shared scanner"]
    E2 --> G2
    E2 --> F2["first-key check"]
  end
  current ~~~ suggested
```

`RawValue` text is still scanned twice after this change. Only the duplicate code goes away.

- **Evidence:** [`src/de.rs:1102`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/de.rs#L1102) and [`src/de.rs:1295`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/de.rs#L1295). `long-function` and `deep-nesting` flagged both; nesting reaches five levels. I compared the two with `diff`. `function-similarity` missed the pair in this scan, because it did not count statements inside a loop. The rule now does, and reports the pair with a score of 0.93 when `raw_value` is on.
- **Fix:** move the loop into one private function that takes a "first key" step as a parameter. `ignore_value()` passes a step that does nothing. `ignore_raw_value()` passes the token check.
- **Why you might leave it:** skipping is a hot path, and the shared version adds a small amount of work per object key. Measure it before merging. The copy may have been chosen to keep a security fix away from the hot path.

### 3. Copy-pasted macro: `deserialize_value_ref_number!`

`deserialize_number!` and `deserialize_value_ref_number!` have the same body, line for line. The code for `&Value` already mixes them: `i128` and `u128` use one, the other ten number types use the other. A reader has to compare 25 lines to learn that the names mean nothing.

- **Evidence:** [`src/value/de.rs:169`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/value/de.rs#L169) and [`src/value/de.rs:705`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/value/de.rs#L705), with the mixed use at [`src/value/de.rs:838`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/value/de.rs#L838). Found by reading; `diff` shows only the name differs.
- **Fix:** delete `deserialize_value_ref_number!` and use `deserialize_number!` in its ten places.
- **Why you might leave it:** it is harmless while both stay the same. The deletion is just as harmless, and it removes the chance of drift.

## Guardrails and build

### 4. Undocumented non-additive feature: `arbitrary_precision` changes equality

By default, `3.0` and `3.00` read as `Number` are equal, because both become the same float. With `arbitrary_precision`, a `Number` keeps its text, so they are different. Their hashes change too.

Cargo turns a feature on for the whole program if any dependency asks for it. So adding an unrelated crate can change your comparisons, your hash maps and your deduplication. `Number`'s documentation does not say so.

- **Evidence:** [`src/number.rs:37`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/number.rs#L37) is the default comparison, by value. With the feature on, `N` is a plain `String` ([`src/number.rs:73`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/number.rs#L73)), so the comparison is by text. `non-additive-feature` flagged the module at [`src/number.rs:10`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/number.rs#L10). The tests know about it: see the comment at [`tests/test.rs:893`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/tests/test.rs#L893) and the two expectations at [`tests/test.rs:2705`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/tests/test.rs#L2705).
- **Fix:** say it in the docs of `Number` and beside the feature in `Cargo.toml`. Tell users to compare with `as_f64()` when they mean the numeric value.
- **Why you might leave it:** the behavior cannot change without breaking users, and keeping exact text is the point of the feature. That is a reason not to change the code. It is not a reason to keep quiet.

### 5. Dead configuration: checks for a build that cannot exist

The crate refuses to compile unless `std` or `alloc` is on. Yet 15 other places still ask "is `std` or `alloc` on?". The answer is always yes. Three of them guard an `unreachable!()` arm that is never built. The version for `&Value` has no such checks, which makes two sibling pieces of code look different for no reason.

- **Evidence:** the refusal is at [`src/lib.rs:372`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/lib.rs#L372). Examples are [`src/value/de.rs:296`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/value/de.rs#L296), [`src/value/de.rs:1428`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/value/de.rs#L1428) and [`src/value/ser.rs:32`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/value/ser.rs#L32). I counted them with `grep`; the rest are in `src/map.rs`, `src/raw.rs` and the same two files.
- **Fix:** remove the 15 conditions and the three dead arms. Keep the refusal.
- **Why you might leave it:** `Cargo.toml` says building without both is "not supported *yet*". But `String` is imported from `alloc` without any condition, so these checks do not bring that day closer.

## Safety and concurrency

### 6. Stale comment: "without bounds checking"

Two comments in the float tables say values are read without bounds checking. The code below them uses normal indexing, which does check. Someone auditing for memory safety will stop here for nothing.

- **Evidence:** [`src/lexical/cached.rs:19`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/lexical/cached.rs#L19) and [`src/lexical/cached.rs:51`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/lexical/cached.rs#L51). Found by reading.
- **Fix:** delete both comments.
- **Why you might leave it:** the file is adapted from the `lexical` crate, and staying close to the original has some value.

## What is good

- **Exact error tests.** `test_parse_err()` checks the full message, line and column, for both text and bytes ([`tests/test.rs:669`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/tests/test.rs#L669)).
- **Every good input is tested many ways.** `test_parse_ok()` also reads it through `Value`, skips it, and cuts it at every character ([`tests/test.rs:603`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/tests/test.rs#L603)).
- **Attacks became tests.** Forged and nested `RawValue` input each have a regression test ([`tests/test.rs:2582`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/tests/test.rs#L2582) and the one after it).
- **Safe `RawValue` construction checks its text.** Text from outside goes through `from_borrowed()` ([`src/raw.rs:122`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/raw.rs#L122)). The one public way around it is marked `unsafe` and explains its contract.
- **Broad CI.** Features are tested one at a time, and Miri runs on 32-bit, 64-bit, little-endian and big-endian targets.

## Leave alone

Counts are distinct places across both scans.

| Finding | Count | Why |
| --- | --- | --- |
| `long-function` | 19 | Test data tables, one arm per JSON kind, or arithmetic with long explanations. Splitting them would hide the pattern. |
| `deep-nesting` | 2 | `parse_integer()` and `f64_from_parts()` are short loops over single bytes, with speed in mind. |
| `weak-test-assertion` | 13 | The test only needs a rejection, a successful read, or a macro that compiles. |
| `weak-test-assertion`, false alarm | 7 | These do assert, through `test_parse_err()` or `trybuild`. The tool could not see it. |
| `wildcard-internal-enum-match` | 9 | "Any other JSON kind" always means wrong type or not found. A new kind of JSON value is not coming. |
| `library-panic-surface` | 8 | The value was checked just before, or the caller broke the call order that serde expects. |
| `non-additive-feature` | 6 | Alternative implementations behind documented switches. Removing them would break users. |
| `unsafe-outside-allowed-modules` | 6 | Three have the reason beside them without the `SAFETY:` prefix. Three in `src/raw.rs` cast between `str` and a transparent wrapper around it. Adding the comments would be a kind extra. |
| `module-use-cycle` | 3 | `Value` contains `Map`, and `Map` contains `Value`. The parser and `Number` share one small type. A float table and its type name each other. |
| `module-coupling-hub` | 1 | `value` is the public center of the crate: 7 modules use it and it uses 6. |
| Illegal states in `Compound` (found by reading) | 16 arms | One type serves seven serializer roles, so 16 `unreachable!()` arms cover states that only structs can have ([`src/ser.rs:471`](https://github.com/serde-rs/json/blob/fb0e0849a5f39efdf2847519d762fd130ec9f290/src/ser.rs#L471)). Splitting it is cleaner, but it is a hot path and I found no way to reach those arms by normal use. |

## What was checked

| Theme | Distinct findings | To fix |
| --- | --- | --- |
| Responsibilities | 25 | 4, all in number 2 |
| Tests | 20 | 0 |
| Types and state | 9 | 0 |
| Failures | 8 | 0 |
| Guardrails and build | 7 | 1, number 4 |
| Safety and concurrency | 6 | 0 |
| Structure | 4 | 0 |
| **Total** | **79** | **5** |

Numbers 1, 3, 5 and 6 came from reading, so they are not in this table.

- **Raw counts:** 65 findings with default features, 81 with all features. The second scan counts three places twice, because the float code is also compiled into a test.
- **Opened:** every flagged place, and most of `de.rs`, `read.rs`, `raw.rs`, `number.rs`, `value/de.rs` and `ser.rs`. I did not read `map.rs`, `macros.rs` or the large float modules in full.
- **Clean:** Repeated code had no findings from the rules in this scan, although reading found two problems. The corrected `function-similarity` rule now reports three pairs with all features: the skip scanners in number 2, and two pairs of number constructors in `number.rs`. The counts in this report are from the original scan. Growth had none, but its rules look for functions named in settings, and there were none.
- **Not checked:** most Boundaries and IO rules, because they need a `deeplint.toml` that describes the intended design.
- **Not fully analyzed:** both scans ended as `partial`, with 33 and 50 diagnostics. Allowing the project's macros in a scratch copy cut 50 to 38 and changed no finding. The rest concern `fast_arithmetic`, a switch set by `build.rs`, and Miri. Missing findings in the float code prove nothing.
- **Not run:** nothing was built or executed. Number 1 is read from the code, and the cost in number 2 is not measured. The diagram was not rendered. Links assume this commit is public in `serde-rs/json`.

To repeat the scans, from the repository root:

```sh
deeplint-rs check --format ndjson > ../report.ndjson
deeplint-rs check --format ndjson \
  --feature preserve_order --feature raw_value --feature unbounded_depth \
  --feature float_roundtrip --feature arbitrary_precision > ../report-allfeat.ndjson
```

Both commands exit with status 2 because the scan is partial. A verdict for every finding is in `ledger.ndjson` and `ledger-allfeat.ndjson`, next to this report.
