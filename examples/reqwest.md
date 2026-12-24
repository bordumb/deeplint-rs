# Architecture report: reqwest

Commit `2d987b7` · 2026-12-24 · deeplint-rs 0.1.0 · default rules, no `deeplint.toml`, macOS arm64, default features plus 15 more, including `http3` and `blocking` · the scan was **partial** (see the end)

## The short version

The ordinary HTTP/1 and HTTP/2 path is careful: clear errors, well-reasoned redirect rules, and tests against real local servers. The trouble is at the edges, where a second path was added beside the first. HTTP/3 silently skips proxies and `connect_timeout()`, and the rustls and native-tls proxy code no longer behave the same. Start by making HTTP/3 refuse settings it cannot honor, then remove the copies that let paths drift apart.

| Fix first | Problem | Where | Size |
| --- | --- | --- | --- |
| 5 | **Silently ignored settings**. An HTTP/3 request goes around the proxy and has no connect timeout. | [`src/async_impl/client.rs:2712`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L2712) | Medium |
| 6 | **Misleading contract**. `http3_prior_knowledge()` says "Only use HTTP/3", but an ordinary request still uses TCP. | [`src/async_impl/client.rs:1602`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L1602) | Small |
| 3 | **Diverged copies**. A proxy's own `User-Agent` wins with native-tls and loses with rustls. | [`src/connect.rs:796`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/connect.rs#L796) | Medium |
| 13 | **Non-additive features**. Turning on `http3` switches off HTTP/2 negotiation for native-tls. | [`src/async_impl/client.rs:539`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L539) | Small |
| 1 | **God function**. `ClientBuilder::build()` has 708 lines, and is where most of the above lives. | [`src/async_impl/client.rs:419`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L419) | Medium |

Everything here comes from reading the code. Nothing was built or run, so confirm each behavior with a test before you change it.

## Scorecard

| Theme | Verdict | Why |
| --- | --- | --- |
| Structure | Fine | Two import cycles and one hub, all between types that belong together. |
| Responsibilities | Needs work | One 708-line function does four jobs. |
| Repeated code | Needs work | Two sets of copies have already drifted apart. |
| Failures | Needs work | HTTP/3 drops settings and one error without a word. |
| Types and state | Fine | One finding, and it is deliberate. |
| Safety and concurrency | Fine | Very little `unsafe`, but three blocks lack an explanation. |
| Tests | Fine | Strong local-server tests. One security test can pass for the wrong reason. |
| Guardrails and build | Needs work | Two features change behavior instead of adding it. |

## Responsibilities

### 1. God function: `ClientBuilder::build()` does four jobs

`build()` has 708 lines and 48 `#[cfg]` attributes. It picks a DNS resolver, configures two TLS libraries, sets up HTTP/3, and assembles the request stack. That stack (retry, cookies, redirects, decompression) is written out twice, 26 lines each: once for TCP and once for HTTP/3. Add a layer to one copy and forget the other, and the two protocols behave differently.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    A1["build: 708 lines"] --> B1["DNS resolver"]
    A1 --> C1["native-tls setup"]
    A1 --> D1["rustls setup"]
    A1 --> E1["HTTP/3 connector, 11-argument closure"]
    A1 --> F1["request stack for TCP"]
    A1 --> G1["request stack for HTTP/3, copied"]
  end
  subgraph suggested ["Suggested"]
    direction LR
    A2["build"] --> B2["DNS resolver"]
    A2 --> C2["native-tls setup"]
    A2 --> D2["rustls setup"]
    A2 --> E2["HTTP/3 connector, takes a struct"]
    A2 --> F2["request stack, one generic function"]
  end
  current ~~~ suggested
