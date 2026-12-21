# Rust validation and performance

These are local measurements on an Apple M5, macOS 27.2.1, aarch64-apple-darwin, rustc 1.100.1 in release mode and Python 3.14.11. The source reference is ca55f41. No production connections were made. Host load, timing relative to UTC minute boundaries and CPU scheduling affect these results. This machine is different from matrigs.

## Verdict

The 10,000/s target passed with three healthy clients. The one-minute test generated and processed 600,000 reports. All clients received the same 1,932 selected lines, each matching the relay's ordered stream hash. The measured rate was 9,999.95/s, with 0.275 CPU cores and peak RSS of 129.2 MiB. Worst client p50/p95/p99/max latency was 0.233/0.767/7.734/20.300 ms. The internal processing distribution was 19/55/108/10,884 microseconds. The input queue reached 170 events, and the maximum client queue was four packets. The final marker arrived 0.108 ms after the sender finished. There were no disconnects, client errors or shutdown errors.

The final build's separate ten-second check with three clients used 0.169 cores and 85.6 MiB peak RSS. Each client received 1,738 lines with worst client p99 of 0.294 ms. The one-minute run and the rate sweep overlapped other local replay work. Treat these as individual observations. Capacity depends on workload and scheduling.

## Comparing the relays

Both processes consumed the same bundled 100,000-report CQWW sample in paced batches for ten seconds. Python used stress_replay.py. Rust used spot-collector-bench and a separate child process. The default Rust logger measures latency using a timestamp in the comment. The --exact-wire variant omits that tag. Both generate current UTC wire minutes. Selected totals can vary across a minute boundary. The original-clock archive comparison below tests equality deterministically.

| Target input/s | Python actual/s | Python CPU cores | Python peak MiB | Python received / expected | Rust actual/s | Rust CPU cores | Rust peak MiB | Rust received / expected |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1,000 | 1,000 | 0.165 | 74.2 | 744 / 744 | 1,000 | 0.046 | 34.5 | 744 / 744 |
| 2,000 | 2,000 | 0.344 | 89.0 | 937 / 937 | 2,000 | 0.069 | 56.5 | 937 / 937 |
| 5,000 | 4,999 | 0.907 | 126.9 | 419 / 1,287 | 5,000 | 0.160 | 78.4 | 1,287 / 1,287 |
| 10,000 | 5,802 | 0.998 | 143.4 | 1,738 / 1,738 | 10,000 | 0.261 | 81.9 | 1,738 / 1,738 |

Python disconnected its client in the 5,000/s run. At 10,000/s it drained the full workload in 17.237 s. The Rust exact-wire control processed 100,000 in 10 s using 0.295 cores and 82.3 MiB. Its client received all 1,740 lines. The 10,000/s comparison represents about 5.8 times fewer CPU seconds per input with exact wire format. The capped wall-clock speed ratio at that offered rate is 1.72. The [unpaced archive comparison](rust-archive.md) independently tests the 3x speedup target.

## Scaling and limits

A single healthy client received every selected line in the following sweep. A complete delivery can still miss the timing requirement. The duration gate allows 1% overrun and the p99 gate is under 20 ms for both arrival-to-fanout and timed clients.

| Offered/s | Processed/s | Cores | Peak MiB | Output lines | Fanout p99 ms | Client p99 ms | Pass |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | :--- |
| 10,000 | 10,000 | 0.261 | 81.9 | 1,738 | 0.417 | 0.480 | Yes |
| 15,000 | 15,000 | 0.386 | 106.8 | 1,867 | 3.027 | 0.691 | Yes |
| 20,000 | 19,999 | 0.481 | 108.4 | 1,898 | 196.535 | 307.535 | No |
| 25,000 | 24,999 | 0.651 | 106.6 | 1,906 | 34.085 | 4.242 | No |
| 30,000 | 29,822 | 0.675 | 105.9 | 1,911 | 60.044 | 0.984 | No |
| 35,000 | 34,998 | 0.911 | 112.3 | 1,914 | 72.535 | 89.535 | No |
| 40,000 | 37,152 | 1.258 | 107.8 | 1,918 | 66.535 | 84.535 | No |
| 50,000 | 31,641 | 1.390 | 118.0 | 1,925 | 101.535 | 872.535 | No |
| 100,000 | 31,693 | 1.400 | 108.1 | 1,960 | 105.535 | 885.535 | No |
| Unpaced | 33,240 | 1.399 | 109.7 | 1,914 | 103.535 | 877.535 | Saturation |

The 100,000/s test measured capacity under backpressure. TCP slowed the generator. The bounded input queue reached 2,048 and took 912 ms to finish after the sender returned. The downstream queue reached only two. CPU-heavy single-owner selection and upstream backlog are the bottlenecks here. High-rate tests repeat the bundled reports, so new selections become rare. For this reason the slow-reader test also exercises bypass.

### Three-reader sweep

After the Rust archive job finished, I repeated the tests with three readers and less background work. The Python archive replay continued. These rates are aggregate ingress. Each reader receives every selected output. The [machine-readable results](rust-benchmarks.csv) include all 34 completed runs, p50/p95/p99/max times, rates, memory, CPU, backlog and recovery.

