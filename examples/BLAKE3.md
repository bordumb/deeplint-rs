# Architecture report: BLAKE3

Commit [`3d2992d`](https://github.com/BLAKE3-team/BLAKE3/tree/3d2992d47ca48a023da9f20dd458d1dadc3ab895) (version 1.8.9) · 24 December 2026 · deeplint-rs 0.1.0 · no `deeplint.toml`

Library scanned for `x86_64-unknown-linux-gnu` with `mmap`, `rayon`, `serde`, `zeroize` and `traits-preview`. The library scan was **partial**: see [What was checked](#what-was-checked).

## The short version

The hashing core is careful, well explained and tested against an independent implementation. The main problem is at its edge: `Hasher::reset()` forgets one field, so a hasher used for subtrees is broken after a reset, and a release build can return a wrong value without an error. Fix that first, then the crash in `b3sum --check`. Both are a few lines.

Nothing was built or run. Every problem below comes from reading the code. Only number 3 is linked to a deeplint-rs finding.

| Fix first | Problem | Where | Size |
| --- | --- | --- | --- |
| 1 | Incomplete reset. A reused subtree hasher panics or gives a wrong value. | [`src/lib.rs:1164`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/src/lib.rs#L1164) | Small |
| 2 | Crash on a recoverable error. One bad line stops `b3sum --check`. | [`b3sum/src/main.rs:391`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/b3sum/src/main.rs#L391) | Small |
| 3 | Unsound safe API. Hidden but public code can run instructions the CPU lacks. | [`src/platform.rs:44`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/src/platform.rs#L44) | Small |
| 4 | Split source of truth. The build script and the source identify the CPU differently. | [`build.rs:41`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/build.rs#L41) | Medium |
| 5 | Duplicated decision. The SIMD width table is written twice. | [`src/platform.rs:21`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/src/platform.rs#L21) | Small |

## Scorecard

| Theme | Verdict | Why |
| --- | --- | --- |
| Types and state | Needs work | `reset()` leaves a field behind (1). |
| Failures | Needs work | The library handles errors well, but `b3sum` can crash on a malformed line (2). |
| Safety and concurrency | Needs work | Unsafe code is contained, but its main safety claim can be bypassed (3). |
| Guardrails and build | Needs work | CPU detection uses two methods that can disagree (4). |
| Repeated code | Fine | One table to merge (5). The other copies follow a frozen algorithm. |
| Structure | Fine | One small import cycle around shared constants. |
| Responsibilities | Fine | Long functions are long for good reasons. |
| Tests | Strong | Reference comparison, fixed vectors, seeded fuzzing and guard pages. |

## Types and state

### 1. Incomplete reset: `Hasher::reset()` keeps the old subtree offset

`reset()` promises the same result as a new `Hasher`. It clears the chunk state and the stack, but not `initial_chunk_counter`. That field is set by `set_input_offset()`, which callers use to hash parts of a large input separately.

After a reset the position is 0 but the recorded start is still the old one, so `position - start` goes below zero:

- With overflow checks on, as in a default debug build, the next `update()` or `count()` panics.
- In a default release build the number wraps around, and the tree can be put together in the wrong order.
- Calling `set_input_offset()` again panics with "hasher has already accepted input". `finalize()` panics too.

People who hash with only `new`, `update` and `finalize` are not affected.

The wrong order comes from this rule, which decides how many entries stay on the stack:

$$\text{entries to keep} = \text{popcount}\big((\text{position} - \text{start}) \bmod 2^{64}\big)$$

Popcount is the number of one-bits. Take a hasher that started at chunk 4, was reset, and then receives three chunks. After two chunks the rule should give popcount(2) = 1, so the first two chunks merge. It gives popcount(2 − 4) = 63, so they do not. The final step then builds `(c0, (c1, c2))` instead of `((c0, c1), c2)`, and `finalize_non_root()` returns that wrong value without an error.

- **Evidence:** found by reading; no rule reported it. The reset is at [`src/lib.rs:1164`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/src/lib.rs#L1164), the subtraction at [`src/lib.rs:1191`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/src/lib.rs#L1191) and [`src/lib.rs:1475`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/src/lib.rs#L1475), and the offset is set at [`src/hazmat.rs:239`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/src/hazmat.rs#L239). `test_reset` at [`src/test.rs:680`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/src/test.rs#L680) never sets an offset. The example was worked out by hand, not run.
- **Fix:** set `self.initial_chunk_counter = 0` in `reset()`. Add a test that sets an offset, hashes, resets, and compares three chunks with a new hasher. `Hasher::zeroize()` already lists every field so that a new one breaks the build; `reset()` could do the same.
- **Why you might leave it:** `hazmat` is for experts, and its examples make a new hasher each time. That does not outweigh a silent wrong value from a documented method.

## Failures

### 2. Crash on a recoverable error: one malformed line stops `b3sum --check`

`parse_check_line()` checks that the hash is 64 **bytes** long, then reads 64 **characters**. A non-English letter can take two or more bytes, so there can be fewer characters than expected.

A line whose hash is 62 valid hex digits followed by `é` has 64 bytes but 63 characters. The code runs out and panics. `b3sum` should print "Invalid hex", count one failure and continue. Instead, the remaining lines are never checked. It does not report a false success.

- **Evidence:** found by reading; no rule reported it. The length check is at [`b3sum/src/main.rs:386`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/b3sum/src/main.rs#L386) and the `unwrap()` at [`b3sum/src/main.rs:391`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/b3sum/src/main.rs#L391). The test for non-ASCII hashes at [`b3sum/src/unit_tests.rs:182`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/b3sum/src/unit_tests.rs#L182) starts with a bad character, so it fails cleanly before reaching the gap.
- **Fix:** read `hash_hex.as_bytes()` in pairs and let `hex_half_byte()` take a byte. Add the 62-digits-plus-`é` line to the failure tests. Do not switch to `Hash::from_hex`: it accepts capital letters, which `b3sum` rejects.
- **Why you might leave it:** the file has to be damaged or hostile, and the exit status still signals failure. But handling bad lines is this function's job.

## Safety and concurrency

### 3. Unsound safe API: `Platform` can be built without checking the CPU

The unsafe calls in `platform.rs` are explained by "Safe because detect() checked for platform support". That is true inside the crate. But `Platform` is a public enum, so other code can write `Platform::AVX2` and call its safe methods without any check. On a CPU without AVX2 that is undefined behavior, most likely a crash.

The module is hidden from the docs and marked unstable. Nothing in this repository misuses it.

- **Evidence:** four `unsafe-outside-allowed-modules` findings, at `src/platform.rs` lines 134, 170, 236 and 341. They only ask for a `// SAFETY:` comment; reading showed that the existing claim has a gap. The enum is at [`src/platform.rs:44`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/src/platform.rs#L44).
- **Fix:** put `#[non_exhaustive]` on each x86 variant, so other crates cannot create one. The benchmarks already use the checked constructors, such as `Platform::avx2()`. Then reword the comments as `// SAFETY:` and name that rule.
- **Why you might leave it:** the module says it is for benchmarks only. But `hash_many()` in the same file already defends against misuse because "it's technically public", so the project's own standard covers this.

## Guardrails and build

### 4. Split source of truth: two ways to identify the CPU

`build.rs` splits the target's name at the dashes and compares the first part with a short list. The Rust source asks the compiler with `target_arch`. The build script decides which SIMD modules exist, and the source decides which ones to call. When they disagree, the build breaks or loses speed:

- `x86_64h-apple-darwin` is `x86_64` to the compiler but not to `build.rs`. The source would call `sse2`, `sse41` and `avx2` modules that were never included, so it should not compile.
- `arm64e-apple-darwin` is `aarch64` to the compiler but not to `build.rs`. NEON would stay off without a message.
- `thumbv7neon-*` targets with the `neon` feature on would also get no NEON and no message.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    A1["target name"] --> B1["build.rs: compare first part"]
    C1["compiler target_arch"] --> D1["platform.rs: which modules to call"]
    B1 --> E1["SIMD modules that exist"]
    D1 -. "assumes a match" .-> E1
  end
  subgraph suggested ["Suggested"]
    direction LR
    C2["compiler target_arch"] --> B2["build.rs: read CARGO_CFG_TARGET_ARCH"]
    C2 --> D2["platform.rs: which modules to call"]
    B2 --> E2["SIMD modules that exist"]
    D2 --> E2
  end
  current ~~~ suggested
```

"Target name" is gone from "Suggested" because the CPU type no longer comes from it. ARMv7 still needs a separate check, since the compiler calls every 32-bit ARM target `arm`.

- **Evidence:** found by reading; the scan does not cover `build.rs`. The name is split at [`build.rs:41`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/build.rs#L41), and `CARGO_CFG_TARGET_ARCH` is already used at [`build.rs:71`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/build.rs#L71). The three targets come from general knowledge of Rust's target list. None was built.
- **Fix:** make `is_x86_64()`, `is_x86_32()`, `is_aarch64()` and `is_wasm32()` read `CARGO_CFG_TARGET_ARCH`. Do the same for Windows with `CARGO_CFG_TARGET_ENV`. Print a warning when `neon` is on but not used.
- **Why you might leave it:** every target in the project's CI works today, and these are rare. A change here needs the whole CI matrix to prove it safe.

## Repeated code

### 5. Duplicated decision: the SIMD width table is written twice

`MAX_SIMD_DEGREE` and `MAX_SIMD_DEGREE_OR_2` each have their own list of CPU types and widths. They differ in one value: 1 becomes 2. A new width must be added to both, and both are used to size buffers.

A comment says the copy should go once `cmp::max` works in constants. A plain `if` already does.

- **Evidence:** found by reading, at [`src/platform.rs:3`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/src/platform.rs#L3) and [`src/platform.rs:21`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/src/platform.rs#L21).
- **Fix:** replace the second list with `pub const MAX_SIMD_DEGREE_OR_2: usize = if MAX_SIMD_DEGREE > 2 { MAX_SIMD_DEGREE } else { 2 };`.
- **Why you might leave it:** the two lists agree today and rarely change. The fix is one line, so there is little reason to wait.

## What is good

- **The hard parts are explained.** `push_cv()` has 33 lines of comment on why merges wait, and what would go wrong otherwise.
- **The tests have an independent answer.** The library is compared with a separate reference implementation, fixed test vectors and seeded random inputs.
- **CI covers the fallbacks.** The main job runs 30 combinations: five SIMD levels, three kinds of implementation, debug and release. Other jobs cover big-endian CPUs, 32-bit ARM and WebAssembly.
- **C calls check their buffers.** Each `hash_many` wrapper around C or assembly checks the output length first, in release builds too.
- **Secrets are handled with care.** Hash comparison is constant-time, and `Debug` output hides the hasher's key and state.
- **Errors in checkfiles count as failures.** `b3sum` treats a bad line as a mismatch, which is the safe direction.

## Leave alone

| Finding | Count | Why |
| --- | --- | --- |
| `library-panic-surface`, library | 13 | Twelve convert slices whose length is fixed. The other pops a stack that holds at least two entries. |
| `library-panic-surface`, other crates | 4 | Two are fixed-length conversions in the reference code. Two are in the test vector generator. |
| `long-function`, library | 3 | `update_with_join()` has 129 lines, over a third of them comments, and does one job. `hash_many()` has one call per CPU type. |
| `long-function`, `b3sum` tests | 2 | Step-by-step command-line scenarios that read well in order. |
| `module-use-cycle` | 1 | `platform` and `portable` import constants and types from the crate root. Moving them would tidy the imports and change nothing for users. |
| `unsafe-outside-allowed-modules`, `src/io.rs` | 1 | The safety argument is there, 20 lines long, above the function. |
| `unsafe-outside-allowed-modules`, C bindings | 8 | Short calls in a crate that says it is only for tests and benchmarks. |
| `weak-test-assertion`, library | 8 | Seven check calls with one failure cause or one error kind. One only needs to compile. |
| `weak-test-assertion`, `b3sum` | 2 | One runs clap's own `debug_assert()`, which the tool does not recognize. One expects any failure from `--length` without a value. |

Two more that the main scan did not report:

- **Near-identical SSE2 and SSE4.1 code.** `rust_sse2.rs` (812 lines) and `rust_sse41.rs` (801 lines) differ in one helper, its 12 uses, and the names of CPU features. The algorithm is frozen, and the same tests run on both.
- **An outdated comment.** [`src/platform.rs:333`](https://github.com/BLAKE3-team/BLAKE3/blob/3d2992d47ca48a023da9f20dd458d1dadc3ab895/src/platform.rs#L333) says the assembly always writes at least one block. The Unix assembly now returns at once for zero blocks. The early return is harmless; correct the comment when you are next there.

## What was checked

**46 findings, all opened:** 30 in the library, 4 in `b3sum`, 8 in the C bindings, 2 in `test_vectors` and 2 in `reference_impl`. The two crates in `tools/` had none. Verdicts: 4 fix (all problem 3), 41 keep, 1 linter gap.

| Theme | Findings |
| --- | --- |
| Failures | 17 |
| Safety and concurrency | 13 |
| Tests | 10 |
| Responsibilities | 5 |
| Structure | 1 |
| Repeated code, Types and state, Growth, Guardrails and build | 0 |

**Not analyzed.** The library scan ended as `partial` with 24 diagnostics. `build.rs` creates its own switches, such as `blake3_avx2_ffi`, and deeplint-rs cannot know their values. It skipped the SIMD modules: 9 files and 3,482 lines. No finding there proves nothing.

**Extra scan, counted only.** In a scratch copy, the switches were replaced by fixed values for x86 with `prefer_intrinsics`. That scan gave 190 findings, 160 more than before. Of those, 140 are unsafe code without a `// SAFETY:` comment in the SIMD files. The 160 were not judged one by one.

**Read by hand:** `lib.rs`, `platform.rs`, `io.rs`, `join.rs`, `guts.rs`, `hex.rs`, `build.rs` and `b3sum/src/main.rs`, almost in full; parts of `hazmat.rs`, the SIMD modules, the tests and CI.

**Not checked:** the C code and assembly, apart from the zero-block case above; the WebAssembly module; boundaries and IO, because the project has no `deeplint.toml` that states its rules; speed.

To repeat the main scans, work in a copy, because Cargo writes a missing `Cargo.lock`:

```sh
deeplint-rs check --format ndjson --target x86_64-unknown-linux-gnu \
  --feature mmap --feature rayon --feature serde \
  --feature zeroize --feature traits-preview > x86.ndjson

# then once in each of: b3sum, c/blake3_c_rust_bindings, test_vectors,
# reference_impl, tools/compiler_version, tools/instruction_set_support
deeplint-rs check --format ndjson > NAME.ndjson
```
