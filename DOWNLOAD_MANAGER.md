# EMERCA Download Manager (EDM)

**Status:** Design baseline for implementation  
**Target:** Rust-first, cross-platform, independent package-transfer subsystem  
**Parent project:** EMERCA package manager

## Purpose

EDM is the durable transfer engine used by EMERCA. It manages package and artifact downloads independently of npm metadata, dependency resolution, installation layout, and user interface.

The package manager submits immutable artifact requests (canonical source candidates, expected size when known, and one or more accepted integrity digests). EDM schedules, transfers, checkpoints, verifies, and publishes the resulting bytes into the existing content-addressed store.

The terminal UI and any future graphical client are consumers of EDM's event/control API. Rendering must never own network, retry, checkpoint, or integrity logic.

## Scope and non-goals

### In scope

- A persistent download queue and scheduler.
- Concurrent, bounded HTTP streaming.
- Pause, resume, cancel, retry, and restart recovery.
- HTTP Range-based continuation with representation validation.
- Per-download and global progress, speed, queue, and state reporting.
- Content deduplication by verified digest.
- Configurable source ordering: edge cache first, then configured origin.
- SHA-512 verification before publishing bytes.
- A versioned local WebSocket control and event protocol.
- A terminal progress dashboard with a stable non-TTY fallback.
- Bandwidth, concurrency, priority, and per-host limits.
- Deterministic tests for interruptions, races, corruption, and recovery.

### Explicitly out of scope for this milestone

- Building or operating EMERCA's own package registry.
- Building CDN, object-storage, or edge infrastructure. EDM only defines and consumes configurable source endpoints.
- Publishing packages.
- Archive extraction, `node_modules` placement, and lifecycle scripts. These remain installation-engine work.
- Sending archive bytes over WebSockets.
- Replacing npm's package manifest or dependency resolver.

## Architectural boundaries

```text
                 Package manager / lockfile
                           |
                    Artifact requests
                           v
+------------------------------------------------------+
|                    EDM Core                          |
|                                                      |
|  Queue -> Scheduler -> Transfer coordinator         |
|                         |                            |
|             +-----------+-----------+                |
|             |                       |                |
|        HTTP transport         Source selector        |
|             |                 edge -> origin         |
|             v                       |                |
|       Range / retry /                |                |
|       cancellation                   |                |
|             |                       |                |
|             +-----------+-----------+                |
|                         v                            |
|                 Temporary partials                   |
|                         |                            |
|             checkpoint + SHA-512 verification        |
|                         |                            |
|                         v                            |
|             Existing content-addressed store        |
|                                                      |
|  State/event bus <----------------> Control service  |
+------------------------------------------------------+
             |                         |
       Terminal UI              Local WebSocket API
```

The existing resolver remains synchronous and transport-independent. The package-manager adapter converts its locked package records into EDM artifact requests. EDM does not parse `package.json`, choose versions, or mutate the lockfile.

## Core data model

An artifact request should contain:

- A stable logical job ID.
- A canonical artifact identity, preferably the normalized accepted SHA-512 digest set.
- Ordered source candidates with an explicit source class (edge or origin).
- Expected byte length when trusted metadata supplies it.
- Accepted integrity digests.
- Priority and optional per-job bandwidth limit.
- A non-secret registry/source scope for cache isolation where needed.

Do not put credentials, signed URLs, authorization headers, or secrets in persisted job records, event payloads, logs, or cache keys. Resolve credentials at request time from a credential provider.

Separate a user-visible job from a physical transfer. Several jobs requesting identical verified bytes should subscribe to one transfer and receive independent state/progress notifications. The store remains the authority for whether a blob exists: a completed job is not proof of a valid cache entry.

## Download state machine

Allowed transitions:

- `queued -> resolving_source -> connecting -> downloading`
- `downloading -> paused -> queued` (resume)
- `downloading -> verifying -> completed`
- `connecting|downloading -> retry_wait -> queued`
- Any non-terminal state may become `cancelled` or `failed`.
- `completed`, `cancelled`, and `failed` are terminal for that job. An explicit retry creates or requeues a job under documented semantics.

State transitions must be validated centrally. The UI cannot invent or directly mutate internal state.

