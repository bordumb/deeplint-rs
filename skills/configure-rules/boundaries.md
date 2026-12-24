---
description: Keep crates, modules and public types apart, or force callers through a front door.
rules: forbidden-crate-dependency, forbidden-transitive-crate-dependency, forbidden-module-use, facade-boundary-bypass, boundary-type-leakage
---

# Boundaries between crates, modules and types

Prefer `allowed` lists on core crates and modules. A new dependency then has to be approved, while a `forbidden` list only stops what you thought of.

```toml
[[crate_policies]]
name = "Core depends only on types"
packages = ["my-core"]
allowed = ["my-types"]

[[transitive_crate_policies]]
name = "No HTTP or database client in core, not even indirectly"
packages = ["my-core"]
forbidden = ["reqwest", "sqlx"]
```

`crate_policies` reads what `Cargo.toml` declares, including external crates. `transitive_crate_policies` follows the whole dependency tree.

```toml
[[module_policies]]
name = "Domain depends only on domain and model"
modules = ["my_core::domain"]
allowed = ["my_core::domain", "my_core::model"]

[[module_policies]]
name = "Domain stays off the network"
modules = ["my_core::domain"]
forbidden = ["std::net", "tokio"]
```

- `allowed` compares modules of this workspace only, so you do not have to list external crates.
- `forbidden` also covers `std` and external crates.
- Both look at imports. To catch `std::fs::read(..)` written out in full, use [restricted-uses](restricted-uses.md).

```toml
[[facade_policies]]
name = "Callers go through the storage facade"
facade = "my_core::storage"

[[type_boundary_policies]]
name = "Keep HTTP and JSON types out of the domain API"
modules = ["my_app::domain"]
forbidden = ["reqwest", "serde_json", "my_app::transport"]
```

A facade policy reports imports from below the facade by code outside it. Set `internal_prefixes` to name only some of the inner modules.
