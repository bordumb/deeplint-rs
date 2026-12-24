# Architecture report: bytes

Commit `67edc2b` (v1.12.2) · 2026-12-24 · deeplint-rs 0.1.0 · default settings, target `aarch64-apple-darwin`, default features

## The short version

`bytes` is careful, heavily tested low-level code, and no memory-safety bug was found. Two small public bugs were: some `BytesMut` comparisons give the reversed answer, and four panic messages have their numbers swapped. Fix those two first. Then write down the rules that the unsafe code relies on, and keep the reference counting in one place.

| Fix first | Problem | Where | Size |
| --- | --- | --- | --- |
| 1 | Reversed comparison. `vec < bytes_mut` answers the opposite question. | [`src/bytes_mut.rs:1799`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes_mut.rs#L1799) | Small |
| 2 | Swapped arguments. The panic says 9 bytes fit and 8 do not. | [`src/buf/buf_mut.rs:965`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/buf/buf_mut.rs#L965) | Small |
| 3 | Undocumented safety contract. 42 unsafe items rely on unwritten rules. | [`src/bytes.rs:113`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes.rs#L113) | Medium |
| 4 | Narrow concurrency model. Loom checks cloning only. | [`src/bytes.rs:1637`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes.rs#L1637) | Medium |
| 5 | Duplicated protocol. Reference counting is written three times. | [`src/bytes.rs:1551`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes.rs#L1551) | Medium |

## Scorecard

| Theme | Verdict | Why |
| --- | --- | --- |
| Correct results | Needs work | Two `PartialOrd` impls for `BytesMut` are reversed. No rule covers this; found by reading. |
| Structure | Fine | Two import cycles and four hubs, all from deliberate conversions and adapters. |
| Responsibilities | Fine | One 180-line function, `reserve_inner()`. It is hard, but it is one job. |
| Repeated code | Needs work | Three copies of the reference-counting steps. |
| Failures | Needs work | Panics are deliberate, but one message is wrong in four places. |
| Safety and concurrency | Needs work | The code looks sound, but its rules are mostly unwritten. |
| Tests | Fine | Broad, with Miri, sanitizers and Loom. Ordering and panic text are not checked. |
| Guardrails and build | Needs work | Clippy is switched off in CI. |

## Correct results

### 1. Reversed comparison: `Vec<u8>` and `&str` against `BytesMut`

`vec.partial_cmp(&bytes_mut)` returns `bytes_mut.partial_cmp(&vec)`. That is the answer with the sides swapped. So `vec![1] < BytesMut::from(&[2][..])` is `false`, although 1 is less than 2. `&str` against `BytesMut` has the same fault. Code that compares these two types with `<` or `>` gets a wrong result with no error.

```rust
impl PartialOrd<BytesMut> for Vec<u8> {
    fn partial_cmp(&self, other: &BytesMut) -> Option<cmp::Ordering> {
        other.partial_cmp(self)      // sides swapped
    }
}
```

- **Evidence:** [`src/bytes_mut.rs:1801`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes_mut.rs#L1801) and [`src/bytes_mut.rs:1867`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes_mut.rs#L1867). Found by reading; no rule reported it, and it was not run. The same impls for `Bytes` keep the right order, at [`src/bytes.rs:861`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes.rs#L861) and [`src/bytes.rs:909`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes.rs#L909). A search of `tests/` found no ordering test.
- **Fix:** Compare `self` with `other` as byte slices, as `Bytes` does. Add one test that checks every pair of types in both directions.
- **Why you might leave it:** Somebody may depend on the wrong order. That is unlikely, because the opposite comparison, `bytes_mut < vec`, is already right and contradicts it.

## Failures

### 2. Swapped arguments: `panic_does_not_fit()` in `BufMut`

The helper takes the size of the integer, then the number of bytes asked for. `Buf` passes them in that order. `BufMut` passes them the other way round, in four places. `put_uint(n, 9)` therefore says "the integer type can fit 9 bytes, but nbytes is 8". The person debugging the crash is sent the wrong way.

- **Evidence:** the helper at [`src/lib.rs:214`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/lib.rs#L214); swapped calls at [`src/buf/buf_mut.rs:965`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/buf/buf_mut.rs#L965), [`src/buf/buf_mut.rs:994`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/buf/buf_mut.rs#L994), [`src/buf/buf_mut.rs:1053`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/buf/buf_mut.rs#L1053) and [`src/buf/buf_mut.rs:1082`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/buf/buf_mut.rs#L1082); correct calls at [`src/buf/buf_impl.rs:52`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/buf/buf_impl.rs#L52) and [`src/buf/buf_impl.rs:63`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/buf/buf_impl.rs#L63). Found by reading, not run. A rule flagged the helper for panicking, which is fine; the callers are at fault.
- **Fix:** Swap the arguments in the four calls. Add the expected text to `#[should_panic]` at [`tests/test_buf_mut.rs:117`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/tests/test_buf_mut.rs#L117) and [`tests/test_buf_mut.rs:131`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/tests/test_buf_mut.rs#L131). Today those tests accept any panic, so they pass with the wrong message.
- **Why you might leave it:** The panic itself is right, and only the text is wrong. The fix is four lines, so this does not win.

## Safety and concurrency

### 3. Undocumented safety contract: the `Vtable` functions and their helpers

Each `Bytes` carries a table of functions that clone, convert and free its memory. They are correct only if `data`, `ptr` and `len` obey rules, such as "`ptr + len` is the end of the buffer until it is shared". The table documents only the argument order. The comment on `Send` and `Sync` says "Vtable must enforce this behavior", but not which behavior. A person who adds or changes a table must work the rules out from six existing ones.

- **Evidence:** the table at [`src/bytes.rs:113`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes.rs#L113), the comment at [`src/bytes.rs:667`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes.rs#L667), and one rule that is written down, but deep inside a function, at [`src/bytes.rs:1238`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes.rs#L1238). `unsafe-outside-allowed-modules` reported 93 places; 42 belong to this problem.
- **Fix:** Write a `# Safety` section on `Vtable`: who owns `data`, which calls use up a reference, what `ptr` and `len` must point into, and what makes sharing across threads sound. Let each function point to it and add only its own extra rule. Do not paste 42 comments.
- **Why you might leave it:** A comment proves nothing, and Miri, the sanitizers and Loom do catch mistakes. They catch them only on paths that a test takes.

### 4. Narrow concurrency model: Loom checks cloning only

Loom tries the possible thread orderings of a small test. This crate has two such tests, and both do the same thing: two threads clone one `Bytes`. No model converts, reclaims or reads "am I the only owner?" while another thread drops its handle. Those steps decide whether memory may be reused, so a wrong ordering there could corrupt data.

- **Evidence:** the only models are at [`src/bytes.rs:1645`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes.rs#L1645) and [`src/bytes_mut.rs:2069`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes_mut.rs#L2069). The unmodeled decisions are at [`src/bytes.rs:1387`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes.rs#L1387), [`src/bytes.rs:1426`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes.rs#L1426), [`src/bytes_mut.rs:711`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes_mut.rs#L711) and [`src/bytes_mut.rs:1968`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes_mut.rs#L1968). Found by reading.
- **Fix:** Add models for drop against `Vec::from`, drop against `BytesMut::from`, and drop against `BytesMut::reserve`.
- **Why you might leave it:** The orderings read as correct, and the same pattern is used by `Arc`. ThreadSanitizer also runs in CI, but the integration tests start threads in only one place, [`tests/test_bytes.rs:855`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/tests/test_bytes.rs#L855).

## Repeated code

### 5. Duplicated protocol: three hand-written reference counts

`Bytes`, `BytesMut` and `Bytes::from_owner` each have their own counter. Each repeats the same steps: add one, abort on overflow, subtract one, synchronize, free. Two copies even repeat the same long comment and the same workaround for ThreadSanitizer. A change to that workaround must be made three times, and a missed copy would be a memory bug.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    A1["Bytes Shared"] --> B1["count steps, copy 1"]
    C1["BytesMut Shared"] --> D1["count steps, copy 2"]
    E1["Owned"] --> F1["count steps, copy 3"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    A2["Bytes Shared"] --> G2["RefCount: add, release, is_unique"]
    C2["BytesMut Shared"] --> G2
    E2["Owned"] --> G2
  end
  current ~~~ suggested
```

The three copies become one `RefCount`. The three storage types stay, because each frees its memory differently.

- **Evidence:** adding at [`src/bytes.rs:1121`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes.rs#L1121), [`src/bytes.rs:1463`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes.rs#L1463) and [`src/bytes_mut.rs:1598`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes_mut.rs#L1598); releasing at [`src/bytes.rs:1153`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes.rs#L1153), [`src/bytes.rs:1553`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes.rs#L1553) and [`src/bytes_mut.rs:1607`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes_mut.rs#L1607). `micro-helper-duplication` reported only the smallest pair, the "is it unique?" helpers at [`src/bytes.rs:1452`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes.rs#L1452) and [`src/bytes_mut.rs:2016`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes_mut.rs#L2016).
- **Fix:** Put a private `RefCount` around the atomic counter, with `add()`, `release()` that returns whether it was the last, and `is_unique()`. The caller still frees the memory. The Loom models from number 4 then exercise the one shared copy.
- **Why you might leave it:** The copies agree today: `isize::MAX as usize` and `usize::MAX >> 1` are the same limit. The code is also sensitive to speed, so benchmark the change.

### 6. Incomplete forwarding: `&mut T` and `Box<T>` skip `put_bytes()`

When a `BufMut` is passed as `&mut buf` or in a `Box`, a macro passes each call on to the real buffer. For `Buf`, that list is complete. For `BufMut`, 20 methods that could be passed on are missing. The bytes written are the same, but `put_bytes()` falls back to a loop instead of the fast version that `Vec`, slices and `BytesMut` provide.

- **Evidence:** the macro at [`src/buf/buf_mut.rs:1353`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/buf/buf_mut.rs#L1353) against the trait at [`src/buf/buf_mut.rs:30`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/buf/buf_mut.rs#L30); the fast version at [`src/bytes_mut.rs:1382`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes_mut.rs#L1382). Version 1.12.2 lists a speed-up of `BytesMut::put_bytes`, which these callers miss. Found by comparing the two lists with a script; the slowdown was not measured. The missing methods are `has_remaining_mut`, `put_bytes`, and the 128-bit, variable-size and float writers.
- **Fix:** Add them to the macro, starting with `put_bytes`. Extend `test_deref_bufmut_forwards` at [`tests/test_buf_mut.rs:275`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/tests/test_buf_mut.rs#L275) to cover them.
- **Why you might leave it:** Only `put_bytes` has a faster version inside this crate. The others matter only to outside types that override them.

## Guardrails and build

### 7. Dead guardrail: Clippy is commented out in CI

The repository has a `clippy.toml`, but no CI job runs Clippy. The job is commented out under a "TODO". New warnings reach the main branch unseen, and the changelog shows them being cleaned up by hand.

- **Evidence:** [`.github/workflows/ci.yml:34`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/.github/workflows/ci.yml#L34), [`clippy.toml:1`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/clippy.toml#L1) and [`CHANGELOG.md:62`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/CHANGELOG.md#L62). Found by reading.
- **Fix:** Turn the job on with a pinned toolchain. When number 3 is done, add `clippy::undocumented_unsafe_blocks` and `clippy::missing_safety_doc` so that the rules stay written down.
- **Why you might leave it:** New Clippy releases add warnings and break builds. Pinning the version avoids that.

## What is good

- **Layers of checking.** CI runs Miri with strict provenance, address and thread sanitizers, Loom, 32-bit and big-endian targets, `no_std` builds and the oldest supported Rust version.
- **Allocators as tests.** Two test files replace the memory allocator. One hands out odd addresses; the other panics if memory is freed with the wrong size ([`tests/test_bytes_vec_alloc.rs:73`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/tests/test_bytes_vec_alloc.rs#L73)).
- **Panic safety.** Memory for the shared header is reserved before ownership moves, so a failed allocation cannot free the buffer twice ([`src/bytes_mut.rs:1131`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes_mut.rs#L1131)).
- **Comments that give reasons.** The atomic orderings and the buffer-reuse conditions are explained where they are used.
- **Few dependencies.** Two optional ones, `serde` and `portable-atomic`.

## Leave alone

| Finding | Count | Why |
| --- | --- | --- |
| Unsafe code without a `SAFETY` comment | 47 | 26 are short blocks whose bound is visible beside them, 15 follow the `BufMut` trait's documented methods, and 6 state their rule in prose or a debug check. |
| Unsafe code that does have a comment | 4 | The tool missed it: [`src/bytes.rs:285`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes.rs#L285), [`src/bytes_mut.rs:340`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes_mut.rs#L340), [`src/bytes_mut.rs:420`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes_mut.rs#L420), [`src/bytes_mut.rs:1279`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes_mut.rs#L1279). |
| Tests with weak or no assertions | 14 | 3 are checked by the test's own allocator, which the tool cannot see. The other 11 are compile-time or "does not crash" tests, or check an error that carries no reason. |
| Panics in library code | 6 | Documented panics, sizes that come from a live `Vec`, or helpers whose job is to stop. |
| Hub modules and import cycles | 6 | `Buf` and `BufMut` offer adapters such as `take()`, and `Bytes` and `BytesMut` convert into each other. Splitting them would not remove the link. |
| Long functions | 3 | `reserve_inner()` ([`src/bytes_mut.rs:631`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes_mut.rs#L631)) is 180 lines, and an overflow in `reserve` was fixed in 1.11.1. Its branches share one update of pointer and capacity, so it is easier to check whole. Split it if it needs another fix. The others are a commented atomic step and a flat test. |
| Feature that swaps a backend | 1 | `extra-platforms` replaces the atomic types with matching ones, and they stay private. |

## What was checked

**Findings:** 124 advisories, no errors. After triage: 43 to fix, which are numbers 3 (42) and 5 (1); 74 to keep; 7 where the tool was wrong. Numbers 1, 2, 4, 6 and 7 were found by reading.

| Theme | Findings |
| --- | --- |
| Safety and concurrency | 93 |
| Tests | 14 |
| Failures | 6 |
| Structure | 6 |
| Responsibilities | 3 |
| Repeated code | 1 |
| Guardrails and build | 1 |

- **Opened:** the code at every finding. `bytes.rs`, `bytes_mut.rs`, the `BufMut` code and the CI scripts were read closely. `buf_impl.rs`, the tests and the benches were read only in part or not at all.
- **Clean:** Types and state, and Growth, had no findings. Growth rules need names in the settings, so that means little.
- **Not checked:** Boundaries and IO. Those rules need project settings, and there are none.
- **The scan was `partial`.** It had 11 diagnostics: 5 about macros and 6 about `cfg` conditions such as `miri`. A missing finding proves nothing. Listing the four macros as allowed, in a scratch copy, removed the 5 and left the same 124 findings. The `cfg` ones stayed.
- **Counts are floors.** The tool reports one place per owner. It did not list `Send` and `Sync` for `BytesMut` ([`src/bytes_mut.rs:1724`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/bytes_mut.rs#L1724)) or an unsafe block inside a macro ([`src/buf/buf_impl.rs:30`](https://github.com/tokio-rs/bytes/blob/67edc2b999d669eb4f471aff576e213dbcb58871/src/buf/buf_impl.rs#L30)).
- **Not run:** the project was not built or tested. The `serde`, `extra-platforms` and Loom builds were not scanned.

To repeat the run, from the repository root:

```sh
deeplint-rs check --format ndjson > ../report.ndjson
```

The evidence is in `report.ndjson`, and the verdict for each finding is in `ledger.ndjson`, both next to this report.