Pause is cooperative: stop accepting new response bytes, close the response, flush and sync the partial file, persist a checkpoint, then report `paused`. Resume revalidates the remote representation before appending. Cancel stops the transfer and removes its partial/checkpoint by default; it must never remove an already verified shared blob or another job's partial. A separately specified "keep partial" option may be added later.

## HTTP transfer and resumability

HTTP/HTTPS carries artifact bytes. WebSockets carry commands, snapshots, and progress events only.

For a resumable transfer:

1. Write into a unique private partial file on the same volume as its eventual staging/publish path.
2. Persist the current durable byte offset and a strong ETag (preferred) or another explicitly supported representation validator.
3. On resume, send `Range: bytes=<offset>-` and `If-Range` using the saved validator.
4. Append only when the server returns `206 Partial Content` and `Content-Range` starts at the exact requested offset and describes a consistent total length.
5. If the server returns `200`, the validator changed, the range is malformed, or the representation cannot be proven identical, discard/restart the partial rather than append.
6. Handle `416 Range Not Satisfiable` only after checking the remote length against the local offset; otherwise restart safely.
7. Enforce response-size, total-size, idle-timeout, overall-deadline, and retry limits for both fresh and resumed transfers.

A weak ETag is not a valid `If-Range` validator. If a source does not provide a usable validator or does not support ranges, restart from byte zero after interruption. Do not claim resumability for that source.

Checkpoint consistency is more important than write frequency: sync the partial bytes before atomically persisting an offset that claims those bytes are durable. On recovery, compare checkpoint offset with actual file length and re-hash the existing prefix; never serialize a live SHA-512 implementation's internal state as trusted data.

Segmented/multi-range downloads are a later optimization. They may only be enabled for sources that prove stable representation identity and support correct range semantics. The first implementation should deliver reliable single-stream pause/resume before adding parallel segments.

## Scheduler and resource controls

- Global maximum active transfers, configurable by the user.
- Per-host active-transfer limits to avoid overloading a registry or edge.
- Bounded queues and bounded in-flight buffers; no unbounded archive buffering in RAM.
- Priority scheduling with FIFO ordering within equal priority.
- Deduplication of identical integrity identities across concurrent requests.
- Global and per-job bandwidth limits using a fair token-bucket policy.
- Retry with bounded exponential backoff and jitter; respect bounded `Retry-After`.
- Cancellation and shutdown must drain workers safely and leave recoverable checkpoints.
- A job must not hold a filesystem/store lock while waiting on the network.

Adaptive concurrency and segmented transfers should be driven by measurements, not enabled speculatively.

## Edge-cache and origin selection

EDM supports an ordered list of immutable artifact sources. The intended policy is:

1. Try a configured edge cache using a digest-addressed immutable object key.
2. Verify the returned bytes against the lockfile's expected digest.
3. On a cache miss or recoverable edge failure, try the configured registry/origin source.
4. Publish only verified bytes to the local content-addressed store.

An edge endpoint is a byte-delivery optimization, never an authority for package identity. The lockfile digest remains authoritative. A digest mismatch must be recorded as a source-integrity failure; quarantine the temporary bytes and do not publish them. A policy may try the trusted origin after recording the edge failure, but must not silently downgrade or rewrite the expected digest.

Source origins, redirects, and credential scopes must be explicit allowlists. Never forward registry credentials to an edge or a different origin by default. Do not permit HTTPS-to-HTTP downgrade. Do not accept arbitrary redirect hosts.

This milestone defines the client interface only. It does not create an edge network, object store, registry, or CDN.

## Persistent job journal and crash recovery

Persist versioned job/checkpoint records under a dedicated per-user cache namespace, separate from the content-addressed blob namespace. Records contain only non-secret metadata: job ID, artifact identity, source identifier (not a signed URL), partial-file identifier, durable offset, validator, expected length, retry state, priority, and timestamps needed for expiry.

Writes use a unique sibling temporary file, flush/sync, and atomic replacement. Validate schema versions and every recovered path. Never trust a path read from a checkpoint: derive paths from an internally generated ID and verify containment under the private cache root.

At startup:

