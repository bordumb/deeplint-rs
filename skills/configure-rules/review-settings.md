---
description: Fix a partial scan, choose build features, change limits, ignore files, and adopt deeplint-rs on an older codebase.
rules: ambient-global-state, module-coupling-hub, kitchen-sink-trait, function-similarity, micro-helper-duplication
---

# Limits, ignores and partial scans

## The scan is `partial` (exit 2)

Some code could not be analyzed. The findings are still valid, but a missing finding proves nothing, and `deeplint-rs compare` needs complete scans.

- **`macro-unavailable`:** a macro might define imports or items. Read the macro. If it hides nothing that matters, list it:

```toml
[review]
allowed_macros = ["bitflags", "delegate_iterator", "automod::dir"]
```

- **`cfg-unavailable`:** it is unclear whether some code is built. Say which build you mean:

```toml
[analysis]
target = "x86_64-unknown-linux-gnu"
features = ["full"]
default_features = true
```

  Some conditions have no setting: those set by a `build.rs`, and names such as `miri`, `panic` or `target_has_atomic`. A `cfg_attr` that adds a derive can also stay open. The scan then stays `partial`. That is a limit of the tool, not of your settings: list the affected files as not analyzed and go on.

## A CI check for a scan that stays `partial`

A partial scan always exits 2, so the exit status cannot tell a broken rule from code the scan could not read. Check the report instead, with `jq`:

```sh
deeplint-rs check --format ndjson > report.ndjson || true
jq -se 'any(.[]; .type == "summary") and all(.[]; .severity != "error"
  and (.type != "diagnostic" or (.code | endswith("-unavailable"))))' report.ndjson
```

It fails when a rule set to `error` is broken, when the scan did not finish, and when a setting names a module or function that is gone. Do not search for `"severity":"error"` alone: a renamed module would then switch its rule off unnoticed. It does not notice a package, external crate or `std` name that is wrong; test those by breaking the rule once.

## Severity and ignored files

Use `error`, `advisory` or `off` per rule. Optional rules are off: their findings rarely need a fix, so `check` only counts them. See them once with `deeplint-rs check --all`, or keep one on by setting it here. `deeplint-rs explain` shows which rules are optional.

Prefer ignoring one rule for some files to turning it off everywhere. A pattern may contain one `*`:

```toml
[rules]
"module-use-cycle" = "advisory"
"silent-fallback" = "error"

[per_file_ignores]
"libfoo-sys/src/*.rs" = ["wildcard-reexport"]
"src/generated/*.rs" = ["function-similarity"]
```

## Places where something is fine

```toml
[review]
ambient_allowed_modules = ["my_cli::bootstrap"]     # may read environment variables
```

## Limits and accepted duplicates

```toml
[review]
module_hub_fan_in = 6
module_hub_fan_out = 6
kitchen_sink_trait_methods = 12
independent_similarity_pairs = [["crate_a::parse_tag", "crate_b::parse_tag"]]
```

`independent_similarity_pairs` marks two similar functions that must stay separate.

## An older codebase with many findings

1. Keep the boundaries you define as errors.
2. Leave the rest as advice. Save a report from the main branch and one from the change with `deeplint-rs check --format ndjson`, then run `deeplint-rs compare base.ndjson change.ndjson` to see only what got worse.
3. Raise a limit only when the code is right as it is, not to make the list shorter.
