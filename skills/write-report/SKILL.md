---
name: write-report
description: Use when the user has said yes to a written report on a deeplint-rs run, or asks for one. Never start it unasked.
---

# Write a report on a deeplint-rs run

The report is for a person who decides what to fix. They should understand the state of the code from the first screen, and be able to check every claim.

**Only write it when the user wants it.** If they have not said so, ask one question after you give your results: "Do you want a detailed written report?" Then stop until they answer.

## Steps

1. Triage first, with `deeplint-rs skills triage-findings`. A report without triage is a list of guesses. Take the counts from the triage ledger.
2. Save the evidence: `deeplint-rs check --format ndjson > report.ndjson`, outside the repository. Note the commit and the settings used.
3. Group what survived by cause, not by rule. One god object may explain a long function, deep nesting and a hub.
4. Choose the sections. Use [the template](template.md), printed by `deeplint-rs skills write-report/template`: it says which theme each rule belongs to. Leave out a theme that has no result, and say in "What was checked" that it was clean or not checked.
5. Write each problem in the style described below.
6. Add a diagram or a formula where the template says it helps. Most problems need neither. Every diagram shows "Current" above "Suggested".
7. Link each place to its line if the commit is public. It is when `git branch -r --contains HEAD` prints a branch and the repository itself is public. A link looks like `https://github.com/OWNER/REPO/blob/COMMIT/src/lib.rs#L42`. Otherwise write `src/lib.rs:42`.
8. Check it: open every `file:line`, recount every number, and check that each diagram has both parts, in that order. Render the diagrams if you can. If you cannot, say so in "What was checked".
9. Save it where the user wants it. If they name no file, use `deeplint-report.md`. Do not commit or publish it unless they ask.

## How to write a problem

Start with the technical name, so an expert gets it in two seconds. Then say it in plain English, so everyone else does too.

> **God function.** `sync_orders()` does too much. It has 412 lines and six levels of nesting. Split it into fetch, compare and save, and each part can be tested on its own.

> **Broken separation of concerns.** The `billing` module does five jobs: it parses requests, applies discounts, talks to the database, sends email and writes logs. A change to one can break the others.

- Use short sentences. One idea each. No "it should be noted that".
- Name the thing and give the number: "412 lines", not "very long".
- Say what goes wrong for whom. "This is bad practice" is not a cost.
- Say what to do in one or two sentences. Name the pieces to split out.
- Give the best reason to leave it alone. If that reason wins, move the problem to "Leave alone".
- Use a known term only if it fits. A long `match` with one simple arm per case is not a god function.

Common names: god object, god function, broken separation of concerns, leaky abstraction, cyclic dependency, hidden IO, swallowed error, crash on a recoverable error, primitive obsession, shotgun surgery, dead guardrail, test that cannot fail.

## Be honest

- Say what you read and what you only counted. A count of findings is not a count of problems.
- Problems you found while reading, that no rule reported, belong in the report. They are often the most important ones. Put each in the theme it fits, write "found by reading", and count them apart from the findings.
- Say whether you ran the code or only read it. Never write that something fails if you only expect it to.
- "No rule fired" does not mean a theme is clean. Say which of the two you know.
- Include what is good. It tells the reader what to protect.
- If the scan was `partial`, say what was not analyzed.
