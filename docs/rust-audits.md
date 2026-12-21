# Independent Rust reviews

Five agents reviewed the local implementation. They performed static inspection. The following dispositions include the subsequent fixes and execution evidence from the main working session.

## 1. Functional parity

* High. A saturated upstream command channel could discard a manual spot without notifying the logger. The relay now tracks requesting client IDs, reports failed or uncertain commands, and never retries a manual spot. A unit test fills a one-slot upstream queue and simulates a disconnect.
* Medium. Verbose traces conflated history with malformed data, omitted receiver evidence and used lossy byte conversion. Traces now recognize variable whitespace, distinguish bypass causes, escape raw bytes, and include movement anchors and receiver-specific alignment. A deferred timeout preserves its repeat disposition for feed counters.
* Low. Negative and fractional inactivity settings, global callsign validation and last-spot tracking differed from the reference. Tests exercise these cases and offline loading of the shipped profiles.

## 2. Algorithm and contest decisions

* Medium. A repeated transport suffix could turn one physical skimmer into two votes. The displayed receiver keeps its normalized SSID. The conservative independence key removes the second transport suffix and numeric SSID.
* Low. A vertical tab before the dB field made a CW singleton pass as unknown mode. Parsing now uses Python-compatible whitespace for that token.
* Medium. An idle drain skipped expiry when the local hold queue was empty. After a clock rollback the old repeat could reappear. Expiry now runs on idle drains.
* Additional differential finding. A successful challenger retained the occupant in diagnostics. Occupant evidence is now emitted on the conflict decision only. The comparison checks reason, basis, output bytes, call and frequency, hold state, candidate, vote counts and occupant fields on captured Python test events.

## 3. Concurrency and networking

* High. Client eviction removed fanout membership but left command reads active during a write backlog. An eviction now cancels both socket halves and retired client IDs cannot issue commands. A queue overflow regression checks that no DX command escapes.
* High. Five seconds per write could extend a shutdown indefinitely with a trickle reader. A six-second aggregate client drain deadline follows engine shutdown. Shutdown errors are reported. Loopback tests close idle clients, and an unread socket is isolated in the bypass benchmark.
* High. Queued upstream commands could disappear after a disconnect. The scoped upstream writer acknowledges completed writes to the engine. A primary history window now opens only on completed write. No automatic replay is attempted after a connection epoch change.
* Medium. A failed accept terminated all sessions. The accept loop retries with a short delay. Incoming lines can continue during writes. Login and setup now use explicitly different message types and a login prompt alone cannot trigger setup.

## 4. CPU, memory and benchmark reliability

* High. Calibration stored repeated route names per receiver and traversed overlapping windows repeatedly. Source lists are deduplicated. Monotone queues select the latest observation and highest priority GoCluster reference in each window. Training and selection reuse the same result.
* High. A new spot caused two full authority searches over every pending local. The engine now coalesces changes by frequency interval, band and calibration owner and checks deadlines. Expiry, reset and rollback invalidate cached eligibility. Checking a changed band still involves scanning candidate holds. The stress case with 512 unrelated pending locals handled 10,000 reports in 77.7 ms.
* Medium. Long suffixes could stay in all evidence stores. Parsed evidence omits the original payload, and incoming line bytes have an 8 MiB shared budget. A large-comment regression checks retention limits. Very long identifiers and pending payloads still consume memory proportional to their sizes.
* Medium. A completed transfer could miss both rate and latency targets. The benchmark now reports separate gates and checks each client against the ordered relay hash. The slow-client test requires one eviction. Tail bins extend beyond 65 ms and report an upper bound and overflow count.
* Remaining limit. A synthetic case placing 4,096 receivers on one call over 205 Hz took 3.28 s to fill and 1.06 s for 100 subsequent updates on this machine. All stored reference lists had exactly one unique source. A single extreme call population costs far more per report than the archived mixed-call traffic. The 10,000/s target applies to the recorded CQWW distribution.

## 5. Configuration and deployment

* High. An empty or malformed direction could become outbound. Empty strings and invalid types now fail. Null or missing directions use the documented default. JSON null for role or startup_commands is rejected.
* Medium. The old procedure lacked a check of the configuration and settings before stopping Python. The Rust --check-config option validates both offline. The proposed procedure preserves the Python installation and uses a separate unit and executable.
* Low. The build notes now record the tested compiler and provide separate macOS and Linux checksum commands. Native Linux x86-64, ARM64 and systemd tests remain outstanding until a suitable host is independently authorized.
