# Reproducible benchmark protocol

Design only. No harness, runs or rankings exist. M1 can measure fixture resolution only. Cross-manager install comparisons wait for equivalent installation support.

## Freeze the experiment

1. Generate a versioned, redistributable fixture set. Save the generator commit, seed, manifests, exact tarballs, registry responses and SHA-256 inventory. Use fixed archive timestamps and ordering. Pin one available version per request for equivalent work. Use a separate multi-version suite for selection correctness.
2. Include a tiny ten-package chain, a thousand siblings sharing one leaf, a diamond with conflicting majors, a package of 10,000 small files and a large compressible payload paired with incompressible bytes. Add a pinned real application snapshot when redistribution permits. Keep peer, optional and native builds in separate suites.
3. Serve the same immutable snapshot on a dedicated local HTTPS registry with a trusted test CA. Log request counts, bytes and cache validators. Deny outside traffic. Run a separate controlled latency profile and record bandwidth, delay, loss and server resources. Never mix live registry timings into these results.
4. Record exact executable versions and hashes, Node, Rust toolchain, release flags, commit, configuration, environment allowlist, hardware, RAM, power policy, OS build, filesystem, free space, cache location and antivirus state. Keep normal security settings. Repeat separately on Windows NTFS, Linux ext4 and macOS APFS.
5. Generate each native lock outside timing against the snapshot. Save lock hashes. Verify each consumer resolves the same intended package versions and file contents. Report incompatible cases separately.

## Commands to validate against pinned versions

These are proposed harness invocations. Capture effective configuration and verify no script runs using a sentinel fixture. Disable unrelated audit, funding, telemetry and update traffic consistently. Keep integrity verification enabled.

| Manager | Fresh resolution | Locked clean tree |
| --- | --- | --- |
| Emerca (future) | `emerca install` | `emerca install --frozen-lockfile` |
| Bun | `bun install --ignore-scripts` | add `--frozen-lockfile` |
| pnpm | `pnpm install --ignore-scripts --no-frozen-lockfile` | replace last flag with `--frozen-lockfile` |
| npm | `npm install --ignore-scripts --no-audit --no-fund` | replace install with ci |
| Yarn Berry | `yarn install` with enableScripts and enableImmutableInstalls false | add `--immutable` |

Use Yarn nodeLinker=node-modules for physical tree comparisons. Report default layouts separately, including pnpm isolated linking. Record hardlink and clone use. Do not compare a loader-only result to a physical tree without labeling the distinction.

## Reset before each timed sample

| Scenario | Lock | Manager cache | Installed tree |
| --- | --- | --- | --- |
| Fresh | absent | empty | absent |
| Cold replay | pinned | empty | absent |
| Warm replay | pinned | restored from one successful seed | absent |
| No change | pinned | seeded | seeded |
| Incremental | prior lock | seeded | seeded, change one root request |

Use ordinary install for no-change and incremental cases, since npm ci removes the tree. Check no-change lock hashes afterward. Restore each manager’s isolated home, store and project state outside timing, preserving link topology. Empty manager cache does not imply cold OS pages. Label OS cache conditions explicitly. Run offline replay separately with network denied and verify zero requests.

## Run and report

Use three untimed practice runs and at least 30 measured randomized blocks per scenario and host. Each block runs each tool once in seeded random order. Reset after practice too. Predeclare deadlines and failure handling. Time process launch to exit with a monotonic clock. Validate lock stability, import probes, expected tree and sentinel after timing. Count failures and timeouts, keep raw rows and never credit incomplete work.

Capture process-tree CPU and sampled peak summed RSS or Windows working set at a fixed recorded interval. Disclose shared-page double counting and missed short peaks. Record logical and allocated storage separately, accounting for shared files. Run intrusive profilers separately. Archive redacted commands, fixture hashes, raw samples, order seed and analysis revision.

Report per-host median, p95, failure rate and paired elapsed-time ratios with 95% bootstrap intervals resampling blocks. Flag noisy tails. Repeat on a second session before making a claim. Publish workload-specific conclusions only, alongside memory and compatibility costs.
