# Spec 0008 — Built-in skills

An agent that has only the installed program must be able to learn how to use it. `build.rs` includes every file under `skills/`, so adding a guide needs no code.

## Acceptance criteria

Exercise the installed binary in an empty directory.

| Command | Expected result |
| --- | --- |
| `skills` | Lists every file under `skills/` as the command that prints it, with its description. |
| `skills NAME` | Prints the page without its header. A skill's main page also lists its other pages. `NAME.md` works too. |
| `skills` with an unknown name | Exit 2, with the list on standard error. |
| `explain` | Lists every rule with its default severity, or `optional`, and an example. |
| `explain RULE` | Ends with the page for its settings, when a page names the rule under `rules`. |
| `--help` | Describes every command and says where to start. |
| `check` with an invalid `deeplint.toml` | The message names `deeplint-rs skills configure-rules`. |

The test suite also fails when a page has no description, a link between pages is broken, an example in a page does not load, or a table that `deeplint.toml` accepts has no example.

The report template gives every rule exactly one theme, so a new rule fails the tests until it has one. `suggest-design-rules` tells the agent to test each rule, show the user what it prevents and misses, and write settings only for the rules the user approves.

`triage-findings` tells the agent to offer a written report and to write it only after the user agrees. Every Mermaid diagram in the skills and in `examples/` shows "Current" above "Suggested"; the tests check this.

Hidden files are left out. Included files must be UTF-8 text.
