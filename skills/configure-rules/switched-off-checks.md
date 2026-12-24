---
description: Understand and settle findings about lints or bans that a crate has turned off.
rules: disabled-guardrail
---

# Checks that were switched off

`disabled-guardrail` needs no settings. It reports three ways a crate loses a check the workspace relies on:

- **`#![allow(...)]` at the top of a crate**, for a lint you deny or for Clippy's lists of banned items. Allow it on one function instead, or add `reason = "..."` (Rust 1.81 or later).
- **A crate without `[lints] workspace = true`**, so the workspace lints never apply to it. To leave a lint out on purpose, name it at the level you want under the crate's own `[lints]`.
- **A crate's own `clippy.toml` that lacks bans from the root file.** Clippy reads only the closest file. To drop a ban on purpose, name it in a comment and say why.

Before you restore a check, find out why it was turned off. Restoring it may bring back many Clippy errors at once, so do one crate at a time.
