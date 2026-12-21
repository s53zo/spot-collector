# Rust relay on the local rust-rewrite branch

The branch starts at ca55f41. The Python service, its modules, configuration and tests remain the reference. The Rust executable and library run without Python. Only the comparison utilities require Python.

## Build and check

Run in the spot-collector repository with a stable Rust toolchain. This checkout also supports the isolated toolchain installed during development. For that installation only, set the following variables in the current shell.

    export CARGO_HOME="$PWD/.local-tools/cargo"
    export RUSTUP_HOME="$PWD/.local-tools/rustup"
    export PATH="$CARGO_HOME/bin:$PATH"

Build and validate without opening a listening port or contacting configured endpoints.

    cargo build --release --workspace --locked
    cargo fmt --all -- --check
    cargo clippy --workspace --locked --all-targets -- -D warnings
    cargo test --workspace --release --locked
    python3 compare_reference.py
    target/release/spot-collector --config spot-collector.json --check-config
    target/release/spot-collector --config spot-collector.test.json --check-config
    target/release/spot-collector --help

The local simulator tests bind ephemeral IPv4 loopback ports. To start a real listener, remove --check-config. The regular relay listens on all IPv4 interfaces and connects to every enabled source. Even the existing test profile references external services. Use deploy/example.json for loopback simulators. See [installation and rollback](../deploy/README.md) for a proposed Linux procedure. No service changes are needed for tests.

## Architecture

Python uses asyncio for the upstream decoders, CPU-intensive filtering and per-client senders. A busy read loop can process buffered reports without giving a sender enough execution time. The Python queue holds 100 lines. A full queue disconnects even a fast logger if its sender has been starved. The Python shutdown sequence also awaits listener closure before completing client cleanup, which can impede shutdown with idle sockets.

The Rust relay keeps one ordered engine in a blocking worker, off the Tokio network executor. Two Tokio threads handle socket readiness. The library owns its state, accepts caller-provided UTC seconds, and has no network dependencies. The relay uses monotonic timers for connection timeouts, command history and measurements. The engine preserves the Python wall-clock rollback and wire-minute rules. Cross-feed order follows queue admission. Each feed retains wire order.

| Component | Responsibility and bounds |
| --- | --- |
| engine/src/wire.rs | Byte parsing, receiver IDs, bands, UTC rollover and header-only edits |
| engine/src/store.rs | Admission order and timestamp expiry are separate indexes. Updated records replace their old index entries. Every live record has one expiry record. |
| engine/src/calibration.rs | Original measurements, coherent groups, receiver-specific samples and diagnostics. Sliding time and GoCluster queues retain the leftmost authority on ties. |
| engine/src/contest.rs | Busy-channel evidence, independent receiver counts, discovery, hopping and returns |
| engine/src/process.rs and hold.rs | Ordering, repeat episodes, confirmed movement, corrections, deadlines and invalidation of pending decisions |
| src/network.rs and telnet.rs | Per-connection decoder, source epochs, startup, socket options, reconnect and independent writers |
| src/lib.rs | Ordered admission, commands, history, fanout, bounded delivery, counters and shutdown |
| src/status.rs and trace.rs | Compact and detailed diagnostics and byte-escaped decision logs |

The upstream event queue holds at most 2,048 events with a separate 8 MiB line-byte budget. Upstream TCP reads slow down under load. A client gets at most 2,048 queued packets and 4 MiB of queued bytes plus bounded writes and OS buffers. Packets share immutable bytes. At most 128 clients are active. Every writer batches ready packets and has a five-second write timeout. An overflowing client is removed, its socket is cancelled and later commands from that ID are ignored. Healthy writers continue independently. Termination stops admission, drains admitted engine work, forces remaining holds and gives client writers six seconds to finish. Clients with outstanding writes can lose those writes if the deadline expires. Inspect shutdown_errors and the service log.

Commands go to enabled, connected outbound routes. Each upstream writer has 256 queue slots. Saturation or disconnection reports failure or uncertainty back to the requesting client. A successful write means the OS accepted the data. There is no remote application acknowledgement or automatic retry of manual spots. SH/DX bypass starts after a primary write and ends after 200 primary DX rows, five seconds or a prompt. Interleaved live primary spots may share the same bypass. Other feeds keep filtering.

