# Performance investigation

## M2 Windows observations

Rust 1.98.0 release, Windows build 26300, Intel i5-1155G7. [Procedure and raw samples](BENCHMARKS.md). Median / nearest-rank p95 in milliseconds over 30 measured blocks per run.

| Scenario | A | B | C |
| --- | ---: | ---: | ---: |
| Cold 4 MiB, one job | 145.84 / 219.31 | 430.17 / 535.24 | 330.65 / 429.68 |
| Cold 4 MiB, four jobs | 61.76 / 79.07 | 283.50 / 449.68 | 203.89 / 300.83 |
| Warm offline 4 MiB, four jobs | 8.68 / 11.42 | 8.79 / 12.51 | 9.15 / 11.82 |
| Eight packages sharing 512 KiB | 28.54 / 33.53 | 57.02 / 98.87 | 50.19 / 69.45 |
| SHA-512 4 MiB | 7.70 / 12.26 | 7.21 / 9.92 | 7.03 / 9.95 |
| Write and sync 4 MiB | 7.65 / 12.68 | 217.24 / 332.54 | 147.89 / 204.36 |

Each run completed with 569 HTTP requests over four connections including seed and warmups. Each duplicate sample used one request. Each offline sample used zero. Run C delivered about 19.6 MiB/s through verified publication with four jobs versus 12.1 with one. SHA-512 alone reached about 569 MiB/s. Observed process peak working sets were 27.0, 27.0 and 27.4 MiB from PeakWorkingSet64 polled at 25 ms including the server, fixtures and control buffers. Short final peaks may be missed. The storage control varied substantially. No process-tree CPU profile, isolated streaming baseline, remote latency model, adaptive concurrency evidence or comparative install ranking is available.

Downloads use a four-message queue per worker, a 64 KiB buffered writer and incremental SHA-512. Backpressure bounds queued chunks. Explicit job counts avoid speculative adaptive tuning. As reviewed in [RESEARCH.md](RESEARCH.md), [Bun](https://bun.com/docs/pm/global-cache) caches unpacked packages and [pnpm](https://pnpm.io/symlinked-node-modules-structure) shares files from content-addressed storage. Emerca M2 reuses compressed archives across projects and pays a rehash on every warm acquisition. File-level sharing and placement remain outside this benchmark.

## Further investigation

Optimize verified installs. Track elapsed time from process start through successful publication, peak process-tree memory, total CPU, transfer bytes and filesystem work together. Stage durations can overlap. Use critical-path traces rather than adding concurrent spans.

| Hypothesis | Baseline and experiment | Evidence and downside |
| --- | --- | --- |
| Repeated requests dominate wide graphs | Compare full fixture resolution with memoization and validated lock replay | Range evaluations, distinct metadata reads, peak bytes per node. Keys must include policy and source. |
| Registry latency dominates cold installs | Reuse one connection pool, coalesce requests, negotiate abbreviated install metadata with full JSON fallback | Requests per unique package, connection count, 304s, bytes and tail latency. Split authenticated scopes. |
| Warm installs repeat decompression | Compare verified compressed blobs with a verified extracted index | Inflate CPU, index checks, cache growth and small-file reads. Reject reuse if edits escape detection. |
| Inflation blocks network progress | Stream verified files through bounded blocking workers. Compare Rust and native gzip backends on identical archives. | CPU per expanded MiB, queue wait and resident memory. Include malformed streams. |
| File creation dominates warm runs | Compare independent copy with volume-supported copy-on-write clone and directory batching | Files per second, metadata operations, allocated blocks and mutation isolation. Include cross-volume fallback. |
| Too many tasks increase contention | Sweep network, CPU and disk limits independently, then retest promising combinations | Queue depth, open handles, peak memory and p95. Watch small projects and slow disks. |

## Scheduling rules

Keep M1 single-threaded. Later use an async HTTP driver with global and per-origin permits, bounded channels and a byte budget for buffers. Queue file handles or paths instead of entire archives. Acquire capacity before spawning work. Release network permits before waiting on extraction. Keep blocking filesystem and CPU work off the async executor. Cap outstanding files and temporary disk usage separately.

One producer owns each in-flight key. Waiters share success or error. Remove failed entries so a future request can retry. Bound retries of idempotent transient failures by attempt count and elapsed time, honor Retry-After within the deadline and use jitter. Never retry integrity failures as transient errors. Cancel pending work on fatal errors, join workers and clean owned staging.

Start with ordinary owned records. Profile allocation before interning names or replacing data structures. Adopt a change only after the [benchmark protocol](BENCHMARKS.md) shows a repeatable benefit without a correctness, security or unexplained resource regression. Record negative results.
