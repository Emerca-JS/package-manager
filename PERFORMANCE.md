# Performance investigation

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