- Load and validate recoverable jobs.
- Remove only abandoned temporary files that no active session owns.
- Check partial file length against the checkpoint.
- Re-hash the existing prefix before resuming.
- Revalidate source representation with Range/If-Range.
- Requeue resumable jobs; mark unrecoverable records with an actionable reason.
- Never treat a partial file as a cache hit.

The existing session-lock pattern in `src/store.rs` should be reused or generalized so concurrent EMERCA processes do not delete one another's active partials.

## WebSocket control and event API

The WebSocket is a local control plane, not a data plane. It enables the CLI, terminal UI, and a future UI client to observe and control a running manager without coupling to the transfer implementation.

Initial message families:

- Client -> server: `hello` (protocol version + authentication), `subscribe`, `snapshot_request`, `pause`, `resume`, `cancel`, `set_limits`, `set_priority`.
- Server -> client: `hello_ack`, `snapshot`, `job_created`, `state_changed`, `progress`, `speed`, `retry_scheduled`, `source_changed`, `verification_result`, `job_error`, `job_completed`.

Every message has a protocol version, message ID, and typed payload. Progress events are coalesced/rate-limited; state transitions and terminal events must not be dropped. A reconnecting client obtains a fresh authoritative snapshot rather than assuming it received every event.

Security requirements:

- Bind only to loopback for the initial local service; no public listener.
- Authenticate with a high-entropy per-session capability token stored with restrictive OS permissions.
- Validate the WebSocket Origin/Host and protocol version.
- Do not expose credentials, signed URLs, local absolute paths, or raw HTTP headers in events.
- Bound frame size, message rate, subscriptions, and connected clients.
- Authorize each command against the local session token.
- Shut down the control listener when the manager exits unless an explicitly managed daemon mode is introduced.

A local WebSocket service is useful only while a manager process is alive. Persistent job records provide crash recovery; a later daemon mode can keep the manager alive independently of a single CLI invocation.

## Terminal UI

The transfer engine emits typed events and snapshots. The terminal UI is a separate adapter.

The existing `src/terminal.rs` already provides a live, width-aware stderr progress line, quiet mode, verbose messages, aggregate byte rate, retry count, and verified/cached totals. Preserve its low-overhead non-TTY behavior and evolve it rather than replacing it with a heavyweight UI framework.

The richer terminal view should display:

- Overall queue progress and verified completion count.
- One row per active/selected job: package/artifact, state, bytes, percentage when total is known, speed, source, and retry count.
- Queued, paused, failed, and completed job counts.
- Aggregate transfer speed and current concurrency.
- Clear distinction between downloaded, resumed, and cache-hit bytes.
- Actionable error text without secrets.

Interactive controls (pause, resume, cancel, priority, concurrency) must call the same command API as any other client. Keyboard handling and rendering must not block transfer tasks. When stderr is not a TTY, emit stable plain-text summaries; `--quiet` emits no progress; `--verbose` emits per-job transitions. Do not require an interactive terminal for CI.

No separate desktop GUI is assumed in this design. A future GUI can consume the same versioned WebSocket protocol without changing EDM.

## Proposed Rust module boundaries

Keep the existing M1/M2 modules working while introducing explicit boundaries:

```text
src/
  acquisition.rs          # temporary compatibility adapter, then retire/migrate
  download/
    mod.rs
    model.rs              # request, job, state, snapshot, event types
    scheduler.rs          # queue, priority, concurrency, per-host limits
    manager.rs            # lifecycle, deduplication, state transitions
    transport.rs          # HTTP streaming, Range, validators, retry
    checkpoint.rs         # durable journal and recovery
    source.rs             # edge/origin source selection and allowlists
    control/
      mod.rs
      protocol.rs         # versioned request/event messages
      websocket.rs        # loopback server and authenticated sessions
  store.rs                # existing SHA-512 content-addressed store
  terminal.rs             # UI adapter over typed events/snapshots
  registry.rs             # npm metadata provider and artifact adapter
```

Avoid a big-bang rewrite. First extract the current acquisition path behind a small transfer/store interface, preserving its existing tests and public CLI behavior. Then introduce job identity and scheduler state, persistent checkpoints, resume, source selection, and WebSocket control in separate steps.

## Dependency policy