```

The two request-stack boxes become one, used for both protocols. Every other job stays, as its own function.

The module is also expensive to touch. Its instability is high because it leans on 18 modules while 3 lean on it:

$$I = \frac{\text{fan out}}{\text{fan in} + \text{fan out}} = \frac{18}{3 + 18} \approx 0.86$$

Near 1 means it feels changes made almost anywhere else. For the module that assembles the client, that is expected. It is a reason to keep the assembly thin.

- **Evidence:** `long-function` at [`src/async_impl/client.rs:419`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L419). The two stacks start at [`src/async_impl/client.rs:1048`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L1048) and [`src/async_impl/client.rs:1086`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L1086). A comment at [`src/async_impl/client.rs:944`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L944) already asks for a refactor.
- **Fix:** first extract the stack into one generic function. The type `LayeredService<T>` at [`src/async_impl/client.rs:3010`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L3010) already describes its result. Then move `rustls_config()`, `native_tls_config()` and `h3_connector()` out.
- **Why you might leave it:** `config` is moved out piece by piece, so splitting needs some care with ownership. The stack extraction alone is small and removes the riskiest copy.

### 2. Dead code: a fallback in `remote_connect()` can never run

When a local address is set, the function empties either the IPv4 or the IPv6 list. It then returns early if either list is empty. So the later `if self.local_addr.is_some()` block, 16 lines, is unreachable. A reader will think there is an IPv6-to-IPv4 fallback for bound addresses. There is none.

- **Evidence:** `long-function` led here. The lists are emptied from [`src/async_impl/h3_client/connect.rs:133`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/h3_client/connect.rs#L133), and the dead block is at [`src/async_impl/h3_client/connect.rs:163`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/h3_client/connect.rs#L163).
- **Fix:** delete the block. The function drops from 67 to about 50 lines.
- **Why you might leave it:** it does no harm at run time.

## Repeated code

### 3. Diverged copies: proxies behave differently per TLS library

`connect_via_proxy()` has one branch for native-tls and one for rustls. They should differ only in the TLS calls. They now differ in results too:

| Behavior | native-tls | rustls |
| --- | --- | --- |
| Client and proxy both set `User-Agent` for the tunnel | Proxy's value is applied last | Client's value is applied last |
| `tls_info(true)` through a SOCKS proxy | Reported | Always off |
| `tls_info(true)` through an HTTP proxy | Always off | Always off |

The native-tls branch says in a comment that custom headers may override the user agent. The rustls branch, which is the default, does the opposite. And someone who inspects certificates with `tls_info` gets nothing behind an HTTP proxy, with no error.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    A1["connect_via_proxy"] --> B1["native-tls: user agent, then custom headers"] --> C1["Proxy tunnel"]
    A1 --> D1["rustls: custom headers, then user agent"] --> C1
  end
  subgraph suggested ["Suggested"]
    direction LR
    A2["connect_via_proxy"] --> B2["tunnel headers, decided once"] --> C2["Proxy tunnel"]
    C2 --> D2["native-tls handshake"]
    C2 --> E2["rustls handshake"]
  end
  current ~~~ suggested
```

