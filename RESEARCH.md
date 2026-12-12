# Installer source review

These are selected release snapshots, not claims about every version. The links identify the files and symbols behind each observation. Product documentation describes behavior separately. No installer was timed.

## Bun 1.2.20

The Zig [install module](https://raw.githubusercontent.com/oven-sh/bun/bun-v1.2.20/src/install/install.zig) connects TaskCallbackContext, NetworkTask, PackageManagerTask and ExtractTarball. Network completion and archive work have distinct responsibilities. [Bun’s cache documentation](https://bun.com/docs/pm/global-cache) describes reuse of unpacked packages, hardlinks on Linux and Windows and clonefile on macOS.

Emerca should overlap independent requests and extraction with separate limits. A writable hardlink shares mutations with its cache entry. Start with independent copies and measure copy-on-write clones where supported. The Zig snapshot does not establish current implementation language or optimal worker counts.

## pnpm 10.15.0

[Core install](https://raw.githubusercontent.com/pnpm/pnpm/v10.15.0/pkg-manager/core/src/install/index.ts) attempts tryFrozenInstall before full resolution and integrates the headless installer. The [indexed importer](https://raw.githubusercontent.com/pnpm/pnpm/v10.15.0/fs/indexed-pkg-importer/src/index.ts) separates explicit clone, hardlink and copy modes from automatic fallback. The [store layout walkthrough](https://pnpm.io/symlinked-node-modules-structure) shows how files from content-addressed storage and symlinks encode dependency visibility. Its simple example excludes peer complexity.

Adopt a fast path with explicit lock validation. Separate archive identity from placement. File-level deduplication can save space across releases but costs index lookups and metadata operations. Measure overlap before committing to that index.

## npm CLI 11.5.2

Arborist’s [ideal tree builder](https://raw.githubusercontent.com/npm/cli/v11.5.2/workspaces/arborist/lib/arborist/build-ideal-tree.js) tracks peer sets and uses PlaceDep. [Reification](https://raw.githubusercontent.com/npm/cli/v11.5.2/workspaces/arborist/lib/arborist/reify.js) compares trees and groups mutations into steps with rollback handlers, including retirement of shallow nodes. A list of resolved versions alone cannot establish what Node will load or how to recover from interrupted replacement.

Use npm as a behavior oracle for placement fixtures. Validate the resulting import paths. Begin with whole-tree staging because incremental repair would require a reliable inventory of user edits and stale files.

## Yarn 4.9.2

[Project](https://raw.githubusercontent.com/yarnpkg/berry/%40yarnpkg%2Fcli%2F4.9.2/packages/yarnpkg-core/sources/Project.ts) separates descriptors from locators and handles virtual descriptors. [Cache](https://raw.githubusercontent.com/yarnpkg/berry/%40yarnpkg%2Fcli%2F4.9.2/packages/yarnpkg-core/sources/Cache.ts) tracks promises by locator hash, checksums and reference-counted ZipFS handles. The [install guide](https://yarnpkg.com/cli/install) distinguishes resolution, fetch, link and build. A ZIP-backed cache and a physical Node tree impose different work.

Share in-flight fetches while keeping peer-specific instances distinct. Measure Yarn’s default linker separately from its node-modules mode. Avoid imposing a runtime loader on Emerca users.

## Rust shortlist

These are evaluation candidates. Select versions, features, MSRV and licences at the milestone that needs them. Check advisories and build all three OS targets before adoption.

| Need | First choice and trade-off | Decision test |
| --- | --- | --- |
| Registry ranges | [node-semver](https://docs.rs/node-semver/latest/node_semver/) supports Node ranges. Cargo semver requirements have different grammar. Compare deno_semver if mismatches persist. | Differential corpus against npm semver, including invalid ranges |
| Manifest and lock | serde with serde_json and typed records. Ordered output costs sorting but avoids a bespoke binary codec. | Duplicate-key rejection, round trips, allocation profile |
| HTTP | Shared [reqwest client](https://docs.rs/reqwest/latest/reqwest/struct.Client.html) with rustls and Tokio. Lower-level hyper requires more transport policy code. | TLS roots, redirects, raw bytes, pooling and cancellation |
| Integrity | RustCrypto sha2 and base64 plus a reviewed SRI parser such as ssri | Strongest digest selection and malformed-input vectors |
| Archives | [flate2](https://docs.rs/flate2/latest/flate2/read/struct.GzDecoder.html) with Rust backend and [tar entries](https://docs.rs/tar/latest/tar/struct.Archive.html). Compare zlib-ng only if CPU dominates. | Member boundaries, expansion limits, native build cost |
| Files | std::fs, tempfile and a reviewed directory-relative API such as cap-std | No-follow semantics, replacement and contention tests |

Do not build a custom allocator, HTTP stack, inflater or version parser on the strength of a microbenchmark.
