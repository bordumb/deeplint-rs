# Architecture report: Heartwood

Commit `ca61c1ab` · 24 December 2026 · deeplint-rs 0.1.0 · [settings used](heartwood.toml): one extra rule, "`radicle-protocol` should do no IO"

## The short version

Heartwood has a good core idea: the protocol decides what to do, and other code does it. Networking and time already work that way. **Storage does not.** The protocol talks straight to SQLite and Git, and one object, `Service`, holds it all together.

Start with number 7. It is the smallest fix, and it stops one failed database write from taking down the node's main thread.

| Fix first | Problem | Where | Size |
| --- | --- | --- | --- |
| [7](#7-crash-on-a-recoverable-error-one-failed-write-stops-the-service) | **Crash on a recoverable error.** A command that cannot save a policy panics instead of returning an error. | `service.rs:917` and 4 more | Small |
| [4](#4-god-function-handle_announcement-does-three-jobs) | **God function.** `handle_announcement()` is three functions in one. | `service.rs:1543` | Small |
| [6](#6-god-function-fetchstaterun-hides-its-most-important-step) | **God function.** The check that decides which references to trust is buried in 344 lines. | `state.rs:556` | Small |
| [2](#2-cyclic-dependency-42-modules-that-only-work-together) | **Cyclic dependency.** 42 modules form one knot. Cutting 6 links shrinks it to 16. | `radicle` crate | Medium |
| [1](#1-hidden-io-the-protocol-reads-the-database-itself) | **Hidden IO.** The protocol reads the database itself. | `radicle-protocol` | Large |

Size: Small is one function or a few lines. Medium is one module or many small edits. Large crosses crates.

## Scorecard

| Theme | Verdict | Why |
| --- | --- | --- |
| Boundaries and IO | Needs work | Network and time are kept out of the protocol. The database and Git are not. |
| Structure | Needs work | The crates are split well. Inside `radicle`, 42 modules depend on each other in a circle. |
| Responsibilities | At risk | `Service` and four long functions carry most of the node's behavior. |
| Failures | Needs work | Most errors are typed and handled. Five commands crash if the policy database cannot be written. |
| Guardrails and build | Strong | All 24 crates use the strict lint rules. |
| Tests | Fine | Command-line tests compare real output. Some parser tests could check more. |

---

## Boundaries and IO

### 1. Hidden IO: the protocol reads the database itself

**`radicle-protocol` is only half sans-IO.** It never opens a socket or reads the clock. It gets the time as input and puts network work in an outbox for others to do. That is a strong design. But 31 of the 83 methods on `Service` reach SQLite, Git, the file system or an event channel, mostly through traits that hide it.

So a slow disk can hold up every peer, and testing one protocol decision needs a working database.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    P1["Peer message"] --> S1["Service"]
    S1 --> O1["Outbox"] --> N1["Network"]
    S1 -. "waits for" .-> D1["SQLite and Git"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    P2["Peer message"] --> S2["Service"]
    S2 --> O2["Outbox"]
    O2 --> N2["Network"]
    O2 --> D2["SQLite and Git"]
    D2 -- "answer comes back as input" --> S2
  end
  current ~~~ suggested
```

- **Evidence:** 73 findings, 67 of them in `service.rs`. 53 end in SQLite and 15 in Git. For example, `service.rs:1579` looks up a peer's address in SQLite in the middle of handling its message.
- **Fix:** do not convert everything at once. Start with the seeding policy: load it at startup, keep it in memory, and send changes out through the outbox. Then lock in the modules that are already clean, so they stay clean.
- **Why you might leave it:** traits such as `address::Store` already allow a fake database in tests, and local SQLite reads are usually quick. If the traits are the intended design, list them as allowed and stop here.

---

## Structure

### 2. Cyclic dependency: 42 modules that only work together

**The `radicle` crate has a dependency knot.** `storage`, `git`, `identity`, `cob` and `node` all depend on each other, directly or in a circle. You cannot understand, test or move one without the others.

The reach of a change shows the cost. $R(m)$ is every module that $m$ depends on, including itself, and $N$ is the number of modules, without test modules:

$$\text{reach} = \frac{1}{N^2}\sum_{m}\lvert R(m)\rvert = \frac{5094}{108^2} \approx 44\%$$

In plain English: **the average module depends on 44% of the crate.**

The good news is that a few weak links hold the knot together. The dotted ones can go, which frees `git`, `node`, `sql` and `rad`:

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    node1["node"] --> storage1["storage"]
    node1 --> sql1["sql"]
    rad1["rad"] --> storage1
    storage1 --> git1["git"]
    storage1 <--> cob1["cob"]
    cob1 <--> identity1["identity"]
    identity1 --> git1
    sql1 -. "1: type conversions" .-> node1
    git1 -. "2: two constants" .-> rad1
    git1 -. "3: a type alias" .-> storage1
    git1 -. "4: Alias" .-> node1
    git1 -. "5: Delegates and Threshold" .-> identity1
    storage1 -. "6: SyncedAt" .-> node1
  end
  subgraph suggested ["Suggested"]
    direction LR
    node2["node"] --> storage2["storage"]
    node2 --> sql2["sql"]
    rad2["rad"] --> storage2
    storage2 --> git2["git"]
    storage2 <--> cob2["cob"]
    cob2 <--> identity2["identity"]
    identity2 --> git2
  end
  current ~~~ suggested
```

Each box is a group of modules, and only the main links are drawn. `storage`, `cob` and `identity` still depend on each other after the cuts, and untying those is a bigger job.

| Links cut | Largest knot | Reach |
| --- | --- | --- |
| None | 42 modules | 44% |
| 1 to 4 | 37 modules | 40% |
| 1 to 5 | 30 modules | 37% |
| All six | 16 modules | 27% |

- **Evidence:** `sql.rs:7`, `git.rs:17` to `19`, `git/canonical/rules.rs:28`, `storage.rs:28` and `storage/git.rs:29`. The table was calculated by removing those links from the module graph. The scan could not see 10 links that use types with optional schema code, so a script added them from the `use` lines.
- **Fix:**
  1. Move the conversions for `Address`, `UserAgent` and `Features` from `sql` into `node`.
  2. Move `REMOTE_NAME` and `REMOTE_COMPONENT` from `rad` into `git`.
  3. Use `PublicKey` in `git`. `RemoteId` is only another name for it.
  4. Move `Alias` below both `git` and `node`.
  5. Move `Delegates` and `Threshold` below both `git` and `identity`. This one needs thought.
  6. Move `SyncedAt` from `node` into `storage`. It holds a commit and its time, and it already needs a storage type to be created.
- **Why you might leave it:** Rust allows cycles inside a crate, and nothing is broken today. A larger refactoring of storage is also [planned by the project](https://radicle.network/nodes/seed.radicle.xyz/rad:z3gqcJUoA1n9HaHKufZs5FCSGazv5/issues), so agree on the order first.

---

## Responsibilities

### 3. God object: `Service` runs the whole node

**Separation of concerns is broken here.** `Service` does at least six jobs: peer connections, gossip, routing, fetching, seeding policy and operator commands. It has 30 fields and 83 methods, and its file is 3,102 lines long. Seven of the fields only record when something last happened.

Every feature lands in this file, and any method can change any field.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    S1["Service: 30 fields, 83 methods"] --> A1["Connections"]
    S1 --> B1["Gossip"]
    S1 --> C1["Routing"]
    S1 --> D1["Seeding policy"]
    S1 --> E1["Operator commands"]
    S1 --> F1["FetcherService, has its own state"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    S2["Service: passes events on"] --> A2["Connections, own state"]
    S2 --> B2["Gossip, own state"]
    S2 --> C2["Routing, own state"]
    S2 --> D2["Seeding policy, own state"]
    S2 --> E2["Operator commands"]
    S2 --> F2["FetcherService, has its own state"]
  end
  current ~~~ suggested
```

- **Evidence:** `service.rs:347`, found by reading. The rules reported only the 11-method `ServiceState` trait next to it.
- **Fix:** follow the pattern you already have. `FetcherService` was split out with its own state. Do the same for gossip next: `relayed_by`, `last_gossip`, and the relay methods belong together.
- **Why you might leave it:** one owner for all state makes the order of events easy to follow. Split by state, not only by file, or you lose that and gain nothing.

### 4. God function: `handle_announcement()` does three jobs

**This function does too much.** It has 308 lines. It checks a message, removes duplicates, and then handles three unrelated kinds of announcement: inventory, refs and node. To test one kind, you have to get through all the rest.

- **Evidence:** `service.rs:1543`, found by reading. The three branches start at lines 1640, 1710 and 1797.
- **Fix:** keep the shared checks at the top. Move each `match` arm into its own method: `on_inventory()`, `on_refs()` and `on_node()`. Each arm already returns its own result, so little else has to change.
- **Why you might leave it:** the comments are excellent, and the function reads well from top to bottom. The split should keep them.

### 5. God function: `transport_reacted()` mixes connections and data

**Two levels of detail are tangled together.** In 248 lines, this function settles which of two competing connections survives, and also decodes each data frame. The rule for picking a winner is subtle, and it can only be tested through a live transport.

- **Evidence:** `wire.rs:660` in `radicle-node`, found by reading.
- **Fix:** move the winner rule into a pure function that takes the two links and who has precedence. It is already a six-line `match`, so it becomes a table test. Then move the frame loop into `on_data()`.
- **Why you might leave it:** the frame loop borrows several fields at once, so that half takes more care. The winner rule is worth doing alone.

### 6. God function: `FetchState::run()` hides its most important step

**The security decision is buried.** `run()` is 344 lines long. About 170 of them decide whether to trust the signed references that were fetched. The steps before that are short and clear.

- **Evidence:** `state.rs:556` in `radicle-fetch`, found by reading. The authors agree: a `TODO` at line 686 says this part "might read better if it got its own private function".
- **Fix:** do what the `TODO` says. Extract `validate()`, which returns the valid delegates, the failed ones and the remotes to drop.
- **Why you might leave it:** the comment above `run()` lists all eight steps, so readers are not lost.

---

## Failures

### 7. Crash on a recoverable error: one failed write stops the service

**A command that cannot save a policy panics.** Seeding, unseeding, following, unfollowing and blocking all call `.expect()` on the policy database. If the write fails, for example because the disk is full or the database is locked, the thread that runs the whole protocol dies.

Other commands in the same function treat this calmly. They send the error back to the person who asked.

- **Evidence:** `service.rs:917`, `929`, `936`, `943` and `950`, found by reading. In a small test program, following a peer while another connection held a lock returned "database is locked". The crash itself was read from the code, not run.
- **Fix:** return the error with `Responder::err()`, as the other commands do.
- **Why you might leave it:** these commands come from the node's owner, not from strangers, and a failed write should be rare.

### 8. Unfinished branch: an unknown address type panics

**A `todo!()` shipped.** Turning an address into its wire type panics for any kind it does not know. A related branch in `encode()` does the same.

- **Evidence:** `node/address.rs:221` in `radicle` and `wire/message.rs:380` in `radicle-protocol`, found by reading. I did not find an input that reaches either one.
- **Fix:** use `TryFrom` and return an error, or explain in the message why it cannot happen.
- **Why you might leave it:** every address type that is switched on is covered today. This only bites when someone adds a new one.

---

## What is good

- **The guardrails are on.** All 24 crates use the workspace's lint rules. They ban six risky patterns, including indexing that can panic.
- **Time and network are inputs.** `Service` is told the time through `tick()` and asks for network work through `Io`. Many projects never get this far.
- **The crates have clear jobs.** Object IDs, Git metadata, fetching and the terminal are separate, and the compiler enforces it.
- **The comments explain why.** The connection conflict rule and the merge rule would be hard to change safely without them.
- **Command-line tests double as documentation.** They run the examples and compare the output.

## Leave alone

| Finding | Count | Why |
| --- | --- | --- |
| `Patch::action()` is 417 lines (found by reading) | 1 | Long, but not a god function. It is a flat `match`, and most cases are short. Only the 87-line `Merge` case deserves its own function. |
| `anyhow` errors in `radicle-cli` | 61 | Fine for a command-line program. Nobody matches on these errors. |
| Dependency versions that disagree | 55 | Low stakes. Many come from one line: `radicle-log` asks for `log` 0.4 instead of using the workspace's version. |
| Tests without an assertion | 21 | Mostly fine. The ones I read check that something parses, compiles or runs. One is empty and can go: `storage.rs:840`. |

## What was checked

The scan gave 324 findings: 73 from the extra IO rule and 251 from the standard ones, including the optional rules. **That is not 324 problems.** I opened the code behind every numbered problem and sampled the groups under "Leave alone". The rest was only counted.

| Theme | Findings | Read |
| --- | --- | --- |
| Boundaries and IO | 73 | The groups, and a sample |
| Structure | 44 | The largest cycle |
| Responsibilities | 11 | `Service` and four long functions, found by reading |
| Failures | 64 | The policy commands in `service.rs`, and the 3 possible silent errors |
| Tests | 25 | A sample |
| Guardrails and build | 57 | The lint settings, and a sample of the rest |
| Types and repeated code | 50 | Counted only, so there is no verdict |

- **Not analyzed:** the scan was partial, with 77 notes. 75 are optional code, mostly for schemas. Two are macros it could not look inside. It covered macOS with default features, so code for Windows, Linux and optional features was not seen.
- **Not checked:** speed. No rule was set up for it, and nothing was measured.

To repeat it, copy [the settings](heartwood.toml) to `deeplint.toml` next to the root `Cargo.toml` and run:

```bash
deeplint-rs check --all --format ndjson > report.ndjson
```
