---
name: triage-findings
description: Use when a deeplint-rs report has advisory findings that need judgment, when deciding which deeplint-rs findings are worth fixing, or when a scan returns too many findings to act on.
---

# Triage deeplint-rs findings

The CLI supplies evidence; you supply judgment. A finding is a question about the code, not a defect. Most findings in healthy code should be kept.

Triage is read-only. Do not edit the target repository. Run experiments in a scratch copy. For each claim, say whether you reproduced it naturally, forced it with a simulated failure, or only read the code.

## Verdicts

| Verdict | Requires |
| --- | --- |
| `fix` | A concrete cost today: wrong or missing behavior, a misleading contract, a test that cannot fail, or copies that have diverged or must change together. "Cleaner" is not a cost. |
| `keep` | A reason specific to this code, not to the rule. |
| `linter-gap` | The finding's factual claim is false, such as "no assertion" on a test that asserts through a helper. Name what the detector could not see. If the fact is true but the advice does not fit, use `keep`. |
| `unsure` | What you would need to know to decide. |

You may give `fix`, `keep` or `linter-gap` only to code you opened. Code you did not open is `unsure`, with the reason `not read`.

Decide whether there is a cost before you consider the remedy. A fix that is awkward, small or low priority is still a `fix`; put the difficulty in the case against. For fallbacks and defaults, compare what each omitted case gets with what sibling implementations give it.

For duplicated code, name the shared rule that would force the copies to change together, or show that they diverged. If neither is possible, use `keep`. If the answer depends on history that a shallow clone lacks, use `unsure`.

## Steps

1. Confirm which rules or paths are in scope; the default is every finding. From the Cargo workspace root, save `deeplint-rs check --format ndjson` outside the repository. A finding's ID is its line number in that file.
2. Findings come best first. The last line may say how many more the optional rules found; those rarely need a fix. Add `--all` to include them when the user wants a full review, or when tests or module structure are in scope. Length, nesting, `unwrap` and `unsafe` are left to Clippy: `deeplint-rs skills configure-rules/clippy` lists the lints.
3. Read the summary and diagnostics. Exit 2 or `status: partial` means some code was not analyzed: findings remain valid, but absence proves nothing. Code behind optional features is not scanned by default: if the project has important ones, scan again with `--feature NAME` and say which features each count covers.
4. Read the target's contributor and AI-use policies. Report any limit on acting on the results.
5. Group findings by rule and shared cause. Run `deeplint-rs explain RULE` for each rule present.
6. Open each site, plus the callers, helpers or tests its question depends on. One reason may cover a group only if you checked that it holds for every member. If one rule has too many findings to open, read the ones in the most used code first, mark the rest `unsure` with `not read`, and give both counts.
7. Write a ledger beside the report, one line per verdict and reason: `{"ids":[12,15],"verdict":"keep","reason":"..."}`.
8. For every `fix`, write the strongest case for leaving the code alone. If it shows there is no cost, change the verdict.
9. Check that the ledger covers every finding in scope exactly once. This must print nothing (narrow the `select` to match a smaller scope):

   ```sh
   diff <(jq -r 'select(.type=="finding")|input_line_number' report.ndjson | sort) <(jq -r '.ids[]' ledger.ndjson | sort)
   ```

## Report

1. Finding counts per verdict, taken from the ledger, and its path.
2. Fixes, most valuable first: `path:line`, the cost, the smallest change, the case against, and whether you tested it.
3. Unsure items and what would settle them.
4. Linter gaps, one entry per cause with its finding count.
5. Keeps, summarized by shared reason.
6. Limits: diagnostics, unanalyzed targets or features, and contribution policy.
7. Beyond the findings: problems you noticed while reading that no finding claims. If a flagged line is sound but sits in faulty code, `keep` the finding and describe the fault here. Do not count these as `fix`.

## Offer a written report

Give the results above in your answer. Then ask the user whether they also want a detailed written report. Only if they say yes, follow `deeplint-rs skills write-report`. Never write one unasked.

## Example

`function-similarity` flags two pairs:

- `parse_v1_header` and `parse_v2_header`: `keep`. Each follows a frozen wire format, so a change to one must not reach the other.
- `retry_upload` and `retry_download`: `fix`. The backoff cap was raised in only one of them. Case against: the two may need different limits later, but a parameter covers that.
