# Spec 0007 — Restricted uses and disabled guardrails

Projects write scripts to say "only this module may do that" and to keep lint settings in step. Scripts that search text miss other spellings of the same operation. These two rules replace them.

## Acceptance criteria

Exercise the installed binary against disposable workspaces.

### `restricted-use`

Defaults to `error` and applies only to `[[restricted_uses]]`.

| Scenario | Expected result |
| --- | --- |
| Code outside the owners uses a restricted path through an import, alias, inline path, function name, type or re-export. | One finding per owner and entry, with every place under `uses`, and the configured `reason` in the message. |
| A restricted trait method or inherent method is called on a field, parameter or local whose type is written. | A finding that names the method. |
| An entry starts with a dot, such as `.sign_with_rng`. | Any method of that name is reported, whatever its type. |
| The use is in an `only_in` module, type or function, a test, an exception, the module that defines the item, or outside `modules`. | No finding. |
| The item arrives through a re-export of a module that the policy does not check, and that module does not contain the item. | No finding: that module is an approved facade. |
| A value whose type comes from a restricted module has a method called on it. | No finding unless the method itself is listed. |
| `reason` is blank, there is neither `only_in` nor `modules`, or an exception has no reason. | `invalid-policy` and exit 2. |
| A module, exception or workspace item in the policy does not exist. | `unknown-module` or `unknown-restricted-use`, and exit 2. |
| The crate is built only as a `cdylib` or `staticlib`. | It is scanned like any library. |

### `disabled-guardrail`

Defaults to `advisory` and needs no configuration.

| Shape | Reported when |
| --- | --- |
| `crate-allow` | The root of a library or binary has `#![allow(..)]` without a `reason` for a lint that is denied for the crate, for `warnings` when anything is denied, or for a Clippy ban list that is in use. One finding per file. |
| `lints-not-inherited` | The workspace denies lints, and the crate neither inherits them nor names them in its own `[lints]`. |
| `clippy-config` | The closest `clippy.toml` or `.clippy.toml` of a crate lacks a banned method, type or macro of the root file and does not mention it in a comment. |

Allows on single items, `cfg_attr` allows, tests, examples, benches, and lints that the workspace only warns about are not reported.

## Limits

Types are read from syntax, so a method on a value of unknown type needs a dot entry. A dot entry also matches unrelated methods of the same name. Lint levels from the command line, `RUSTFLAGS` or `.cargo/config.toml` are not visible.
