# Emerca

**Engineered for execution.**

A Rust-first JavaScript and TypeScript package manager engineered for fast installations, efficient dependency resolution, minimal resource usage, and ecosystem compatibility. Part of the Emerca toolchain.

Emerca-JS/package-manager · CLI `emerca` · [AGPL-3.0](LICENSE)

## Windows installation and current scope

Run the per-user NSIS setup, then open a new terminal. Setup installs the CLI under `%LOCALAPPDATA%\Programs\Emerca` and registers it on user PATH. Remove it through Windows Installed Apps. Use Node.js for JavaScript scripts and packages declaring a Node engine. This build is unsigned.

```powershell
emerca --version
emerca doctor
emerca init
emerca add is-number@7.0.0
emerca add -D is-odd@3.0.1
emerca ci --offline --production
emerca ci --offline
emerca why is-number
emerca remove is-odd
```

Use `add` with one or more registry names and optional semver ranges. Bare names save a wildcard. The resolver picks the highest matching version, which can differ from a dist-tag. Use `update` to refresh all packages within declared ranges. Dependency edits can refresh unrelated pins and reformat JSON. The lock always includes development dependencies. Production installs filter the verified graph using `--production`, `--prod` or `--omit=dev`.

### Import a lockfile

Run `emerca import` in a project with exactly one supported source or name the file explicitly, for example `emerca import package-lock.json`. Then run `emerca ci`. The command preserves the source and refuses to replace an existing emerca.lock. It supports a limited single-root subset of npm lock and shrinkwrap v2/v3, pnpm lock v9, Yarn Classic v1 with SHA-512, and Bun text v1/v2. pnpm import fetches exact npm metadata to reconstruct ranges and verifies each pinned integrity. Unsupported layouts include multiple versions per name, aliases, workspaces, pnpm peer contexts, Yarn Berry and binary bun.lockb. Inspect migration results before adopting them.

### Terminal and recovery

Interactive terminals show installation phases, active transfers, bytes and estimated times where available. NO_COLOR selects compact output. Redirects use plain summaries. Use --quiet to suppress progress. Re-run the command after interruption to reuse eligible HTTP checkpoints. There are no interactive queue controls in this build.

### Building the Windows installer

Install NSIS 3 and run `./installer/build.ps1` from PowerShell. The script builds the release executable and writes the per-user installer under target/dist. The optional Compiler parameter accepts an absolute path to makensis.exe.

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

Projects share `Emerca/store/v1` under the OS user cache directory. Fetch stops at verified compressed bytes. Set `EMERCA_STORE` to an absolute private cache directory to override this location. Keep it outside node_modules. See [supported npm features](COMPATIBILITY.md) and [local measurements](PERFORMANCE.md).

- [Source review](RESEARCH.md) and [Rust architecture](ARCHITECTURE.md)
- [Compatibility contract](COMPATIBILITY.md) and [security model](SECURITY.md)
- [Performance hypotheses](PERFORMANCE.md) and [benchmark protocol](BENCHMARKS.md)
- [Contributor instructions](AGENTS.md)

## M3 · Installation

```text
emerca install
emerca install --offline
emerca install --jobs 4 --verbose
```

Run from the project root. Install replays a valid emerca.lock or resolves and creates one on a successful first install. Use `emerca resolve --registry` to explicitly refresh a stale lock. Offline mode requires a matching lock and every verified archive. Fetch and install share job and reporting flags.

Emerca owns the entire node_modules tree it creates. It refuses unmanaged trees. Move an existing tree aside before switching managers. An unchanged install verifies the tree in place. Modified files or extra entries can be replaced on reinstall. Leave .emerca-install and its staging or backup directories in place after interruption and rerun install. No lifecycle scripts run. Packages requiring builds may be unusable. See [M3 compatibility](COMPATIBILITY.md) and [installation measurements](BENCHMARKS.md).

## CLI and installation

Build with `cargo build --release --locked` or install locally with `cargo install --path . --locked`. Use the pinned Rust toolchain and install Node.js for JavaScript execution. Run from the project root.

- `init` creates a private package.json without replacing an existing manifest.
- `install` (default) uses an existing valid lock or resolves a missing one. `ci` and `install --frozen-lockfile` require a matching lock. Both preserve unmanaged trees. Acquisition accepts `--jobs 1..32` (default 8), `--offline`, and either `--quiet` or `--verbose`. Installation always skips lifecycle scripts and accepts `--ignore-scripts`.
- `cache path` prints the archive location. Set EMERCA_STORE to a dedicated absolute path to override it. `cache verify` checks only archives required by the current lock offline.
- `list` shows locked identities. `why NAME` prints incoming edges. `doctor` reports the configured store and checks Node.
- `run NAME` executes an explicitly selected root shell script. `exec PROGRAM [ARGS...]` launches a program directly. Child PATH starts with the project binary directory. Run only trusted code. Environment filtering is no sandbox.

Contributors should run `cargo fmt --check`, `cargo clippy --all-targets --locked -- -D warnings` and `cargo test --locked` with Node installed. The installation fixtures require no public registry.

### Run a local CLI

Use `emercax tsc --version`, `emerca x tsc --version` or `emerca exec tsc --version`. The runners search the nearest project and parent node_modules/.bin directories first. Windows uses EMERCA Node shims. An existing command on PATH is also accepted. When a command is missing or shadowed by a global package-manager shim, the runner can fetch a supported npm package and run its verified Node CLI from temporary storage in the current working directory. Bare names use latest. Use emercax --no-install PROGRAM for local-only execution. Exit codes propagate. Only run trusted packages.

### npm v3 layout replay

With no emerca.lock, an online install can use a matching package-lock.json v3. The schema 3 lock preserves npm package locations and exact records. EMERCA validates names, root declarations, dependency visibility, platform conditions and SHA-512 sources, and checks installed archive manifests. Frozen replay reads emerca.lock. Local links, workspaces and bundled dependencies remain unsupported. Automatic conversion only applies to install. Explicit import uses the narrower schema 2 migration described above. Dependency edits still require the original resolver.

### Local smoke projects

The local-projects directory is ignored. Interactive output uses incremental row updates and a compact final summary. Set NO_COLOR to use compact terminal mode. Redirected output remains plain text.

### Project scripts

Run `emerca run` to list package.json scripts. Use `emerca run dev`, `emerca run build` or another declared name. Shortcuts include `emerca dev`, `emerca build`, `emerca start`, `emerca lint` and `emerca test`. Forward arguments after the script name, optionally separated with --. For example, `emerca run dev -- --port 3100`. Only trusted scripts should be invoked. Simple local binary calls pass arguments directly. Compound shell scripts on Windows restrict extra arguments containing special characters. Project scripts never trigger the on-demand downloader.
