# Delivery plan

## M0 · Research and design

Deliver the source review, architecture, compatibility and security contracts, performance hypotheses, benchmark design and contributor guidance. No Cargo scaffolding, installer, publication or benchmark results.

## M1 · Deterministic resolution from local fixtures

The CLI and local tests are implemented. M1 now includes explicit peer validation and optional overrides. Cross-platform acceptance remains pending native CI.

1. Establish one Rust package with a pinned stable toolchain, declared MSRV, AGPL-3.0 metadata and native CI on Windows, Linux and macOS. Review the [library shortlist](RESEARCH.md).
2. Define typed manifest, fixture metadata and lock records. Check in synthetic positive and negative vectors with documented origins. Choose and document finite parser and graph limits.
3. Implement range selection and iterative graph construction, then canonical lock serialization and validation. Keep the fixture reader separate from resolution.
4. Expose `emerca resolve --fixtures <dir>` and `emerca resolve --frozen-lockfile` in a project directory. The first explicitly generates emerca.lock. The second validates and replays it without a fixture directory. Both report a stable graph summary on stdout and actionable errors on stderr.

### Acceptance criteria

- [ ] The [M1 matrix](COMPATIBILITY.md) passes, including scoped names, prereleases, incompatible majors, diamonds, self-edges and cycles. Range results match pinned npm semver vectors within the supported subset.
- [ ] Reordering input keys, registry versions and traversal scheduling produces identical lock bytes and graph summaries on all three native operating systems. Compare against one checked-in golden lock.
- [ ] Frozen replay succeeds with fixtures removed and network denied. It performs zero metadata reads and leaves the lock byte-identical. Tests compare every reconstructed edge with the resolved graph.
- [ ] Missing or stale locks, unknown schemas, dangling or unreachable nodes, mismatched ranges, duplicate keys, invalid URLs, malformed SRI, unsupported specs and exceeded limits fail with nonzero exit and useful redacted context.
- [ ] Failed generation before replacement preserves the old lock. Fault-injection and competing-writer tests leave no partial lock. Neither command downloads archives, creates node_modules or executes scripts.
- [ ] Formatting, lint, unit, integration and CLI tests pass in the native matrix. Record tool versions and remaining incompatibilities. No install-speed claim is an M1 gate.

## M2 · Public registry and verified acquisition

Implemented registry resolution, direct version lookup, bounded concurrent fetch, per-user SHA-512 store, offline revalidation and terminal reporting. Windows local tests and an opt-in npm smoke test have run. Native Linux and macOS CI and interactive terminal checks remain open. See [benchmarks](BENCHMARKS.md). Adaptive scheduling awaits evidence. M3 has not started.

## M2.1 · EMERCA Download Manager (EDM)

The full download-manager architecture is specified in [DOWNLOAD_MANAGER.md](DOWNLOAD_MANAGER.md). This is the next implementation target, before archive extraction and project installation.

- **EDM-0 — Boundaries:** typed artifact/job/state/event models; move current acquisition behind a manager interface without changing behavior.
- **EDM-1 — Scheduling:** bounded priority queue, global/per-host concurrency, digest deduplication, cancellation, pause/resume controls, and bandwidth limits.
- **EDM-2 — Durable resume:** private partial files, atomic checkpoint journal, HTTP Range/If-Range validation, retries, and restart recovery.
- **EDM-3 — Sources and control:** explicit edge-cache/origin source policy, verified fallback, authenticated loopback WebSocket protocol, reconnect snapshots, and command authorization.
- **EDM-4 — UI and integration:** per-job terminal dashboard, interactive controls through the command API, package-lock adapter, and stable quiet/verbose/non-TTY output.

### EDM acceptance criteria

- [ ] Existing M1/M2 resolution, registry, fetch, offline, and integrity tests continue to pass.
- [ ] Duplicate artifact requests share one physical transfer.
- [ ] Pause/resume works both in-process and after process restart.
- [ ] Changed validators or invalid range responses cause safe restart, never corrupt append.
- [ ] Interrupted, oversized, truncated, or digest-mismatched bytes are never published.
- [ ] Edge/origin fallback follows explicit allowlists and verifies the lockfile digest.
- [ ] WebSocket reconnect returns an authoritative snapshot; only authenticated local clients can issue commands.
- [ ] Terminal UI remains responsive and CI-friendly; quiet, verbose, and non-TTY behavior remains deterministic.
- [ ] Global/per-host concurrency and bandwidth limits are enforced.
- [ ] Native CI covers Windows, Linux, and macOS, including recovery and filesystem-locking behavior.

## Milestone gates

| Milestone | Scope | Exit evidence |
| --- | --- | --- |
| M2 | Public registry client and verified blob store | Local HTTPS tests for redirects, bounded retries, concurrent deduplication, corruption, cancellation and offline misses |
| M2.1 | Persistent download manager, resumability, edge/origin selection, WebSocket control and terminal UI | EDM acceptance criteria above, fault-injection recovery tests, protocol tests and native CI |
| M3 | Safe extraction and physical installation of the M1 subset | Adversarial archive tests, consumer imports, mutation isolation and crash recovery on three OSes |
| M4 | Expand npm semantics and revise lock schema where necessary | Peer contexts, optional projection, tags, aliases, bins and dev dependencies pass differential fixtures. Migration or explicit rejection of older locks is tested. |
| M5 | Workspaces, private registries and trusted builds as separately reviewed features | Credential isolation, workspace identity and script policy tests before enabling each feature |
| M6 | Comparative evaluation and targeted tuning | Reproducible raw results for supported scenarios, resource trade-offs and regression checks |

Begin collecting local baselines as each stage lands. Revisit sequencing when correctness evidence warrants it. A compatibility failure blocks a speed claim for that workload.

## Integrated checkout status
The installer subset and frozen ci are available independently of the unfinished M2.1 controls. See README.md for supported commands.
The current worktree supports limited foreign import, package edits, production filtering, validated HTTP recovery and a per-user Windows installer. See README for limitations.