| Offered/s | Processed/s | Cores | Peak MiB | Fanout p99 ms | Worst client p99 ms | Pass |
| ---: | ---: | ---: | ---: | ---: | ---: | :--- |
| 25,000 | 24,999 | 0.356 | 105.6 | 0.424 | 0.521 | Yes |
| 40,000 | 39,998 | 0.550 | 105.9 | 0.635 | 0.759 | Yes |
| 50,000 | 49,998 | 0.678 | 121.0 | 0.779 | 2.877 | Yes |
| 60,000 | 59,997 | 0.830 | 122.8 | 1.108 | 1.339 | Yes |
| 65,000 | 53,434 | 1.408 | 122.4 | 47.808 | 540.535 | No |
| 70,000 | 69,997 | 0.995 | 120.9 | 13.973 | 7.841 | Yes |
| 75,000 | 63,061 | 1.296 | 123.6 | 38.467 | 414.535 | No |
| 100,000 | 56,106 | 1.382 | 121.5 | 48.294 | 422.535 | No |
| Unpaced | 61,665 | 1.325 | 122.9 | 38.379 | 537.535 | Saturation |

The 65,000/s run briefly overlapped the tail of another overload test. The fastest passing ten-second run was 70,000/s. All tested rates from 20,000 through 60,000/s passed in this sweep, but the first sweep shows how badly p99 can degrade under contention. Use 10,000/s as the locally qualified load. The results do not establish sustainable server capacity. Both 100,000/s attempts fell short of real time even though they eventually delivered every selected line.

## Other workloads

* The busiest 566 reports from November 29 at 10:35:44 UTC were cycled at 10,000/s. All 44 selected lines arrived. Client p99 was 0.265 ms. This highly repetitive workload exercises suppression.
* Three independently paced cluster, RBN and GoCluster sockets at 10,000/s aggregate fed four clients. Each received the same 1,740 selected lines. Peak RSS was 95.1 MiB. Separate engine tests cover pending local corrections and delayed external evidence.
* The first five archive minutes at 5x pace produced 33,025 reports in 60 seconds. All 851 selected outputs arrived. The original second-level burst spacing was compressed. The separate historical comparison retains original clocks.
* The bypass test sent 100,000 lines to three healthy clients and one stalled reader. Exactly the stalled reader was evicted. Every healthy reader received all 100,000 in order. Final-build worst healthy-client p99 was 0.100 ms.
* At the user's request the two long stability runs were stopped early. The initial build had 57 RSS samples through 14:16, ranging from 97.2 to 123.6 MiB and ending at 114.0 MiB. The reviewed build had samples through 4:15. Cancellation closed the reporting pipes, so these runs have no final receipt or latency totals. The benchmark now handles a cancelled parent without panicking on that pipe. No 30-minute stability claim is made.

## Automated checks

The reference suite passed 184 tests and 27 subtests. The capture harness ran the original Python assertions and compared 15,755 events from 1,485 engine instances across 138 tests. The Rust suite passed 38 ordinary tests, the separately invoked capture comparison and both explicit stress cases. Cargo formatting, locked release builds, Clippy with warnings denied, Python compilation and offline checks of both shipped profiles and the loopback example succeeded.

## Profiling

The Python cProfile run on the first 50,000 November reports took 23.65 s under instrumentation. Group generation consumed 10.71 s inclusive and 5.51 s self time. The learning path, store maintenance and parsing were the other major costs. A ten-second macOS sample of the Rust archive process contained 7,875 stack samples. Hash writes accounted for 1,829 top frames, followed by key hashing, regex matching, comparisons, group generation and memory movement. The engine reuses the current reference choice, slides timestamp maxima, deduplicates contributing source names and keeps payloads out of general observation history. The tests in [the review report](rust-audits.md) document remaining extreme-population costs.

## Reproduce

From the repository root, build as in [rust.md](rust.md). These commands require no live feeds.

    python3 stress_replay.py 1000
    python3 stress_replay.py 10000
    target/release/spot-collector-bench 10000 --clients 3 --duration 60
    target/release/spot-collector-bench 10000 --exact-wire
    target/release/spot-collector-bench 10000 --peak
    target/release/spot-collector-bench 10000 --feeds 3 --mixed --clients 4
    target/release/spot-collector-bench 10000 --clients 3 --slow --bypass
    target/release/spot-collector-bench 25000
    target/release/spot-collector-bench 50000
    target/release/spot-collector-bench 100000
    target/release/spot-collector-bench 0
    cargo test -p spot-engine --release --locked stress:: -- --ignored --nocapture

Use --duration for seconds, --clients for healthy readers and --feeds for independent upstreams. The input rate is aggregate. Zero measures saturation. The default input is cqww-20261129-103544.txt.gz from the working directory. Supply --dataset with timestamp-free DX lines, optionally gzip compressed, or archive TSV. The generator loads the chosen sample into its own memory. Use a short excerpt for repeated high-density runs.

Read input_reports and output_reports for real workload counts. The raw processed and selected counters also include a terminating marker per feed. The marker lets the generator measure backlog recovery. Client counts exclude markers and periodic status lines. The relay reports CPU seconds divided by wall time, so one core equals 1.0. Latencies are microseconds. Processing includes filtering and fanout. Arrival timing begins at the decoded line and includes engine queueing. Client timing begins when the generator prepares a batch and ends at receipt. Exact-wire mode omits the client timer. Histogram bins are exact through 65,535 microseconds and use millisecond upper bounds thereafter. Complete requires matching per-client byte-stream hashes and counts, correct disconnect count and no client or shutdown errors. A positive-rate run returns nonzero on incomplete delivery or timing failure.
