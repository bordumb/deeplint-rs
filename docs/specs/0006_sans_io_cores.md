# Spec 0006 — Sans-IO cores

A sans-IO core takes data, time and randomness as input and returns effects for its caller to perform. A project names its core modules in `[[sans_io_policies]]`, and `sans-io-boundary` reports where they do IO themselves.

## Acceptance criteria

Exercise the installed binary against disposable workspaces.

| Scenario | Expected result |
| --- | --- |
| A core function, field, trait or static uses files, sockets, processes, threads, environment variables, standard streams, the clock or a global random generator: by import, inline path, alias, glob, closure, function name, macro argument, or a method on an IO handle. | `shape: "direct"`, once per operation and owner, with `io_kind` and `operation`. |
| A core function calls code outside the core that does one of these, through any number of helpers and across workspace crates. | `shape: "hidden"`, with the shortest `call_path` and its `call_sites`. |
| The path goes through a trait declared in the workspace, for example `self.storage.contains(id)` with `S: ReadStorage`. | `shape: "trait"`, once per trait method, naming one implementation that does IO. |
| The core has an `async fn`, a required async trait method or an `async` block. | `shape: "async"`, unless `allow_async = true`. |
| The core uses plain data such as `SocketAddr`, `Duration` or an `Instant` it was given, a seeded generator, generic `Read` or `Write`, or its own module named `fs`. | No finding. |
| `forbidden` names a crate or item that is IO for this project. | One finding per module and entry, with every use listed. Calls that reach it from elsewhere are traced as above. |
| `allowed` names an operation, function, module or trait. | It is not reported and tracing does not enter it. |
| A configured module does not exist. | An `unknown-module` diagnostic and exit 2. A policy that checks nothing must not look like a pass. |
| `[[module_policies]]` forbids `std::net` or an external crate. | `forbidden-module-use` reports the import. `allowed` lists describe workspace modules only and do not affect other crates. |
| Modules import each other densely. | The scan finishes; one cycle is reported per component as before. |

## Rule

`sans-io-boundary` defaults to `error` and applies only to configured, non-test modules.

## Limits

Types are read from syntax: fields, parameters, simple locals, return types, trait bounds, `Deref` and supertraits. IO is missed behind closures stored in fields, associated types, macros that are not expressions, traits from other crates, external crates that are neither built in nor listed under `forbidden`, and two same-named methods on one type. A traced trait method shows that one implementation does IO, not that this program uses that implementation. `if` branches disabled by `cfg` inside a function body are still read.
