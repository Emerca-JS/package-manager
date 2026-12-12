# Working on Emerca

M2 registry tests run against local HTTPS by default. Keep the public npm smoke test and release benchmark opt-in as described in [BENCHMARKS.md](BENCHMARKS.md). Preserve the acquisition boundary until M3 is requested.

Emerca-JS/package-manager is a Rust project for the planned `emerca` CLI. Preserve the AGPL-3.0 licence, existing content and unrelated working changes.

- Check Git status and [milestone scope](plan.md) first. M0 is documentation only. Start implementation only when requested.
- Read the [architecture](ARCHITECTURE.md), [compatibility contract](COMPATIBILITY.md) and [security model](SECURITY.md) before changing behavior. Document important decisions, rejected trade-offs and schema changes alongside the change.
- Keep one Cargo package initially. Prefer reviewed libraries over custom parsers or codecs. Justify dependencies, native build requirements and unsafe code with concrete evidence.
- Keep graph decisions deterministic. Separate fixture resolution from I/O and placement. Never weaken integrity, TLS, path checks or script policy for a benchmark.
- Once Cargo exists, use the pinned toolchain and repository CI commands. Initial checks are `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings` and `cargo test --locked`. Add focused regression fixtures and run native filesystem tests on each supported OS.
- For documentation changes check local links, source attribution, scope and `git diff --check`. Inspect untracked files separately. Distinguish proposals from measured results using the [benchmark protocol](BENCHMARKS.md).
- Report checks run and remaining gaps. Do not commit, push, publish or deploy without explicit authorization.
