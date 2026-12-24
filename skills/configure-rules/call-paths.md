---
description: Forbid one function from reaching another, and keep important results and failures from getting lost.
rules: forbidden-call-path, discarded-effect-result, committed-outcome-erasure, hot-path-collection-scan, request-history-scan-path
---

# Calls and results that matter

These rules start as advice. To make a normal check fail, raise the ones you use:

```toml
[rules]
"forbidden-call-path" = "error"
"discarded-effect-result" = "error"
"committed-outcome-erasure" = "error"
"hot-path-collection-scan" = "error"
"request-history-scan-path" = "error"
```

Each setting names functions by full path. A name that does not exist is reported, so a rename cannot switch a rule off.

## One function must not reach another

Direct blocking calls in async code are found without settings. Name the helpers that hide them:

```toml
[[call_path_policies]]
name = "Async handlers must not reach blocking disk helpers"
from = ["my_app::api::handle_request"]
to = ["my_app::storage::load_from_disk"]
reason = "blocking IO stalls the async runtime"
```

## A result must not be dropped

Reports `let _ = commit()`, `_ = commit()`, `drop(commit())` and `commit().ok()`:

```toml
[[effect_result_policies]]
name = "Do not drop commit results"
callees = ["my_app::storage::commit"]
```

It does not see a method call such as `store.commit()`, a named variable that is never read (`let _result = ..`), or a branch that ignores the error (`if let Ok(..)`). The compiler warns about a plain `commit();`.

## A failure after the commit must still carry the receipt

Reports an error branch on one of the `outcome_fields` that does not return any of the `receipt_fields`:

```toml
[[outcome_policies]]
name = "Keep the receipt when publishing fails"
functions = ["my_app::transport::encode_reply"]
outcome_fields = ["export"]
receipt_fields = ["receipt"]
```

## A request must not walk the whole history

`hot_path_policies` reports a function that loops over one of its own parameters. `history_path_policies` reports a request that reaches a function known to read everything:

```toml
[[hot_path_policies]]
name = "Authorization must not rescan the log"
functions = ["my_app::state::authorize"]
collections = ["history"]

[[history_path_policies]]
name = "Authorization must not load the whole log"
requests = ["my_app::api::authorize"]
scanners = ["my_app::state::load_all_records"]
```

These show that the path exists, not that it is slow. Measure before you change it.
