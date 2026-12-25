---
name: suggest-design-rules
description: Use when the user wants design rules for a Rust project but has not said which ones, such as "set up deeplint-rs here", "what should we enforce?" or "protect our architecture".
---

# Suggest design rules for a project

Find three to five design decisions worth protecting, show that the check can enforce each one, and let the user approve them one by one. You suggest; the user decides. **Do not add `deeplint.toml` to the project before they answer.** Work in a scratch copy and delete it afterwards.

## 1. Collect candidates

Look for decisions the project has already made:

- **Written down:** `ARCHITECTURE.md`, `AGENTS.md`, `CONTRIBUTING.md`, crate READMEs, `//!` module docs, and comments with "must", "never", "only" or "instead of".
- **Learned the hard way:** changelog entries, security advisories, and comments that explain a past bug.
- **Checked by hand:** CI scripts that search the source, `deny.toml`, `clippy.toml`.
- **Visible in the code:** one module does all of something, such as every write to disk. This alone is a habit, not a decision.

## 2. Keep only rules that earn their place

Drop a candidate unless every answer is yes:

1. **Could someone break it by accident?** Describe a likely change that compiles, passes the tests and breaks it.
2. **Would it hurt?** Name the harm: a security hole, a lost result, a crate that no longer builds where it must. "Less clean" is not harm.
3. **Is nothing else stopping it?** Drop it if the compiler, Clippy, `cargo deny` or an existing CI job already would.
4. **Can deeplint-rs see it?** `deeplint-rs skills configure-rules` lists the settings and how to write them.

Two good rules beat five weak ones. If fewer than three survive, suggest fewer and say so.

**A written rule that the code breaks today is your best find.** Do not drop it, weaken it, or hide the breaks in an exception list. Show the places and ask which is wrong, the code or the document.

## 3. Prove each rule

In the scratch copy, for each rule:

1. Run it on the code as it is. Open every place it reports.
2. Add the likely mistake from step 2 and confirm that the rule reports it. This is the only way to notice a misspelled package, crate or `std` name: those give no warning.
3. Try the mistake in a second place, preferably one that the scan lists as `cfg-unavailable` or `macro-unavailable`. If the rule misses it, that is a blind spot to report.
4. If the code can reach the same thing under another name, such as a renamed dependency or a crate that re-exports it, try that too. If the rule misses it, add the other name to the rule.

If the last line of the scan says `partial`, the exit status is always 2 and cannot fail a build. `deeplint-rs skills configure-rules/review-settings` has a CI check that works anyway.

## 4. Ask for approval

Put the strongest rule first. Use this shape for each:

> **1. Only the storage module writes files**
> - **Prevents:** a handler that writes straight to disk and skips the lock, which can corrupt the index
> - **Source:** written, `ARCHITECTURE.md:42`
> - **Today:** 1 place breaks it, `src/export.rs:88`. Is that a bug or an exception?
> - **Misses:** writes inside the `store!` macro
> - **Approve?** Yes. It caused the 2.3 data loss

- **Source** is `written`, with the place, or `my guess from the code`. Never present a habit as a decision.
- **Today** is "nothing breaks it", or the places. List every exception you had to add, with its reason.
- **Misses** is what you saw it miss in step 3, or "nothing I tried".
- **Approve?** is your honest advice. Say no if you have doubts.

After the rules, name the strongest candidate you dropped and why. Then ask which ones to turn on, and stop.

## 5. After they answer

Write only the approved rules to `deeplint.toml`, next to the root `Cargo.toml`, each with a comment that says where it comes from. Run the check once more, and offer to add it to CI.
