---
name: configure-rules
description: Use when setting up deeplint-rs for a project, writing or fixing a deeplint.toml, turning a design decision into a rule that fails the check, or when a scan ends as partial.
---

# Configure deeplint-rs for a project

Most rules work without settings and only advise. Settings let a project state its own design, such as "only storage may write files". Boundaries, restricted uses and sans-IO are errors, so breaking them fails the check. Rules about [calls and results](call-paths.md) are advice until you raise them.

Settings live in one optional file, `deeplint.toml`, next to the workspace's root `Cargo.toml`.

## Steps

1. Run `deeplint-rs check` without settings. If the last line says `partial`, read [review-settings](review-settings.md) first.
2. Find the design decisions the project already made: `AGENTS.md`, `ARCHITECTURE.md`, CI scripts that search the source, `clippy.toml`, `deny.toml`, and the crate layout. Ask the owner before you invent a rule. If nobody has said which rules they want, use `deeplint-rs skills suggest-design-rules` first.
3. Pick the matching setting from the table and copy its example.
4. Run `deeplint-rs check` again. Exit 2 with a message about the settings means a name or key is wrong.
5. Prove that each new rule works: add a violation in a scratch copy and check that it is reported. A rule that finds nothing may be watching the wrong name.
6. Look at real findings before you change code. If the project breaks its own rule in many places, ask the owner: narrow the rule, record exceptions with reasons, or plan the cleanup.

## Which setting

| The project wants | Setting | Page |
| --- | --- | --- |
| Crate A must not depend on crate B | `crate_policies`, `transitive_crate_policies` | [boundaries](boundaries.md) |
| Module A must not import module B, or only through a front door | `module_policies`, `facade_policies` | [boundaries](boundaries.md) |
| A public API must not expose another crate's types | `type_boundary_policies` | [boundaries](boundaries.md) |
| Only one part of the code may do something | `restricted_uses` | [restricted-uses](restricted-uses.md) |
| Core logic must not do IO, read the clock or wait | `sans_io_policies` | [sans-io](sans-io.md) |
| Function A must never end up calling function B | `call_path_policies` | [call-paths](call-paths.md) |
| A result, receipt or failure must not get lost | `effect_result_policies`, `outcome_policies` | [call-paths](call-paths.md) |
| Shared lints and bans must apply everywhere | none, it is built in | [switched-off-checks](switched-off-checks.md) |
| Limits on length, nesting, `unwrap` or `unsafe` | none here, use Clippy | [clippy](clippy.md) |
| Different limits, ignored files, build features, unknown macros | `review`, `per_file_ignores`, `rules`, `analysis` | [review-settings](review-settings.md) |

## Names

- Modules, types and functions use their full path from the crate, with underscores: `my_app::storage::Store::open`.
- A module name covers everything inside it. A crate's name covers the whole crate.
- `packages` takes Cargo package names as written in `Cargo.toml`, such as `my-app`.
