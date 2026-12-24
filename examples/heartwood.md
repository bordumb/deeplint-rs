# Architecture report: Heartwood

Commit `a5b76878` · 24 December 2026 · deeplint-rs 0.1.0 · [settings used](heartwood.toml): one extra rule, "`radicle-protocol` should do no IO"

## The short version

Heartwood has a good core idea: the protocol decides what to do, and other code does it. Networking and time already work that way. **Storage does not.** The protocol talks straight to SQLite and Git, and one object, `Service`, holds it all together.

Start with number 7. It is the smallest fix, and it stops one failed database read from taking down the node's main thread.

| Fix first | Problem | Where | Size |
| --- | --- | --- | --- |
| [7](#7-crash-on-a-recoverable-error-one-bad-read-stops-the-service) | **Crash on a recoverable error.** A failed policy lookup panics instead of being handled. | `service.rs:1562` and 8 more | Small |
| [2](#2-cyclic-dependency-38-modules-that-only-work-together) | **Cyclic dependency.** 38 modules form one knot. Cutting 4 links shrinks it to 12. | `radicle` crate | Medium |
| [9](#9-dead-guardrail-22-of-25-crates-skip-the-lint-rules) | **Dead guardrail.** 22 of 25 crates never see the project's lint rules. | `Cargo.toml` files | Medium |
| [4](#4-god-function-handle_announcement-does-three-jobs) | **God function.** `handle_announcement()` is three functions in one. | `service.rs:1440` | Small |
| [1](#1-hidden-io-the-protocol-reads-the-database-itself) | **Hidden IO.** The protocol reads the database itself. | `radicle-protocol` | Large |

Size: Small is one function or a few lines. Medium is one module or many small edits. Large crosses crates.

## Scorecard

| Theme | Verdict | Why |
| --- | --- | --- |
| Boundaries and IO | Needs work | Network and time are kept out of the protocol. The database and Git are not. |
| Structure | Needs work | The crates are split well. Inside `radicle`, 38 modules depend on each other in a circle. |
| Responsibilities | At risk | `Service` and four long functions carry most of the node's behavior. |
| Failures | Needs work | Most errors are typed and handled. Policy database errors crash. |
| Guardrails and build | At risk | Strict lint rules exist, but only 3 crates use them. |
| Tests | Fine | Command-line tests compare real output. Some parser tests could check more. |

---

## Boundaries and IO

### 1. Hidden IO: the protocol reads the database itself

**`radicle-protocol` is only half sans-IO.** It never opens a socket or reads the clock. It gets the time as input and puts network work in an outbox for others to do. That is a strong design. But 29 of the 68 methods on `Service` reach SQLite, Git, the file system or an event channel, mostly through traits that hide it.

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

- **Evidence:** 73 findings, 67 of them in `service.rs`. 51 end in SQLite and 14 in Git. For example, `service.rs:1476` looks up a peer's address in SQLite in the middle of handling its message.
- **Fix:** do not convert everything at once. Start with the seeding policy: load it at startup, keep it in memory, and send changes out through the outbox. Then lock in the modules that are already clean, so they stay clean.
- **Why you might leave it:** traits such as `address::Store` already allow a fake database in tests, and local SQLite reads are usually quick. If the traits are the intended design, list them as allowed and stop here.

---

## Structure

### 2. Cyclic dependency: 38 modules that only work together

**The `radicle` crate has a dependency knot.** `storage`, `git`, `identity`, `cob` and `node` all depend on each other, directly or in a circle. You cannot understand, test or move one without the others.

The reach of a change shows the cost. $R(m)$ is every module that $m$ depends on, including itself, and $N$ is the number of modules, without test modules:

$$\text{reach} = \frac{1}{N^2}\sum_{m}\lvert R(m)\rvert = \frac{4911}{127^2} \approx 30\%$$

In plain English: **the average module depends on 30% of the crate.**

The good news is that a few weak links hold the knot together. The dotted ones can go, which frees four of the seven groups:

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
    git1 -. "4: Delegates and Threshold" .-> identity1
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

Each box is a group of modules, and only the main links are drawn. After the cuts, `git`, `node`, `sql` and `rad` are out of the knot. `storage`, `cob` and `identity` still depend on each other, and untying those is a bigger job.

| Links cut | Largest knot | Reach |
| --- | --- | --- |
| None | 38 modules | 30% |
| 1, 2 and 3 | 19 modules | 22% |
| All four | 12 modules | 20% |

- **Evidence:** `sql.rs:7`, `git.rs:18`, `git.rs:19` and `git/canonical/rules.rs:28`. The table was calculated by removing those links from the scanned module graph.
- **Fix:**
  1. Move the conversions for `Address`, `UserAgent` and `Features` from `sql` into `node`.
  2. Move `REMOTE_NAME` and `REMOTE_COMPONENT` from `rad` into `git`.
  3. Use `PublicKey` in `git`. `RemoteId` is only another name for it.
  4. Move `Delegates` and `Threshold` below both `git` and `identity`. This is the only one that needs thought.
- **Why you might leave it:** Rust allows cycles inside a crate, and nothing is broken today. It matters if you want to split `radicle` further, as the newer small crates suggest.

---

## Responsibilities

### 3. God object: `Service` runs the whole node

**Separation of concerns is broken here.** `Service` does at least six jobs: peer connections, gossip, routing, fetching, seeding policy and operator commands. It has 27 fields and 68 methods, and its file is 2,881 lines long. Nine of the fields only record when something last happened.

Every feature lands in this file, and any method can change any field.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    S1["Service: 27 fields, 68 methods"] --> A1["Connections"]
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

- **Evidence:** `service.rs:327`, found by reading. The rules reported its long methods and the 11-method `ServiceState` trait.
- **Fix:** follow the pattern you already have. `FetcherService` was split out with its own state. Do the same for gossip next: `relayed_by`, `last_gossip`, and the relay methods belong together.
- **Why you might leave it:** one owner for all state makes the order of events easy to follow. Split by state, not only by file, or you lose that and gain nothing.

### 4. God function: `handle_announcement()` does three jobs

**This function does too much.** It has 296 lines and six levels of nesting. It checks a message, removes duplicates, and then handles three unrelated kinds of announcement: inventory, refs and node. To test one kind, you have to get through all the rest.

- **Evidence:** `service.rs:1440`.
- **Fix:** keep the shared checks at the top. Move each `match` arm into its own method: `on_inventory()`, `on_refs()` and `on_node()`. Each arm already returns its own result, so little else has to change.
- **Why you might leave it:** the comments are excellent, and the function reads well from top to bottom. The split should keep them.

### 5. God function: `transport_reacted()` mixes connections and data

**Two levels of detail are tangled together.** In 237 lines, this function settles which of two competing connections survives, and also decodes each data frame. The rule for picking a winner is subtle, and it can only be tested through a live transport.

- **Evidence:** `wire.rs:584` in `radicle-node`, six levels deep.
- **Fix:** move the winner rule into a pure function that takes the two links and who has precedence. It is already a six-line `match`, so it becomes a table test. Then move the frame loop into `on_data()`.
- **Why you might leave it:** the frame loop borrows several fields at once, so that half takes more care. The winner rule is worth doing alone.

### 6. God function: `FetchState::run()` hides its most important step

**The security decision is buried.** `run()` is 319 lines long. About 200 of them decide whether to trust the signed references that were fetched. The steps before that are short and clear.

- **Evidence:** `state.rs:363` in `radicle-fetch`. The authors agree: a `TODO` at line 473 says this part "might read better if it got its own private function".
- **Fix:** do what the `TODO` says. Extract `validate()`, which returns the valid delegates, the failed ones and the remotes to drop.
- **Why you might leave it:** the comment above `run()` lists all eight steps, so readers are not lost.

---

## Failures

### 7. Crash on a recoverable error: one bad read stops the service

**A failed policy lookup panics.** Nine places in `Service` call `.expect()` on the seeding and follow policy database. If that read or write fails, for example because the disk is full or the database is locked, the thread that runs the whole protocol dies.

The same function treats other database errors calmly. In `handle_announcement()`, a failed address lookup is logged and skipped. A failed policy lookup, further down, crashes. A message from a peer is enough to run that line.

- **Evidence:** found by reading.
  - While handling peers and fetches: `service.rs:1191`, `1562`, `1647` and `2057`.
  - While handling operator commands: `service.rs:869`, `881`, `888`, `895` and `902`.
- **Fix:** for commands, return the error. `Responder::err()` already exists for this. For peer messages, log the error and skip the message, as the code around it does.
- **Why you might leave it:** if the policy cannot be read, stopping is safer than fetching something the user blocked. Skipping the message is just as safe, and it keeps the node running.

### 8. Unfinished branch: an unknown address type panics

**A `todo!()` shipped.** Turning an address into its wire type panics for any kind it does not know. A related branch in `encode()` does the same.

- **Evidence:** `wire/message.rs:108` and `383` in `radicle-protocol`. I did not find an input that reaches either one.
- **Fix:** use `TryFrom` and return an error, or explain in the message why it cannot happen.
- **Why you might leave it:** every address type that is switched on is covered today. This only bites when someone adds a new one.

---

## Guardrails and build

### 9. Dead guardrail: 22 of 25 crates skip the lint rules

**The rules look active but mostly are not.** The workspace bans six risky patterns, including indexing that can panic. Cargo applies those rules only to crates that ask for them. Only `radicle-cli`, `radicle-core` and `radicle-localtime` do.

The protocol, storage, crypto and node crates are not covered.

- **Evidence:** `Cargo.toml:92` sets the rules. 22 crate manifests lack `[lints] workspace = true`. The Clippy command in the `justfile` does not add them either.
- **Fix:** add the two lines to one crate at a time, starting with `radicle-protocol`, which reads data from strangers.
- **Why you might leave it:** this may be a rollout in progress. If so, write down which crates are next.

---

## What is good

- **Time and network are inputs.** `Service` is told the time through `tick()` and asks for network work through `Io`. Many projects never get this far.
- **The crates have clear jobs.** Object IDs, Git metadata, fetching and the terminal are separate, and the compiler enforces it.
- **The comments explain why.** The connection conflict rule and the merge rule would be hard to change safely without them.
- **Command-line tests double as documentation.** They run the examples and compare the output.

## Leave alone

| Finding | Count | Why |
| --- | --- | --- |
| `Patch::action()` is 385 lines | 1 | Long, but not a god function. It is a flat `match` with 23 cases, most of them short. Only the 60-line `Merge` case deserves its own function. |
| Tests without an assertion, in `radicle-cli` | 111 | False alarm. They run a script that checks the output. |
| Dependency versions that disagree | 50 | Mostly false alarms: crates that point to themselves for tests, or that turn on a default feature on purpose. |
| Panics in test helpers | 94 | A test helper should panic. |
| `anyhow` errors in `radicle-cli` | 59 | Fine for a command-line program. Nobody matches on these errors. |

## What was checked

The scan gave 856 findings: 783 from the standard rules and 73 from the extra IO rule. **That is not 856 problems.** I opened the code behind every numbered problem and sampled the groups under "Leave alone". The rest was only counted.

| Theme | Findings | Read |
| --- | --- | --- |
| Boundaries and IO | 73 | The groups, and a sample |
| Structure | 64 | The largest cycle |
| Responsibilities | 165 | The four longest functions outside the command line |
| Failures | 203 | Every panic in `service.rs`, and a sample |
| Tests | 210 | A sample |
| Guardrails and build | 75 | All lint findings, and a sample of the rest |
| Types, safety and repeated code | 66 | Counted only, so there is no verdict |

- **Not analyzed:** the scan was partial, with 56 notes. 54 are optional schema code. Two are macros it could not look inside. It covered macOS with default features, so code for Windows, Linux and optional features was not seen.
- **Not checked:** speed. No rule was set up for it, and nothing was measured.

To repeat it, copy [the settings](heartwood.toml) to `deeplint.toml` next to the root `Cargo.toml` and run:

```bash
deeplint-rs check --format ndjson > report.ndjson
```
