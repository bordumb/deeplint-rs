---
description: Say that only one part of the code may do something, such as write files or call a function.
rules: restricted-use
---

# Only this part of the code may do that

Name an operation, who may use it, and why. deeplint-rs reports every other use, however it is spelled:

```toml
[[restricted_uses]]
name = "file access"
uses = ["std::fs"]
only_in = ["my_app::storage"]
reason = "Files go through the storage layer"
exceptions = [{ in = "my_app::hooks", reason = "git needs a real file on disk" }]

[[restricted_uses]]
name = "command line uses the SDK"
uses = ["my_core", "my_storage"]
modules = ["my_cli"]          # look only here
reason = "Go through my_sdk"
```

- `uses` takes a crate, module, type, function or trait method. Write `.sign_with_rng` for a method with that name on any type.
- Set `only_in` (who may), `modules` (where to look), or both.
- `name` and `reason` are required. The reason is shown with every finding.
- `only_in`, `modules` and `exceptions` take crates, modules, types or functions. Messages name the owners but not the exceptions.
- Tests, and the module that defines an operation, may always use it.
- Another module can re-export a restricted item on purpose. If that module is one of the owners, or outside `modules`, using the item through it is allowed.

If a method is not reported, its type was probably not written nearby. Add a dot entry for it.

`std::fs` does not cover the methods of `Path` that look at the disk. If those matter, add `.exists`, `.is_file`, `.is_dir`, `.metadata`, `.canonicalize` and `.read_dir`.
