# Working in deeplint-rs

Start with [the acceptance criteria](docs/specs/0001_initial_spec.md#acceptance-criteria). Keep code, diagnostics, documentation and tests in English. A public contract change updates its specification and installed-binary fixtures in the same change.

## Architecture

- Parse CLI arguments, TOML, Cargo metadata and Rust syntax at their boundaries. Domain analysis consumes typed facts, never unchecked JSON or token streams.
- Keep source locations, Cargo package identity, crate target identity and module identity distinct. Paths use workspace-relative display form only at the reporting boundary.
- Preserve partial success: a failed file contributes a diagnostic while readable files still contribute findings. Unknown macro or `cfg` evidence is unavailable, not proof of absence.
- Keep Cargo and filesystem I/O in adapters. Graphs, similarity scoring, rule evaluation and output ordering are deterministic functions of immutable facts.
- Give each rule one registry entry for its default severity, explanation and detector. Its place in the registry is its place in a report. Do not add a rule that Clippy or the compiler covers; see [spec 0009](docs/specs/0009_signal_over_volume.md). Configuration, `explain` and reporting use the same registry.
- A rule advises a review. Its evidence must identify both sides of a claimed relationship and a credible reason to retain the original design. Do not claim equivalence, safety or dead code from syntax similarity.

## Using the tool

- Run `deeplint-rs check --format ndjson` from the Cargo workspace root. Set `--target`, `--feature` and `--no-default-features` to the build context you mean to review; one scan represents only that context. Use `deeplint-rs explain RULE` before acting on an unfamiliar finding.
- Read the final summary and diagnostics first. Exit 2 or `status: partial` means some requested evidence was unavailable; keep valid findings, but do not treat a missing finding as proof that the pattern is absent. Exit 1 means a complete scan found an error-severity policy violation.
- Findings come in order of usefulness, errors first. `--all` adds the optional rules. Inspect the reported sites and callers before changing code. A similarity score does not establish equivalent behavior, and a long replay or integration test may be intentional.
- Compare saved NDJSON reports from pinned revisions with `deeplint-rs compare BASE CANDIDATE`. Match target, features, selected packages and target kinds; the command rejects incompatible or partial reports. Use `--move OLD=NEW` for a reviewed symbol move. Split production and test counts.
- Add project-specific policies in `deeplint.toml` when the project can name a post-commit outcome or a full-history scanner. These rules rely on that configuration and report source paths, not proof of commit order or measured latency. Benchmark history work and test partial-result behavior at the caller boundary before deciding on a fix. To configure a repository, follow [the configure-rules skill](skills/configure-rules/SKILL.md). If the owner has not said which rules they want, start with [suggest-design-rules](skills/suggest-design-rules/SKILL.md).

## Maintenance

- Prefer narrow, behavior-bearing modules to forwarding layers. Give decisions one owner while preserving independent verification where it is required.
- Model valid states with enums and private constructors. Preserve structured causes and partial outcomes until the presentation boundary.
- Keep transaction boundaries and post-commit failures visible to callers. Never turn an uncertain outcome into an implied rollback.
- Before changing a hot path, measure work against input or history size. Include startup and publication costs when a change shifts work there.
- Add a small positive case and a plausible counterexample for each rule. Test source position, evidence, message and severity overrides. Run the installed binary on disposable Cargo workspaces for CLI contracts.

## Skills

Everything under `skills/` is built into the program and shown by `deeplint-rs skills`. To add a guide, add a file; no code changes.

- Start every Markdown file with a `description` that says when to read it. A folder's main page is `SKILL.md`; put details in other files beside it.
- Add `rules: rule-a, rule-b` to a page that explains how to set up those rules, and `explain` will point to it.
- Give every `deeplint.toml` table an example. Tests load the examples and check links.
- Write for an agent that has only the program. Notes about building deeplint-rs belong in `docs/`.

## Verification

Run `cargo test`, `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, and a release build for changes to code. Report the commands run and any gaps. Keep tests independently runnable and use fixtures for shared setup.
