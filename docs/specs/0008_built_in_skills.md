# Spec 0008 — Built-in skills

An agent that has only the installed program must be able to learn how to use it. `build.rs` includes every file under `skills/`, so adding a guide needs no code.

## Acceptance criteria

Exercise the installed binary in an empty directory.

| Command | Expected result |
| --- | --- |
| `skills` | Lists every file under `skills/` as the command that prints it, with its description. |
| `skills NAME` | Prints the page without its header. A skill's main page also lists its other pages. `NAME.md` works too. |
| `skills` with an unknown name | Exit 2, with the list on standard error. |
| `explain` | Lists every rule with its default severity and an example. |
| `explain RULE` | Ends with the page for its settings, when a page names the rule under `rules`. |
| `--help` | Describes every command and says where to start. |
| `check` with an invalid `deeplint.toml` | The message names `deeplint-rs skills configure-rules`. |

The test suite also fails when a page has no description, a link between pages is broken, an example in a page does not load, or a table that `deeplint.toml` accepts has no example.

Hidden files are left out. Included files must be UTF-8 text.
