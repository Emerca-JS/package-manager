# npm compatibility contract

Target ordinary Node resolution through node_modules. Compare observable behavior with pinned npm and Node versions. The fixture column describes M1. Native CI and later acceptance gates are tracked separately.

| Area | M1 fixture boundary | Later acceptance test |
| --- | --- | --- |
| Manifest | One root, dependencies, optional overrides and explicit peers, scoped and unscoped registry names. Ignore descriptive fields. | Root devDependencies and production omission, optional override of same-name required entries |
| Versions | Exact, caret, tilde, wildcard, comparator sets, unions, hyphen ranges and explicit prereleases | Dist-tags resolved once and pinned, aliases preserve requested and real names |
| Graph | Shared nodes, incompatible versions, sibling or inherited peer providers and cycles | Resolve imports from each consumer, including peer-dependent instances and conflicting peer diagnostics |
| Registry | One configured HTTPS origin with synthetic metadata, SHA-512 SRI and same-origin tarball URLs | Scoped registries, custom CAs, proxy, authentication, cache validators and approved CDN redirects |
| Targets | No platform filtering | Preserve conditional edges in one portable lock, project os/cpu/libc and engines policy at install |
| Output | Emerca lock only | POSIX executable bits, Windows shims, CJS and ESM loads, clean and repeated installs |
| Builds | No execution | Explicit trusted builds, native addons, ordering and failure propagation |

Reject unsupported dependency-affecting features in M1 with field, package and spec context. This includes automatic peer provisioning, overlapping peer and regular declarations, root dev dependencies, overrides, workspace declarations, bundled packages, platform constraints, tags, Git, file, URL and alias specs. Registry packages’ development dependencies are not runtime edges. Treat script text as inert data. Do not claim that a successful resolution implies a buildable package.

An optional request overrides a same-name dependency. Omit it only when the snapshot lacks a matching version. Once selected, its required subtree must resolve. Invalid metadata anywhere in the snapshot fails closed. Names use lowercase ASCII letters, digits, dots, underscores and hyphens, with an optional scope. Components start with a letter or digit and cannot end in a dot. An empty range means wildcard. Empty union branches, control characters and noncanonical exact versions are outside this subset.

## Test oracle

M2 supports npm public abbreviated or full version maps, scoped names with an encoded slash, and direct exact-version metadata. It checks package and version identity, permits extra npm dist fields and requires supported SHA-512 integrity and a canonical same-origin tarball for selected versions. Historical versions may lack SHA-512. Malformed identities and duplicate JSON keys still fail. M1 manifest restrictions continue to apply to selected records, including engines and platform fields. A higher unsupported match fails instead of silently downgrading. Registry snapshot resolution can exceed the document budget for large histories. The lock format and fixture behavior remain unchanged.

Use the [npm manifest reference](https://docs.npmjs.com/cli/v11/configuring-npm/package-json/) and [registry metadata examples](https://github.com/npm/registry/blob/main/docs/responses/package-metadata.md) to construct sanitized fixtures. For example, root requests a and b, a requests x@^1 and b requests x@^2. Verify each consumer sees its own major. Add a cycle back to a and a shared leaf to distinguish graph reuse from accidental flattening.

[Range vectors](tests/data/ranges.json) were generated with npm semver 7.8.5 maxSatisfying over the listed versions. [Invalid manifests](tests/data/invalid.json) and the graph fixtures are hand-written synthetic inputs. The zero digest is for declaration validation only. Include 0.x caret boundaries, prerelease exclusion, build metadata, invalid names and empty ranges. Pin npm CLI for installation comparisons using the same registry snapshot. Compare resolved edges and runtime imports, not directory order. Record intentional differences and minimize disagreements into regression fixtures.

Missing required peers fail, including at the root where no parent exists. An optional peer may be absent. An incompatible provider always fails. The nearest declared provider wins in each parent context. Automatic peer provisioning remains unsupported. Optional failures must never hide a required path or an integrity failure. Foreign lockfile import, workspaces, patches and Plug’n’Play are outside M1. Leave other managers’ files untouched.

## M3 installation subset

Install uses the M1 manifest subset and M2 registry policy, including explicit peers and optional misses. Direct names take precedence. Incompatible versions nest under consumers. Unsupported shadowing, peer layouts and executable collisions fail explicitly. No lifecycle scripts, automatic peer provisioning, platform projection or dev dependencies.

Support string bin declarations (using the unscoped name) and command-to-path maps. Commands use ASCII alphanumerics, dots, underscores and hyphens, excluding leading dots, device names and Node interpreter collisions. Targets must be regular archive files using portable relative paths and a supported LF Node shebang. Other interpreters, flags, directories.bin and ambiguous command names are rejected. POSIX sets mode 0755 on bin targets and makes relative .bin links. Windows emits .cmd and shell shims. No PowerShell-specific launcher.

Explicit root script execution does not include automatic pre/post hooks. Node ESM interop is tested by importing CommonJS fixtures.
Current CLI extensions supersede earlier milestone limits on root devDependencies and engines.node. See README for supported foreign lock subsets. The CLI does not support complete command, lifecycle or workspace parity with other managers.
Peer alternatives that are registry tags cannot satisfy a version check on their own. Numeric alternatives remain eligible. Supported npm v3 layouts can preserve nested versions and registry aliases during install.
