---
description: Which Clippy and compiler lints to turn on beside deeplint-rs, and which removed deeplint-rs rules they replace.
---

# Lints to leave to Clippy

deeplint-rs does not report what Clippy or the compiler can. Run both. These lints are off by default, so a project has to ask for them:

| To find | Lint | Notes |
| --- | --- | --- |
| Very long functions | `clippy::too_many_lines` | Replaces `long-function`. The limit is `too-many-lines-threshold` in `clippy.toml`, 100 by default. |
| Deep nesting | `clippy::excessive_nesting` | Replaces `deep-nesting`. Does nothing until `clippy.toml` sets `excessive-nesting-threshold`. |
| Panics on bad input | `clippy::unwrap_used`, `clippy::expect_used`, `clippy::panic`, `clippy::todo` | Replace `library-panic-surface`. `clippy::missing_panics_doc` asks for documentation instead. |
| Unexplained `unsafe` | `clippy::undocumented_unsafe_blocks`, `clippy::missing_safety_doc` | With `unsafe_code` below, these replace `unsafe-outside-allowed-modules`. |
| `unsafe` in the wrong place | `unsafe_code` (compiler) | Deny it, then allow it on the modules that need it. |
| `pub` items nobody outside can reach | `unreachable_pub` (compiler) | Replaces `overbroad-pub-visibility`. |
| `_ =>` that hides new enum variants | `clippy::wildcard_enum_match_arm` | Replaces `wildcard-internal-enum-match`. |
| Many true/false fields in one struct | `clippy::struct_excessive_bools` | Replaces `boolean-state-machine`. |
| Tests that accept any error | `clippy::assertions_on_result_states` | Misses an `assert!` with its own message. |
| Skipped tests without a reason | `clippy::ignore_without_reason` | |
| Misspelled feature names | `unexpected_cfgs` (compiler) | On by default. |

Turn on the few that fit the project, not all of them. In the root `Cargo.toml`:

```text
[workspace.lints.rust]
unsafe_code = "deny"

[workspace.lints.clippy]
undocumented_unsafe_blocks = "warn"
unwrap_used = "warn"
```

Every crate then needs `[lints] workspace = true`. deeplint-rs reports crates that lack it; see [switched-off-checks](switched-off-checks.md).

A `deeplint.toml` that still names a replaced rule makes the scan stop with exit 2. Remove the line. The settings `unsafe_allowed_modules`, `internal_modules`, `boolean_state_fields` and `wildcard_enum_max_variants` are gone too.
