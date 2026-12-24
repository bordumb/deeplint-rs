---
description: Keep core logic free of files, network, clock, randomness and async, even through helpers and traits.
rules: sans-io-boundary
---

# Core logic without IO (sans-IO)

Name the modules that should do no IO. deeplint-rs reports the IO they do directly, the IO they reach through helpers, methods and traits, and any async code:

```toml
[[sans_io_policies]]
modules = ["my_app::protocol"]
```

Files, sockets, processes, threads, the clock, environment variables, console output and global randomness are recognized without setup. Three optional settings adjust it:

```toml
[[sans_io_policies]]
modules = ["my_app::protocol"]
forbidden = ["sqlite", "git2::Repository"]  # also treat these as IO
allowed = ["my_app::storage::ReadStorage"]  # accept this trait, function, module or operation
allow_async = true
```

- List your database, git or message-channel crates under `forbidden`. Name one type, such as `git2::Repository`, when the rest of the crate is plain data.
- If the core is not sans-IO yet, start with the modules that already are, so they stay that way, then add more. Use `deeplint-rs compare` to track the rest.
- If injecting a trait is the intended design, put the trait under `allowed`. A strict core returns "look this up" and gets the answer later. Ask the owner which one they mean before you change code.
- If the core can be a crate of its own, `#![no_std]` gives a stronger guarantee for direct use of `std`.
