# Rust architecture

M1 implements resolution and lock replay. M2 adds registry access and acquisition in the same Cargo package. M3 installs from the same graph and blob store. The resolver stays synchronous and independent of the transport runtime.

## Data flow

1. The CLI selects project root, mode and registry policy. Manifest parsing validates names and classifies specs before any external work.
2. In resolve mode the graph builder asks for missing metadata by registry and package name. A fixture map answers in M1. Later the network scheduler can prefetch a frontier and return immutable records. Commit choices in sorted order independent of completion order.
3. Resolve each request to the highest satisfying version in that snapshot. Reject ambiguous equal-precedence candidates in M1. Memoize by name and original range within one fixed registry and policy. Register a selected artifact before visiting children so cycles become edges. Use an iterative queue and cap nodes, edges and input bytes.
4. Frozen mode validates the complete lock against root requests and policy, then reconstructs edges without metadata or version selection. A stale lock is an error. Offline mode separately prohibits network access, including missing tarball downloads.
5. Install replays or resolves, acquires verified archives, plans physical paths and checks or stages the tree. Builds remain disabled.

## Identity and lock schema 2

A request is a name and range. An artifact is a registry, real name, exact version, canonical tarball URL and integrity set. Reject conflicting records for one registry/name/version. An instance adds inherited peer bindings during graph validation. Several instances can use one archive. Paths and queue positions never identify artifacts.

The `emerca.lock` file is reviewable JSON. M1 stores schema and resolver policy versions, registry origin, sorted root edges and a packages map keyed by canonical name@version for the single registry. Each package records name, version, URL, integrity and dependency edges. Each edge joins a requests map to targets by dependency name. An absent optional target records a miss. Schema 2 replaces the proposed v1 before release because peer and optional declarations affect replay. Policy 1 rebuilds peer bindings from ancestor target maps, shadowing outer names with nearer providers. Visit each artifact and peer environment pair once. This avoids recursive keys in peer cycles. Multiple registries still require a schema change.

Canonical bytes use UTF-8 without BOM, compact JSON, recursively byte-sorted keys, stable string escapes, sorted integrity tokens and one final LF. Reject duplicate keys before map conversion. Exclude timestamps, credentials, cache paths, host details and transient IDs. Check supported versions, root equality, target names and range satisfaction, integrity syntax, URL policy, reachability and closure. Reject unknown fields in lock records. Frozen replay checks consistency, not whether a newer version exists.

On explicit lock generation serialize and validate before writing. Use an exclusive project writer lock, unique sibling temporary file, flush and sync, then platform-tested replacement. Preserve the previous lock on precommit failure. Frozen reads never rewrite. Lock-only generation is independent of installation.

## M1 implementation boundaries

The binary owns all filesystem access, including reading a single registry.json array, locking .emerca.writer with std::fs and persisting a synced tempfile. The library accepts byte slices. Input validation walks every JSON key with Serde, including ignored metadata. serde_json provides ordered JSON objects and a nesting limit below 128 containers. deno_semver handles npm grammar and matching. The semver crate enforces strict exact versions because npm-oriented parsers also accept loose input. url enforces canonical HTTPS URLs at https://registry.npmjs.org and base64 validates each SHA-512 token. anyhow adds CLI error context. No runtime transport or archive dependency is needed.

Limits per operation are 8 MiB per document, 4096 registry records or locked artifacts, 16384 effective requests including peers, and 65536 units of peer traversal work (one plus visible peer names per outgoing edge per visited context). Package names allow 214 bytes, versions and ranges 256 bytes and integrity strings 2048 bytes. Every fixture contains name, version and dist with tarball and integrity. The CLI checks the full serialized round trip before replacement. Frozen validation cannot establish the authenticity of a self-consistent edited lock.

## M2 acquisition

The shared graph driver takes a selection callback and memoizes target keys. The fixture adapter still validates every record. The registry adapter drives MetadataProvider on a Tokio runtime from synchronous code, fetching one immutable npm version map per name in deterministic traversal order. Only selected records need supported manifests and SHA-512. RegistryClient::exact provides independent pinned lookups. Metadata requests are serial. Online resolution and downloads share a reqwest pool with rustls and HTTP/2 support. The ring backend needs a native build toolchain. rcgen and tokio-rustls serve loopback tests only.

