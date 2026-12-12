# Emerca

**Engineered for execution.**

A Rust-first JavaScript and TypeScript package manager engineered for fast installations, efficient dependency resolution, minimal resource usage, and ecosystem compatibility. Part of the Emerca toolchain.

Emerca-JS/package-manager · CLI `emerca` · [AGPL-3.0](LICENSE)

## M1 · Offline dependency resolution

Build with `cargo build --locked` using the pinned Rust toolchain. Run the resulting `emerca` binary from a directory containing package.json.

```text
emerca resolve --fixtures <directory-containing-registry.json>
emerca resolve --frozen-lockfile
```

Generation replaces emerca.lock after validation. Frozen replay reads only package.json and emerca.lock. See the [sample project](tests/data/package.json), [fixture array](tests/data/registry.json) and [golden lock](tests/data/emerca.lock). Both commands print package and selected dependency counts. Missing optional requests and peer checks do not count as dependency edges.

## M2 · Public npm acquisition

```text
emerca fetch
emerca fetch --jobs 4 --verbose
emerca fetch --offline --quiet
emerca resolve --registry
```

Run in a project containing package.json, for example `{"dependencies":{"lodash":"4.17.21"}}`. Fetch validates and replays emerca.lock or resolves from npm and writes a new validated lock before fetching. A failed download leaves the lock available for retry. A stale or invalid lock stops the command. Use `resolve --registry` explicitly to refresh the lock without downloading archives. Offline fetch requires a valid lock and rehashes every required blob.

Use 1–32 jobs (default 8). Interactive stderr shows progress, active work, archive transfer rate and SHA-512 status. Redirected stderr carries plain summaries and retries. Use `-v` for package details or `-q` for errors only. Interrupt with Ctrl+C and rerun to reuse completed blobs. A quarantined entry requires an online retry.

Projects share `Emerca/store/v1` under the OS user cache directory. Acquisition stops at verified compressed bytes. There is no extraction, node_modules, linking or script execution. See [supported npm features](COMPATIBILITY.md) and [local measurements](PERFORMANCE.md).

- [Source review](RESEARCH.md) and [Rust architecture](ARCHITECTURE.md)
- [Compatibility contract](COMPATIBILITY.md) and [security model](SECURITY.md)
- [Performance hypotheses](PERFORMANCE.md) and [benchmark protocol](BENCHMARKS.md)
- [Contributor instructions](AGENTS.md)