Reuse the current Rust stack where possible: Tokio, Reqwest, Bytes, Serde, SHA-512, and the existing filesystem store. Add a WebSocket implementation (for example, `tokio-tungstenite`) and only the minimal supporting crates after checking their current compatibility, feature flags, MSRV, and licence. Add terminal input/rendering dependencies only if required for interactive controls; retain a dependency-light non-TTY renderer.

Do not add a dependency solely for a feature that can be implemented safely with existing primitives. Update `Cargo.toml`, `Cargo.lock`, toolchain constraints, and CI together.

## Implementation sequence

### EDM-0 — Contracts and extraction of boundaries

- Add typed download request, ID, state, snapshot, and event models.
- Put current acquisition behind a manager/transport interface without changing behavior.
- Keep current `fetch`, `--offline`, `--jobs`, quiet, and verbose behavior passing.
- Document source policy and state transition invariants.

### EDM-1 — Queue, scheduler, and controls

- Implement bounded priority queue, global/per-host concurrency, cancellation, and in-flight digest deduplication.
- Add pause/resume command semantics in-process.
- Emit typed, coalesced progress and reliable state events.
- Add bandwidth limits.

### EDM-2 — Durable resumable transfers

- Add partial-file and checkpoint journal.
- Implement Range/If-Range validation, safe restart behavior, retry, and crash recovery.
- Add fault-injection tests for interruption at each write/checkpoint boundary.
- Preserve verified-store publication and quarantine behavior.

### EDM-3 — Edge/origin sources and WebSocket control

- Add explicit source candidates and origin allowlists.
- Implement edge-first/origin-fallback policy with digest verification.
- Add authenticated loopback WebSocket server and versioned protocol.
- Test reconnect snapshots, command authorization, malformed messages, and shutdown.

### EDM-4 — Terminal dashboard and package-manager integration

- Upgrade the terminal adapter to show per-job state and useful aggregate metrics.
- Add interactive controls through the same command interface.
- Adapt the current npm lock graph into artifact requests.
- Preserve CI-friendly quiet/plain-text modes.
- Benchmark memory, throughput, resume overhead, and scheduler fairness.

Archive extraction and `node_modules` installation remain the next separate milestone after EDM acceptance.

## Acceptance criteria

EDM is not complete until all of the following are demonstrated:

1. Existing M1/M2 resolver, registry, fetch, offline, and integrity tests still pass.
2. Two jobs with the same expected digest share one physical transfer and both receive correct terminal states.
3. A paused job resumes from the correct byte offset after both an in-process pause and a process restart.
4. A changed ETag, invalid Content-Range, unsupported Range response, or mismatched total length causes a safe restart, never a corrupt append.
5. A crash between partial-file sync and checkpoint replacement cannot make the checkpoint claim bytes that are not durable.
6. Interrupted, truncated, oversized, or digest-mismatched content is never published to the verified store.
7. Edge cache misses and recoverable edge failures fall back according to explicit source policy; digest mismatches are visible and never silently accepted.
8. WebSocket clients can reconnect, obtain a correct snapshot, and issue authorized pause/resume/cancel commands.
9. WebSocket control cannot bind publicly, leak credentials, or accept unbounded messages.
10. Terminal UI remains responsive while transfers run; non-TTY, quiet, and verbose behavior remains deterministic.
11. Concurrency, per-host limits, and bandwidth limits are enforced under load.
12. Native CI covers Windows, Linux, and macOS, including filesystem locking, partial cleanup, and atomic checkpoint replacement.

## Design principles

- Correctness before throughput.
- Durable checkpoints before claiming resume support.
- Verify before publish.
- HTTP for bytes; WebSockets for control and events.
- The digest, not the source URL, defines immutable artifact identity.
- UI is a client, never the owner of transfer state.
- Registry infrastructure is deferred; source interfaces must not require us to build it now.
- Keep M1/M2 working and migrate incrementally.

Implementation status — The CLI now checkpoints strong-ETag responses with known sizes at 1 MiB intervals and on a drained interruption. Retrying the command validates If-Range, ETag, source, HTTP status and Content-Range. A rejected range restarts the transfer. SHA-512 is recomputed including the saved prefix. The terminal reads transfer and installation events directly. Persistent scheduling, interactive queue commands, edge routing and WebSocket service remain open.