Each acquisition groups canonical integrity sets before scheduling bounded Tokio tasks. Cloned clients coordinate identical sets with weakly held async mutexes. Waiters check their own store and may retry after failure. Separate processes may duplicate network work. A bounded channel passes owned Bytes buffers to a blocking worker that hashes and writes once. Clean EOF, digest match and file sync precede publication. Dropping the async work closes incomplete streams. A worker already cleared to publish may finish a verified blob.

The lock is the durable package metadata index. The per-user store uses the directory tree itself as its digest index. Under Emerca/store/v1, sha512/ab/<remaining hex> identifies the blob, filesystem metadata gives size, and sibling .lock files coordinate readers and publishers. No mutable database or trusted verification flags can drift from blob contents. A session file protects tmp/part-* cleanup. Shared sessions coexist during fetch. An exclusive startup pass removes abandoned parts when no session is active. Digest locks cover revalidation and final same-volume rename only. Corruption moves to bad/. No automatic eviction.

The CLI consumes typed events on a separate renderer thread. terminal_size queries stderr on redraw. A single width-aware line avoids multi-line cursor control and the need for indicatif multi-progress state. Only verified cache hits or completed publications advance package counts. Several package identities may share a transfer.

## M3 installation and recovery

The library planner reserves direct names and traverses sorted edges breadth first. Hoist to the highest ancestor with matching peer context, stopping at conflicts. Reserve skipped slots so later edges cannot shadow an earlier decision. Reuse only identical locked targets. Keep names with omitted optionals local when needed. A final Node-style ancestor lookup checks every request, omission and inherited peer binding. Reject unsupported layouts, including conflicts with absent optional peers. Limits are 64 levels, 16,384 placements and 65,536 work units counting requests and visible peer bindings per outgoing edge.

The linker reopens each selected blob under its digest lock, rehashes it and rewinds the same handle. M2 acquisition also verifies hits. This extra read keeps the installation boundary independent of earlier cache state. flate2 verifies gzip in a bounded stream. tar supplies raw records and header checks. Emerca validates effective paths and creates files itself instead of delegating unpacking. The archive manifest must match the locked name, version and normalized requests. See [limits](SECURITY.md).

The shared store contains compressed archives only. Direct extraction to ordinary files provides copy isolation on every filesystem, including cross-volume installs. Hard links share mutations and modes. Package symlinks share mutations, change Node realpath lookup and can require Windows privileges. Reflinks could isolate writes but need an expanded source and volume support. Avoid that second cache and its integrity and eviction costs for now. POSIX command links are relative symlinks within the private tree. Windows uses shell and .cmd shims without link privileges.

For an existing managed tree the same traversal compares file bytes, expected directories, command links or shim contents and entry counts. A match skips staging and preserves the lock and tree. Differences trigger a clean rebuild. This still reads and decompresses archives and changed projects can temporarily use two trees.

The CLI holds .emerca.writer from recovery through installation. It persists .emerca-install with a generation nonce, intended lock digest and previous generation. Build in a private sibling .emerca-new-<nonce>, rename the previous managed tree to .emerca-old-<nonce>, rename staging into place and finally publish a newly generated lock if needed. A replay never rewrites its lock. A live matching generation and lock digest commit the transaction. Otherwise restore the backup on an incomplete swap. Cleanup verifies generation markers and removes them last. The next writer retries interrupted recovery. Unknown trees, links and ambiguous state stop publication. Readers may see a gap between renames. This covers process interruption, without promising power-loss durability or protection against concurrent external edits.

## Platform gates

| Host | Required coverage |
| --- | --- |
| Windows / NTFS | Drive and UNC paths, reserved names, case collisions, reparse points, sharing violations, executable shims and long paths |
| Linux / ext4 | Case sensitivity, executable modes, symlink containment, cross-device cache and limited file descriptors |
| macOS / APFS | Case and Unicode aliases, clone availability, executable modes and copy fallback |

Probe the actual volume. Use native paths internally and portable separators only in serialized data. No symlink privilege or clone support is required for baseline copies.

The commands module handles explicit root scripts and graph inspection. Frozen ci shares install's writer, recovery and staging path and requires lock replay before acquisition.
Schema 2 stays authoritative. Root development dependencies are combined before resolution. Production filtering walks reachable edges after full replay. Dependency edits journal both lock digests and a staged manifest fingerprint. Recovery finishes the manifest change after lock publication or restores the previous tree. Foreign import constructs registry records and requires canonical replay before publishing.
Schema 3 wraps an npm v3 packages map for exact nested placement. Replay reconstructs the active platform view, checks nearest visible providers, and uses the shared transfer, storage, extraction and transaction engines.