- **Evidence:** `long-function` flagged both functions; the differences were found by reading. Header order: [`src/connect.rs:831`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/connect.rs#L831) against [`src/connect.rs:879`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/connect.rs#L879). `tls_info`: [`src/connect.rs:574`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/connect.rs#L574) against [`src/connect.rs:599`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/connect.rs#L599), and off at [`src/connect.rs:852`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/connect.rs#L852) and [`src/connect.rs:902`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/connect.rs#L902). That the last header wins is taken from the code comment; the `hyper-util` source was not available.
- **Fix:** build the tunnel's headers in one helper used by both branches. Pass `self.tls_info` in all four places. Add a test with a `User-Agent` on both the client and the proxy.
- **Why you might leave it:** someone may rely on today's rustls order. Then keep the order, but make both branches agree and document it.

### 4. Shotgun surgery: every new setting must be copied into `Debug` by hand

A note on `Config` tells authors to update the `Debug` output for each new field. Of 67 fields, 40 do not appear there. Some are useful when debugging: `https_only`, `read_timeout`, `tls_certs_only`, and all proxy, pool and HTTP/2 limits. The latest commit added `tcp_linger` and missed it too. A person who prints a builder to find a wrong setting may not see that setting.

- **Evidence:** found by reading. The note is at [`src/async_impl/client.rs:161`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L161), the output at [`src/async_impl/client.rs:2850`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L2850). Fields were counted with a script.
- **Fix:** start `fmt_fields()` by unpacking every field with `let Config { ... } = self`, and no catch-all `..`. The compiler then rejects a field nobody thought about, and `field: _` marks one left out on purpose.
- **Why you might leave it:** a comment says only interesting fields are printed, so part of the 40 is intended. Today nobody can tell which part.

## Failures

### 5. Silently ignored settings: HTTP/3 skips the proxy and the connect timeout

A request marked HTTP/3 goes straight to a separate client. That client receives the DNS resolver, TLS settings, local address and QUIC options. It never receives seven others: proxies, `connect_timeout`, `interface`, `connector_layer`, `unix_socket` (or the Windows pipe), `connection_verbose` and `tls_info`. Nothing warns the user. The proxy case matters most: a program told to use a proxy contacts the server directly and shows its own address.

```mermaid
flowchart TB
  subgraph current ["Current"]
    direction LR
    A1["execute_request"] -->|"HTTP/1, HTTP/2"| B1["TCP connector"] --> C1["Proxy, timeout, layers"] --> D1["Server"]
    A1 -->|"HTTP/3"| E1["H3Connector"] --> D1
  end
  subgraph suggested ["Suggested"]
    direction LR
    A2["execute_request"] -->|"HTTP/1, HTTP/2"| B2["TCP connector"] --> C2["Proxy, timeout, layers"] --> D2["Server"]
    A2 -->|"HTTP/3"| F2["check: is a proxy or socket set?"] -->|"no"| E2["H3Connector with timeout"] --> D2
    F2 -->|"yes"| G2["Clear error"]
  end
  current ~~~ suggested
```

This does not add proxy support to HTTP/3. It makes the gap visible.

- **Evidence:** found by reading. The branch is at [`src/async_impl/client.rs:2712`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L2712), and the full list of what HTTP/3 gets is at [`src/async_impl/client.rs:466`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L466). The `h3_client` folder never mentions a proxy, an interface or a connect timeout. The documentation of `unix_socket()` promises "all connections will use this Unix socket" ([`src/async_impl/client.rs:1873`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L1873)).
- **Fix:** wrap `H3Connector::connect()` in the connect timeout. Return an error when an HTTP/3 request matches a proxy, or when a socket or interface is set. Document the rest.
- **Why you might leave it:** HTTP/3 is experimental and needs the `reqwest_unstable` flag. An error would also break programs that have a system proxy and use HTTP/3 today. If so, log a warning and document it first.

### 6. Misleading contract: `http3_prior_knowledge()` does not force HTTP/3

The documentation says "Only use HTTP/3". But the choice depends only on the version of each request, and a new request defaults to HTTP/1.1. Without `.version(HTTP_3)` on every request, the client uses TCP. The HTTP/2 twin does set `http2_only(true)`.

- **Evidence:** found by reading. Documentation at [`src/async_impl/client.rs:1602`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L1602), the choice at [`src/async_impl/client.rs:2710`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L2710), the default version at [`src/async_impl/request.rs:53`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/request.rs#L53), the HTTP/2 twin at [`src/async_impl/client.rs:956`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L956). The example and every client request in `tests/http3.rs` set the version by hand, so no test notices.
- **Fix:** remember the preference in `ClientRef` and use the HTTP/3 client when it is set. Add a test without `.version()`.
- **Why you might leave it:** changing it moves existing traffic to QUIC. Correcting the documentation is the smaller step.

### 7. Swallowed error: a failed HTTP/3 setup disappears

If the HTTP/3 connector cannot start, for example because its UDP socket cannot be opened, `build()` drops the error and carries on without HTTP/3. It writes no log line. A later HTTP/3 request then goes to the TCP client, and whatever happens there no longer names the real cause.

- **Evidence:** found by reading, [`src/async_impl/client.rs:523`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L523) and the fallback at [`src/async_impl/client.rs:2718`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L2718).
- **Fix:** log the error, keep its text, and return it when a request asks for HTTP/3.
- **Why you might leave it:** falling back is right for clients that never ask for HTTP/3. A log line costs them nothing.

### 8. Stringly typed check: the HTTP/3 retry probably never happens

`is_retryable_error()` unwraps two layers before it looks for an error, and its comment names the second layer as hyper's client error. HTTP/3 errors do not pass through that client, so the search seems to start one layer too deep. If it did match, it would compare the error's text with `"timeout"`, which breaks when the library rewords it.

- **Evidence:** found by reading, [`src/retry.rs:273`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/retry.rs#L273) and the text comparison at [`src/retry.rs:297`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/retry.rs#L297). The test at [`tests/http3.rs:447`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/tests/http3.rs#L447) fits: after the server goes away, it expects the stale connection's own error, not one from a new attempt. The `h3` source was not available, so this is likely, not certain.
- **Fix:** look for the HTTP/3 error at every level of the chain, and match its `Timeout` variant, which that test already uses. Test that a stale connection is retried.
- **Why you might leave it:** a missing retry shows up as an error, not as wrong data. Also check that a retry is safe for requests that are not repeatable.

### 9. Crash on a recoverable error: `build()` panics without a crypto provider

`build()` returns a `Result`, and its documentation says it fails if TLS cannot start. With `rustls-no-provider` and no provider installed, it panics instead. A program that handles the error still crashes.

- **Evidence:** `library-panic-surface`, [`src/async_impl/client.rs:2557`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L2557). The promise is at [`src/async_impl/client.rs:417`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L417).
- **Fix:** return the same helpful message as a builder error. `Client::new()` will still panic, as documented.
- **Why you might leave it:** it is a setup mistake that shows on the first run, and the message explains the cure.

### 10. Crash on a recoverable error: two inputs panic in the browser build

A long timeout crashes the WebAssembly client. The milliseconds must fit in an `i32`, about 24.8 days, so `Duration::MAX` as "no limit" panics. The blocking client treats an oversized timeout as no timeout and logs a warning. Separately, the response address is parsed with a panic on failure. Browsers give an empty address for "no-cors" responses from other sites, and `fetch_mode_no_cors()` asks for exactly those.

- **Evidence:** found by reading, [`src/wasm/mod.rs:70`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/wasm/mod.rs#L70) and [`src/wasm/client.rs:283`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/wasm/client.rs#L283). The empty address is browser behavior from general knowledge, not something this scan showed.
- **Fix:** cap or skip an oversized timeout. Fall back to the request's address, or return an error.
- **Why you might leave it:** timeouts of weeks are rare. For the second, first confirm it in a browser.

## Safety and concurrency

### 11. Unexplained unsafe: `send_future()` relies on an unwritten rule

The blocking body reader treats spare buffer memory as initialized bytes. That is sound only because all spare memory was zeroed earlier, in two different places. Three `unsafe` blocks depend on this and none says so. A small change to the buffer handling could hand uninitialized memory to a user's reader.

- **Evidence:** `unsafe-outside-allowed-modules` reported the first block, [`src/blocking/body.rs:325`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/blocking/body.rs#L325). The others are at [`src/blocking/body.rs:330`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/blocking/body.rs#L330) and [`src/blocking/body.rs:339`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/blocking/body.rs#L339). I found no fault in the current code.
- **Fix:** add a `// SAFETY:` comment to each block. Or read into a zeroed slice and cut it to length, with no `unsafe`.
- **Why you might leave it:** the code works. The safe version zeroes memory more often, so measure before switching.

## Tests

### 12. Test that cannot fail for the right reason: `test_badssl_no_built_in_roots`

This test checks that a client with no trusted certificates refuses a site. It asserts only that the request failed. With no network, or if the site is gone, the request also fails and the test passes. The security promise is then untested, and nobody is told.

- **Evidence:** `weak-test-assertion`, [`tests/badssl.rs:43`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/tests/badssl.rs#L43).
- **Fix:** check that the error chain mentions the certificate. Better, use a local TLS server; the HTTP/3 test server already loads a test certificate.
- **Why you might leave it:** other tests in the file fail loudly when the site is down, so a full run would still show trouble.

Two gaps to close with the same local TLS server, both found by reading: `unix_socket_uses_tls` ([`tests/not_tcp.rs:41`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/tests/not_tcp.rs#L41)) and `http2_upgrade` ([`tests/client.rs:452`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/tests/client.rs#L452)) are ignored because the test server lacks TLS. A third test, `test_allowed_methods`, is ignored under `http3` with the reason "enabling http3 seems to break this, why?" ([`tests/client.rs:473`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/tests/client.rs#L473)). That question deserves an answer.

## Guardrails and build

### 13. Non-additive features: turning on `http3` changes native-tls

Cargo merges features across a whole program, so a feature should only add things. Here, one dependency that turns on `http3` changes every other user of reqwest in the program:

- native-tls clients stop offering HTTP/2 during the handshake, so HTTPS normally falls back to HTTP/1.1.
- The default TLS library becomes rustls, even where `native-tls` had been selected.

In the same way, turning on `native-tls` beside the defaults moves every client from rustls to native-tls. The README documents that one.

- **Evidence:** found by reading, [`src/async_impl/client.rs:539`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L539) and [`src/tls.rs:621`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/tls.rs#L621). The `non-additive-feature` rule reported eight other places, all harmless, and not these two, which sit inside functions.
- **Fix:** for the handshake, remove the `not(feature = "http3")` condition and add an arm for the HTTP/3 preference, as the rustls branch does at [`src/async_impl/client.rs:844`](https://github.com/seanmonstar/reqwest/blob/2d987b7920fd2b1bb8bc2e03888a8d5614e476e8/src/async_impl/client.rs#L844). For the default library, document the `http3` effect.
- **Why you might leave it:** `http3` needs an unstable flag, so few programs are affected. The handshake fix is a few lines, though.

## What is good

- **Credentials are protected.** Redirects drop sensitive headers when the host or scheme changes, including HTTPS to HTTP, and tests cover it. Proxy errors hide the password, even one with an unescaped `@`.
- **Most errors carry context.** They keep their cause and gain the URL, and `is_timeout()` still works on a nested error.
- **Panics are mostly deliberate.** Eight sites were reported. Seven are guarded, cannot fail or are explained.
- **Tests use real local servers.** The slow-handshake, retry, HTTP/3 stop-sending and connection-reuse cases are precise.
- **CI covers many builds.** It tests more than 25 combinations of platform and feature, and checks pairs of features. It skips `http3` in that pairwise check, which is where number 13 hides.

## Leave alone

| Finding | Count | Why |
| --- | --- | --- |
| Long test-support functions | 68 | Four functions, counted once for each of 17 test programs. |
| Long tests | 12 | They set up, act and check in a straight line. |
| Other long functions | 11 | Lists of settings, or one sequence that is easier to check in one piece. |
| Feature switches | 8 | Type aliases, test gates and one private constructor. |
| Forwarding methods | 7 | Old names of TLS options, kept so that programs still compile. |
| Tests with only `unwrap()` or `expect()` | 6 | Success is what they check. |
| Tests with only `unwrap_err()` | 6 | Tool gap: the test does fail if bad input is accepted. |
| `test_badssl_wrong_host` | 1 | Its first request proves that the network works. |
| Deep nesting | 6 | Each level is a separate check with its own exit. |
| Panic sites | 7 | Four are guarded by the code before them, one is explained, one cannot fail because it converts `u64` to `u64`, and one parses an address that is already checked. |
| Import cycles and the `async_impl` hub | 3 | Requests hold a client and clients make requests. The hub only re-exports. |
| `NoProxy::from_env()` | 1 | Reading the environment is its job, and its name says so. |
| Tests that change the environment, or are ignored | 5 | Four hold a shared lock. The fifth gives its reason in a comment. |

## What was checked

The main scan gave 148 findings: 7 to fix, 134 to keep, 7 tool gaps. The 7 to fix sit in numbers 1, 2, 3, 9, 11 and 12. The other problems were found by reading.

| Theme | Findings |
| --- | --- |
| Structure | 3 |
| Responsibilities | 108 |
| Failures | 8 |
| Types and state | 1 |
| Safety and concurrency | 1 |
| Tests | 19 |
| Guardrails and build | 8 |

- **Read:** the code at every finding, plus the client, connector, HTTP/3, retry, cookie and redirect code around it. **Only counted:** import links and `Config` fields. **Not reviewed:** multipart, most of `proxy.rs` and `tls.rs`, and the examples.
- **Clean:** no findings about repeated code, although numbers 1 and 3 are repeated code, and none about growth with data.
- **Not checked:** boundaries and IO. Those rules need the project to state its design in `deeplint.toml`, and it has none.
- **Not fully analyzed:** the scan ended `partial` with 14 notes. The macros `pin_project!`, `as_path!` and `wasm_bindgen_test_configure!`, and the `docsrs` and `reqwest_unstable` switches, were not resolved. A missing finding proves nothing there. Windows and Linux code was not scanned.
- **WebAssembly:** a second scan, also `partial`, gave three findings in `src/wasm`: two import cycles and the 110-line `fetch()`. All are fine to keep. They are not in the 148.
- **History:** this copy has a single commit, so when the copies drifted apart is unknown.
- **Diagrams** were not rendered; no Mermaid tool was available.

To repeat the scans, from the project root:

```sh
deeplint-rs check --format ndjson \
  --feature blocking --feature cookies --feature gzip --feature brotli \
  --feature zstd --feature deflate --feature json --feature form \
  --feature query --feature multipart --feature stream --feature socks \
  --feature native-tls --feature hickory-dns --feature http3 > ../report-http3.ndjson

deeplint-rs check --format ndjson --target wasm32-unknown-unknown \
  --feature json --feature multipart --feature stream --feature form \
  --feature query > ../report-wasm.ndjson
```

Each verdict and its reason is in `ledger.ndjson`, next to this report.
