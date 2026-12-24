# Architecture report: ratatui

Commit `87dd4e3` (16 December 2026) · report of 24 December 2026 · deeplint-rs 0.1.0 · default settings, plus one scratch run with the crate rules from `ARCHITECTURE.md`

## The short version

Ratatui is in good shape. The crate split is real: the core crate reaches no terminal library, no `unsafe` was found, and most large numbers are handled with care. The problems are small and local: four places where one copy of a rule is right and its neighbour is wrong. Start with the Termina backend, which drops bold or dim text styling that it should keep.

Nothing here was run. Every bug below was found or confirmed by reading the code, so write the failing test first.

| Fix first | Problem | Where | Size |
| --- | --- | --- | --- |
| 1 | Diverged copies. The Termina backend loses dim when bold ends, and the reverse. | [`ratatui-termina/src/lib.rs:436`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ratatui-termina/src/lib.rs#L436) | Small |
| 3 | Integer wraparound. A `Min` above 32,767 becomes a negative minimum. | [`ratatui-core/src/layout/layout.rs:1016`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ratatui-core/src/layout/layout.rs#L1016) | Small |
| 4 | Mixed coordinate systems. A `Top` chart legend can sit one row too low. | [`ratatui-widgets/src/chart.rs:237`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ratatui-widgets/src/chart.rs#L237) | Small |
| 5 | Opaque error. `TermwizBackend::new()` returns an error that common error crates cannot absorb with `?`. | [`ratatui-termwiz/src/lib.rs:125`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ratatui-termwiz/src/lib.rs#L125) | Small, but breaks the API |
| 2 | Diverged copies. Two example apps misread the Apple Terminal version. | [`examples/apps/flex/src/main.rs:610`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/examples/apps/flex/src/main.rs#L610) | Small |

## Scorecard

| Theme | Verdict | Why |
| --- | --- | --- |
| Boundaries and IO | Strong | The crate rules in `ARCHITECTURE.md` hold for normal dependencies. |
| Structure | Fine | Two import cycles, both between a parent module and its own children. |
| Responsibilities | Fine | `Chart` rendering does too much in one place. Most other long functions are one algorithm. |
| Repeated code | Needs work | Copies of the same rule have drifted apart in the backends and the examples. |
| Failures | Fine | One opaque public error. The library panics rest on conditions that hold. |
| Types and state | Needs work | The layout code uses `i16` for a value the API takes as `u16`. The legend code mixes two coordinate systems. |
| Growth | Fine | Some layout modes add a rule for every pair of items. The default cache hides most of it. |
| Tests | Fine | Many "does not panic" tests, which is right for drawing code. One does not check what its name says. |
| Guardrails and build | Strong | Workspace lints forbid `unsafe`, and no crate switches a shared check off. |

## Repeated code

### 1. Diverged copies: Termina forgets the style it should keep

Terminals have one "normal intensity" code, and it switches off bold and dim together. So when bold ends and dim stays, a backend must switch dim back on. Crossterm and Termion do this. Termina does not: a bold and dim cell followed by a dim cell is drawn as plain text. The same happens to bold when dim ends.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    X1["Crossterm backend"] --> XR1["restores the kept style"]
    N1["Termion backend"] --> NR1["restores the kept style, second copy"]
    T1["Termina backend"] --> TR1["no restore: style is lost"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    X2["Crossterm backend"] --> XR2["restores the kept style"]
    N2["Termion backend"] --> NR2["restores the kept style, second copy"]
    T2["Termina backend"] --> TR2["restores the kept style, third copy"]
  end
  current ~~~ suggested
```

The rule would still live in three places. One shared helper in `ratatui-core` would end that, but it adds public API to the crate meant to change least. Fix the bug first.

- **Evidence:** [`ratatui-termina/src/lib.rs:436`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ratatui-termina/src/lib.rs#L436) sends the "normal" code, and only styles in `added` are switched on afterwards. A style present before and after is not in `added`. Compare [`ratatui-crossterm/src/attributes.rs:30`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ratatui-crossterm/src/attributes.rs#L30) and [`ratatui-termion/src/lib.rs:488`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ratatui-termion/src/lib.rs#L488). Found by reading. The rule only flagged the function's length.
- **Fix:** when bold or dim is removed, add `to & (BOLD | DIM)` to `added`, as Crossterm does. Test `BOLD | DIM` to `DIM`, and `BOLD | DIM` to `BOLD`.
- **Why you might leave it:** few apps combine bold and dim. The fix is still a few lines.

### 2. Diverged copies: two examples misread the terminal version

Four example apps ask whether Apple Terminal supports full colour. The `constraints` and `todo-list` apps read "465.1" as build 465. The `flex` and `gauge` apps try to parse all of "465.1" as a whole number, fail, and fall back to 0. A terminal that supports full colour is then treated as one that does not.

- **Evidence:** [`examples/apps/flex/src/main.rs:610`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/examples/apps/flex/src/main.rs#L610) and [`examples/apps/gauge/src/main.rs:241`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/examples/apps/gauge/src/main.rs#L241), reported by `silent-fallback`. The `constraints` app has tests that expect "465.1" to work, near [`examples/apps/constraints/src/main.rs:474`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/examples/apps/constraints/src/main.rs#L474).
- **Fix:** copy the tested `supports_true_color()` into both apps.
- **Why you might leave it:** these are demos, and each stays readable on its own. That is a reason to keep four copies, not to keep two wrong ones.

## Types and state

### 3. Integer wraparound: a large `Min` turns negative

`Constraint::Min` takes a `u16`, up to 65,535. The layout code casts it to `i16`, which stops at 32,767. `Min(40_000)` becomes a minimum of -25,536, which is no minimum at all. In 100 columns, `[Length(10), Min(40_000)]` should give all the space to `Min`, because `Min` outranks `Length`. By my reading, `Length` keeps its 10 columns.

- **Evidence:** [`ratatui-core/src/layout/layout.rs:1016`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ratatui-core/src/layout/layout.rs#L1016). The same file avoids this exact mistake for spacing, and says why in a comment at [`ratatui-core/src/layout/layout.rs:907`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ratatui-core/src/layout/layout.rs#L907). `Max` and `Length` pass the `u16` through safely. Tests cover `Length(u16::MAX)` at [`ratatui-core/src/layout/layout.rs:2521`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ratatui-core/src/layout/layout.rs#L2521), but I found none for a `Min` that large. Found by reading.
- **Fix:** convert with `i16::try_from(min).unwrap_or(i16::MAX)`, or let `has_min_size()` take an `f64`. It is also called with a negative spacing, so it cannot simply take a `u16`.
- **Why you might leave it:** no terminal is 32,768 columns wide. But `Min(u16::MAX)` is a natural way to write "as much as possible".

### 4. Mixed coordinate systems: the top legend moves for no reason

A chart with its legend at `Top` moves the legend down one row if it would cover the y axis title. The check compares a column on the screen with a column inside the chart. The further right the chart sits, the more often the check is wrong. A 50-column chart that starts at column 50, with a 10-column legend and no title, gets its legend one row too low.

$$\underbrace{50 + 0}_{\text{left edge + title width}} > \underbrace{\frac{50 - 10}{2} = 20}_{\text{legend offset inside the chart}}$$

The left side counts from the edge of the screen, and the right side from the edge of the chart. Both should count from the chart, giving 0 > 20, which is false. Then the legend stays put.

- **Evidence:** [`ratatui-widgets/src/chart.rs:236`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ratatui-widgets/src/chart.rs#L236) and the line after it. The two tests I found that use `LegendPosition::Top` start at column 0 and have no y labels, so they cannot see it. Found by reading. The rule only flagged the function's length.
- **Fix:** compare `y_title_width > x`. Add a test with the chart away from column 0.
- **Why you might leave it:** it is one row, and only for `Top`. A legend as tall as the graph would also spill one row below it.

## Failures

### 5. Opaque error: `TermwizBackend::new()` hides what went wrong

The function lists four ways to fail, but returns `Box<dyn Error>`. A caller cannot tell them apart without guessing types. The box is also not marked `Send + Sync`, so `?` does not work in a function that returns a `color_eyre` or `anyhow` result. Most of ratatui's own examples use `color_eyre`.

- **Evidence:** [`ratatui-termwiz/src/lib.rs:125`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ratatui-termwiz/src/lib.rs#L125), reported by `opaque-library-error`. The backend's drawing and cursor methods all return `io::Error`.
- **Fix:** return a concrete error, or at least `Box<dyn Error + Send + Sync>`. Check first that Termwiz's own error allows it. I did not compile this.
- **Why you might leave it:** it changes a public signature. Save it for the next breaking release.

## Responsibilities

### 6. God function: drawing a chart

`Chart`'s `render()` does too much. It has 157 lines and draws labels, axes, data, two titles and the legend. The code for the two titles is the same block twice, so a fix to one can miss the other. The project's own line-count lint is silenced here.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    R1["render: 157 lines"] --> L1["label helpers"]
    R1 --> C1["axes, data and legend, inline"]
    R1 --> TX1["x title block"]
    R1 --> TY1["y title block, same code"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    R2["render: a short list of steps"] --> L2["label helpers"]
    R2 --> A2["render_axes"]
    R2 --> D2["render_datasets"]
    R2 --> T2["render_title, called twice"]
    R2 --> G2["render_legend"]
  end
  current ~~~ suggested
```

- **Evidence:** [`ratatui-widgets/src/chart.rs:1055`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ratatui-widgets/src/chart.rs#L1055), reported by `long-function`. The title blocks start at lines 1154 and 1172.
- **Fix:** extract `render_title()` first. It is the part with a real cost. Then split out axes, data and legend if you are working here anyway.
- **Why you might leave it:** the steps run in order, and drawing order matters. The authors chose to silence the lint.

## Tests

### 7. Test that cannot fail: "do not render with empty area"

This test draws a scrollbar into an area with no width or no height. It then stops. The buffer is 10 by 10, so stray output would have somewhere to land, and nobody looks. It proves "does not panic", not "does not render".

- **Evidence:** [`ratatui-widgets/src/scrollbar.rs:1324`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ratatui-widgets/src/scrollbar.rs#L1324), reported by `weak-test-assertion`.
- **Fix:** add `assert_eq!(buffer, Buffer::empty(buffer.area))`.
- **Why you might leave it:** the code returns early for an empty area today, so the assertion would pass.

## Growth

### 8. Quadratic constraints: every spacer is compared with every other

For evenly spaced layouts, the code tells the solver that each pair of gaps is equal. Neighbours alone would say the same thing. `Fill` items are also compared in pairs.

$$\text{pairs} = \frac{g\,(g - 1)}{2}$$

Here $g$ is the number of gaps, one more than the number of items with `SpaceEvenly`. For 50 items, $g = 51$, so the solver gets 1,275 equalities where 50 would do. This comes from reading the code. I did not measure time.

- **Evidence:** [`ratatui-core/src/layout/layout.rs:1105`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ratatui-core/src/layout/layout.rs#L1105), and the same pattern at lines 1071, 1084, 1119 and 1195. Found by reading.
- **Fix:** benchmark a 50-item `SpaceEvenly` layout first. If it is slow, compare neighbours only, as the code already does at [`ratatui-core/src/layout/layout.rs:932`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ratatui-core/src/layout/layout.rs#L932).
- **Why you might leave it:** most layouts have a handful of items and results can be cached. These rules also have weights. When space is too tight to satisfy all of them, fewer rules could change the result.

## What is good

- **The core is independent.** `ratatui-core` reaches none of the four terminal libraries, directly or through another crate. A widget author can depend on it alone.
- **Shared rules are enforced.** The workspace forbids `unsafe` and turns on strict lints for all crates.
- **Edge cases are taken seriously.** Zero-size areas, 65,535-column titles and wide characters all have tests. Comments often say which bug a line prevents.
- **Crossterm's style table is a model.** [`ratatui-crossterm/src/attributes.rs:98`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ratatui-crossterm/src/attributes.rs#L98) keeps each style and its code in one list. Copy this shape when a backend needs work.

## Leave alone

| Finding | Count | Why |
| --- | --- | --- |
| Public items in programs | 48 | They are in example apps and `xtask`. Nothing can import them. |
| Dependency versions that differ | 45 | One cause for most: the Crossterm backend supports 0.28 and 0.29 on purpose. The rest are test-only links back to `ratatui`. |
| Tests without a check | 44 | They test "does not panic" or "compiles". Two check `is_err()`: one error type has a single value, and the other test checks the output next. |
| Long functions | 40 | One algorithm, one simple `match`, or a demo or test read top to bottom. Problems 1 and 4 sit in two of these, but length is not the cause. |
| Deep nesting | 8 | Loops over a grid of cells, or a `match` on keys. |
| Possible library panics | 6 | The conditions hold: lengths are checked first, or the value is a fixed symbol. |
| Import cycles, module hub | 3 | `canvas` defines the `Shape` trait and re-exports the shapes that use it. `xtask` has the same form. |
| Version fallback in `constraints` and `todo-list` | 2 | These are the two correct copies from problem 2. |
| Tests the tool misread | 3 | They do check something, through `should_panic`, `unwrap_err()` or `trybuild`. |
| Large `Backend` trait | 1 | Its 10 required methods all describe one terminal. |
| Global layout cache | 1 | A documented cache, one per thread. |
| Other single findings | 5 | A deprecated alias, a feature that swaps `Arc` for small devices, a benchmark re-export, two similar examples, and independent flags in a demo. |

## What was checked

The scan gave 211 advisory findings and no errors. I judged all of them: 5 to fix, 203 to keep, and 3 where the tool was wrong. The 5 make problems 2, 5, 6 and 7. Problems 1, 3, 4 and 8 came from reading.

| Theme | Findings |
| --- | --- |
| Structure | 52 |
| Responsibilities | 51 |
| Repeated code | 1 |
| Failures | 11 |
| Types and state | 2 |
| Tests | 48 |
| Guardrails and build | 46 |

- **Opened:** the library functions behind the findings, their helpers where needed, and the flagged tests. I read some long tests and benchmarks only in part. For the 48 public items I read only the declarations and checked that the packages have no library.
- **Clean:** `unsafe`, blocking calls in async code, and switched-off checks. The tool found nothing there.
- **Needs settings:** boundary rules do nothing by default. In a scratch copy I checked that widgets depend only on core, and that core reaches no terminal library. The only hits were two test-only dependencies of `ratatui-widgets`. A no-IO rule on core and widgets gave four more hits: an error message printed when the cursor cannot be restored, an unused debug helper, and two that only follow example widgets. None needs a fix.
- **Not checked:** call-path rules, lost results and request-history scans, which also need settings.
- **Incomplete scan:** the tool reported 62 places it could not resolve, mostly optional `serde` derives and macros. The findings stand, but a clean result is not proof. Allowing the macros left 36. Turning on `serde` did not help.
- **Limits:** the clone has one commit, so I could not see why copies differ. Nothing was built or run, and the diagrams were not rendered.
- **Also seen:** [`ARCHITECTURE.md:199`](https://github.com/ratatui/ratatui/blob/87dd4e3b853bd2edc622112243c00deae1f47590/ARCHITECTURE.md#L199) says all crates are versioned together. They are not: `ratatui` is 0.30.2 and `ratatui-core` is 0.1.2.
- **Before sending fixes:** `CONTRIBUTING.md` asks you to disclose AI use, review every line and keep pull requests small.

To repeat the run from the project's root folder:

```sh
deeplint-rs check --format ndjson > ../report.ndjson
```