## Compatibility and intentional differences

| Area | Behavior |
| --- | --- |
| Configuration | Legacy four slots and arbitrary server arrays, notes, per-server callsigns, directions, debug flags, login prompt, disabled feeds, client and server timeouts, all legacy RBN flags. --rbn-respot is an alias unless repeat_seconds is explicit. Other deprecated RBN arguments remain inert. As in Python, a supplied --config selects the file settings. |
| Roles | Primary defaults to cluster and both, later slots to local and in. Public telnet.reversebeacon.net local routes become RBN. RBN and GoCluster must be receive-only. Numeric callsign suffixes are removed from secondary logins unless overridden. |
| Startup | A split login prompt is recognized without a newline. Up to 16 commands of 512 characters follow explicit readiness after login. A login prompt cannot itself trigger setup. Settings files resolve relative to the JSON, require printable ASCII and are limited to 16 KiB. Invalid routing and malformed callsigns fail validation. |
| Transport | IAC escaping, option skipping, subnegotiation, fragmented CRLF/CR-NUL, prompts and client interrupts. 64 KiB upstream and 4 KiB command limits. Keepalive, 30-second connect limit and exponential reconnect from 1 to 300 seconds with jitter. |
| Operator commands | status, longstatus, uptime, list, connect and Ctrl+C. Compact status is periodic at 300 seconds. Long status preserves the diagnostic content, limits alignment rows to 40 and adds queue metrics. Column spacing, floating-point formatting and tracing prefixes can differ from Python. |
| Wire | Unknown lines, bypassed history and disabled processing preserve application bytes. Only frequency and callsign header fields may change in a selected spot. Telnet quoting and CRLF are added at the socket boundary. Verbose traces escape nonprintable bytes. |
| Frequency | Raw observations train separate source, receiver and band offsets. Require five distinct calls, 10 kHz span, 30 s time span and scatter and slope checks. A coherent external group takes priority, with corroborated GoCluster preferred. Samples never train on corrected output. |
| Movement | 180 s repeat episode, up to two moves strictly over 500 Hz, two independent receivers within 100 Hz in 10 s. A challenger to an occupied channel must also pass the CW checks before the anchor changes. |
| CW | contest_cw defaults on. Occupancy uses a coherent 100 Hz window over 180 s. With recent activity, 2–4, 5–15, 16–30 and 31+ receivers require 2, 3, 4 and 5 challenger votes. After 60 s of silence the threshold returns to two. A challenger keeps its identity. |
| Discovery | Two independent receivers within 300 Hz and under 120 s, or evidence of holding within 125 Hz over 90–300 s. Four channels in 15 minutes without a return trigger the hopping check. SSIDs and transport aliases cannot multiply votes. Q/V metadata adds no votes. |
| Local correction | One edit, CW only, two independent external references within the configured tolerance, no original-call veto, no ambiguous alternative. A pending candidate gets up to 3 s. Repeats replace the payload without extending the deadline. Reset and expiry preserve the original subject to ordinary filters. |
| State | 4,096 entries per general store and 32,768 per CW report or history store by default. Capacity evictions count evidence records, separate from output loss. The stores retain parsed evidence. Full payloads are reserved for output and pending or deferred local releases. |

## Using the library

Construct Engine::new(Config::default()). For each input, drain outstanding releases at the current UTC time, call process(source, role, application_bytes, now, history), then drain again. Forward Decision.output when present. Schedule drain(now, false) during idle periods and call reset(source, now) on connection epoch changes. Use drain(now, true) on shutdown. snapshot and alignment accept the same clock. A held CW report is a decision on this observation. A qualifying later report can be sent. Only local call checks retain an original payload for later release.

## Validation

[Benchmark methodology and results](rust-results.md) covers the test environment and observed limits. [Review findings](rust-audits.md) records the five independent reviews. No live station, external cluster, Linux service or physical N1MM client was exercised.
