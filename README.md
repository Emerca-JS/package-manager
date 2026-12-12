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

The goal is to beat Bun, pnpm, npm and Yarn on representative installs while preserving npm behavior and package integrity. No performance results are available.

The [first milestone](plan.md) covers local resolution and frozen replay. Real downloads and installation come later.

- [Source review](RESEARCH.md) and [Rust architecture](ARCHITECTURE.md)
- [Compatibility contract](COMPATIBILITY.md) and [security model](SECURITY.md)
- [Performance hypotheses](PERFORMANCE.md) and [benchmark protocol](BENCHMARKS.md)
- [Contributor instructions](AGENTS.md)
