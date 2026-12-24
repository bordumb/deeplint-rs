---
description: The report's outline, which theme each rule belongs to, and when to use a diagram or a formula.
---

# Report template

Copy the outline. Keep the order, and drop every theme that has nothing to say. A small run may need one theme and no diagram.

```markdown
# Architecture report: PROJECT

COMMIT · DATE · deeplint-rs VERSION · settings used

## The short version

Two to four sentences. The main strength, the main problem, and what to do first.

| Fix first | Problem | Where | Size |
| --- | --- | --- | --- |
| 1 | Name. One plain sentence. | `file:line` | Small |

Size is the effort. Small is a few lines, even in several files. Medium changes one module. Large changes how modules or crates work together.

## Scorecard

| Theme | Verdict | Why |
| --- | --- | --- |
| Responsibilities | Needs work | One sentence. |

Verdicts: Strong, Fine, Needs work, At risk, Not checked.

## THEME

### 1. Technical name: what it is, with its name

Plain English, two to four short sentences: what the code does, with numbers, and who pays for it.

DIAGRAM, "Current" above "Suggested", or FORMULA. Only if it makes the point faster than the words

- **Evidence:** `file:line`, and how you know. Say "found by reading" if no rule reported it.
- **Fix:** the pieces to split, move or change.
- **Why you might leave it:** the best argument against the fix.

## What is good

## Leave alone

| Finding | Count | Why |

## What was checked

Findings per theme, what you opened and what you only counted, themes that were clean, themes that were not checked, code that was not analyzed, whether you ran the code or rendered the diagrams, and the commands to repeat the run.
```

Put the theme with the most important problem first. Then number the problems 1, 2, 3 from top to bottom, so people can say "number 4".

"Fix first" shows at most five, the most urgent on top. It uses the same numbers, so they may be out of order there.

## Themes and their rules

| Theme | The question it answers | Rules |
| --- | --- | --- |
| Correct results | Does it do what it promises, in the code and in the documentation? | No rule. Only for problems found by reading. |
| Boundaries and IO | Does each part stay in its place? | `sans-io-boundary`, `restricted-use`, `forbidden-crate-dependency`, `forbidden-transitive-crate-dependency`, `forbidden-module-use`, `facade-boundary-bypass`, `boundary-type-leakage`, `forbidden-call-path` |
| Structure | Can one part change without the rest? | `module-use-cycle`, `module-coupling-hub`, `overbroad-pub-visibility`, `wildcard-reexport` |
| Responsibilities | Does each piece do one job? | `long-function`, `deep-nesting`, `kitchen-sink-trait`, `pass-through-wrapper` |
| Repeated code | Is each decision made in one place? | `function-similarity`, `micro-helper-duplication` |
| Failures | Do errors reach someone who can act? | `library-panic-surface`, `silent-fallback`, `opaque-library-error`, `error-string-erasure`, `discarded-effect-result`, `committed-outcome-erasure` |
| Types and state | Can the code hold a state that makes no sense? | `boolean-state-machine`, `stringly-lifecycle`, `invariant-bypass-pub-fields`, `wildcard-internal-enum-match`, `ambient-global-state` |
| Safety and concurrency | Is the dangerous code explained and contained? | `unsafe-outside-allowed-modules`, `blocking-in-async` |
| Growth | Does it stay fast as data grows? | `hot-path-collection-scan`, `request-history-scan-path` |
| Tests | Would a test fail if the code broke? | `weak-test-assertion`, `test-isolation-hazard` |
| Guardrails and build | Are the project's own checks switched on? | `disabled-guardrail`, `workspace-dependency-drift`, `non-additive-feature` |

## When a diagram helps

Draw one when the problem is about how parts connect: a dependency, a cycle, hidden IO, or an object or function to split.

**Every diagram compares two pictures: "Current" on top and "Suggested" below it.** One picture alone shows a mess without a way out, or a goal without a reason. If you cannot draw what you suggest, leave the diagram out. The same goes for a bug whose fix changes no box or arrow.

Use Mermaid. Copy this shape and change only the boxes and arrows:

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    A1["sync_orders: 412 lines"] --> B1["Shop API"]
    A1 --> C1["Database"]
    A1 --> D1["Email"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    A2["sync_orders"] --> B2["fetch"] --> E2["Shop API"]
    A2 --> C2["compare, no IO"]
    A2 --> D2["save"] --> F2["Database"]
    A2 --> G2["notify"] --> H2["Email"]
  end
  current ~~~ suggested
```

- Keep `flowchart TB` and the last line. They put "Current" above "Suggested".
- Keep `direction LR` in both parts. No arrow may go from one part to the other, or the layout breaks.
- Use the same names for the same things in both parts, so the reader can spot what changed. IDs must differ: `A1` above, `A2` below.
- Use at most about 8 boxes in each part. Draw groups instead of every module, and say so under the diagram.
- Draw links that should go as dotted, with a label: `git1 -. "two constants" .-> rad1`.
- Nothing may vanish without a word. If a box is gone from "Suggested", the text says why.
- Draw only what the fix would really achieve. If a problem remains after it, show it in "Suggested" and say so.
- Quote every label.

## When a formula helps

Use LaTeX in `$$` when a number needs a definition to be believed. Say in words what each symbol means and what the result tells the reader. Compute it from the report's `structure` record; never estimate it.

- **Instability** of a module, from 0 (others lean on it, so it is costly to change) to 1 (nothing leans on it):

  $$I = \frac{\text{fan out}}{\text{fan in} + \text{fan out}}$$

- **Reach of a change**, the share of modules that depend on an average module, directly or not. $R(m)$ is the set of modules that $m$ depends on, including itself, and $N$ is the number of modules:

  $$\text{reach} = \frac{1}{N^2} \sum_{m} \lvert R(m) \rvert$$

- **Growth** of a scan, such as $O(n \cdot m)$ for $n$ requests over $m$ records. Say whether it was measured or read from the code.
