# deeplint-rs

deeplint-rs helps you and your AI agent find Rust code that works but will be hard to change, reuse or trust later.

The compiler checks that code is valid, and Clippy mostly checks it one piece at a time. deeplint-rs looks at how the pieces fit together: which parts depend on each other, whether the same logic was written twice, whether errors are being hidden, and whether tests check anything. AI agents make this more important, because they can write code that compiles and passes its tests while rebuilding a function you already have or turning bad input into a zero.

It works in two parts. The **linter** reads your code and gives the same findings every time, each with a location and the evidence behind it. It uses no AI. The **skills** are instructions for your agent, covering what a linter cannot decide: whether a finding is worth fixing here, and which design rules your project should have. They are built into the program, so your agent can read them offline. Use deeplint-rs alongside Clippy, not instead of it: it leaves out what Clippy already finds.

## How to use it

Paste this to your coding agent, from your project's folder:

```text
Use deeplint-rs to review this Rust project.

1. If it is missing, install it: cargo install --git https://github.com/bordumb/deeplint-rs
2. Run `deeplint-rs skills triage-findings`, and follow what it says.
3. Run `deeplint-rs check`, and `deeplint-rs explain RULE` for any rule you don't know.
4. Tell me what is worth fixing and why, and what you would leave alone.
   Don't change any code yet.
5. Then ask me whether I want a detailed written report. Don't write one unless I say yes.
```

To have your agent check its own work, add this to your `AGENTS.md` or `CLAUDE.md`:

```text
Before finishing a Rust change:
- Run `deeplint-rs similar --base main`. If an existing function already does the job, use it.
- Run `deeplint-rs check` and look at the findings in the code you changed.
Findings are questions, not orders. If the code is right as it is, say why and leave it.
```

### Get a written report

Your agent asks at the end of a review whether you want one. If you say yes, it writes a report with the main problems in plain English, diagrams where they help, and what to fix first. [See an example](examples/ripgrep.md) about ripgrep, or browse [reports on 12 other projects](examples/). They were made with an earlier version, which reported more.

## How it helps

| Problem | What deeplint-rs looks for | Why it matters |
| --- | --- | --- |
| **Repeated code** | Functions that closely match another one, and existing functions a change may have rebuilt | A fix made in one copy is easily missed in the other |
| **Hidden errors** | Bad input that becomes a default value or is silently dropped, and errors reduced to text | Wrong data looks real, and callers cannot respond |
| **Tangled structure** * | Modules that depend on each other in a loop, or that everything depends on | A small change spreads further than it should |
| **Broken boundaries** | Dependencies you have ruled out, such as business logic importing the database layer | The design you chose stays in place as the code grows |
| **IO inside core logic** | Files, network, clock or database use in modules you want free of it (sans-IO), even through helpers and traits | Logic without IO is easy to test, reuse and run anywhere |
| **Shortcuts around your design** | Code that does something only another part of the project should do, such as writing files outside the storage layer | Working code can still break the design, and tests don't notice |
| **Checks that were switched off** | A crate that quietly turns off a lint or ban the rest of the project relies on | The rule still looks active but no longer protects that code |
| **Types that allow mistakes** | Status kept as text beside optional fields, or public fields that skip a type's own checks | Combinations that should be impossible can happen |
| **Weak tests** * | Tests with no checks, or checks that compare a value with itself | A passing test may prove nothing |

\* Optional: these findings rarely need a fix in well-kept code, so they are only counted. Show them with `deeplint-rs check --all`.

For example, this compiles and looks harmless:

```rust
let price = text.parse().unwrap_or(0.0);
```

If the text is damaged, the price becomes zero, and nothing later can tell that from a real zero. deeplint-rs points to the line and asks whether that was intended.

### Good to know

- **The best findings come first.** Read from the top, and stop when they no longer help.
- **Findings are advice by default.** Only boundaries you define yourself count as errors and fail the check. To find rules worth having, tell your agent: "Run `deeplint-rs skills suggest-design-rules` and follow it." It suggests a few, tests them, and turns on only the ones you approve. If you already know your rules, [set them up yourself](skills/configure-rules/SKILL.md).
- **It can be wrong.** It reads code without running it, so some findings will not apply and some problems will be missed.
- **It does not change your code.** Your agent proposes, and you decide.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT), at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this project by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
