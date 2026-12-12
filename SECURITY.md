# Security model

Treat manifests, lockfiles, registry responses, redirects, archives and cache entries as untrusted. Protect credentials, project files, other projects and the integrity of installed bytes. Assume a trusted OS and user account. A malicious process with the same account can replace files outside Emerca’s control.

## M2 enforcement

Only public registry.npmjs.org over HTTPS is supported. rustls checks certificates with bundled roots. The client disables automatic proxy selection and automatic redirects. Every hop must keep the origin and omit user info, query and fragment. Four redirects maximum. Requests use identity encoding. Only HTTP 200 yields content. Metadata 404 means absence. HTTP 408, 429, 500, 502, 503, 504 and connection or header timeouts allow two retries with jitter. Retry-After above 30 seconds fails closed. Connect, read idle, request and overall header deadlines are 10, 20, 90 and 120 seconds respectively. Body interruptions require a fresh fetch.

Each document is limited to 8 MiB, with 64 MiB of cumulative registry input and at most 4096 names and 4096 versions per name. Parsed JSON can use considerably more memory. Each nonempty archive is limited to 256 MiB, checked against declared and streamed lengths. SHA-512 covers the entire HTTP entity. A lock may allow several SHA-512 digests. No archive parsing occurs. Matching a digest says nothing about archive structure or safe extraction.

Cache access assumes a private local user directory and cooperating writers with working filesystem locks. Never point the store at an attacker-controlled directory. File locks time out after five seconds of contention. The store syncs files before rename but does not guarantee directory durability across power loss. A missing blob must be downloaded again. Cache hits are always rehashed. The store has no global disk quota. A run can stage up to 32 × 256 MiB concurrently. No credentials, private registries, publisher signature verification or malicious same-account process isolation.

## Before fetching

- Bound input sizes, nesting and graph growth. Reject duplicate keys, invalid package components, unsupported schemes, embedded credentials and URL fragments. For M1 require one configured HTTPS origin, no query strings and a valid SHA-512 digest of 64 decoded bytes. Validate fixtures and locks identically.
- A lock pins bytes. It cannot establish publisher identity or prevent a compromised registry from lying on first resolution. Review source and digest changes in version control. Never repair a mismatch by silently updating the lock.
- Later, scope tokens to the configured registry origin and path. Check each redirect manually against an allowlist, prohibit TLS downgrade and strip credentials on origin change. Never log authorization headers, signed URLs or raw config. Isolate private cache entries by account scope without storing tokens in keys.

## Bytes and extraction

1. Limit compressed bytes while streaming to an exclusive private temporary file. Hash the actual tarball before gzip inflation. Disable transparent HTTP decoding for this path and reject unexpected content encodings. Verify length when supplied. Follow [SRI digest selection](https://www.w3.org/TR/SRI/) when multiple algorithms are enabled. Require a match in the strongest supported set with no weak fallback.
2. Rehash cache hits against the lock using the same open handle used for reading. Quarantine corrupt entries and fail with a redacted diagnostic. Publish only verified blobs. Interrupted downloads never become hits.
3. Extract into a new private directory. Require the expected package prefix and validate effective names after archive extensions. Reject traversal, absolute paths, backslashes, drive prefixes, alternate streams, reserved names, ambiguous aliases, duplicate destinations, links, devices and special files. Use directory-relative no-follow operations and exclusive creation. String prefix tests alone are insufficient.
4. Enforce actual expanded bytes, per-file bytes, entry count, path depth and time limits even when headers lie. Reject unsupported sparse files, malformed trailers and unexpected extra members. Strip ownership and privileged bits. Preserve only required executable permissions. Validate the extracted manifest against the selected identity and dependency metadata before use.
5. Never share writable file identities between projects and the cache. Cancellation must leave the previous project usable. Apply the [recovery protocol](ARCHITECTURE.md) only to recognized, contained paths.

## Execution and release gates

No lifecycle scripts by default. Report skipped builds. Any future opt-in must identify trusted packages and versions, exclude registry credentials from child environments and expose failures. Scripts can execute arbitrary code with user permissions. Environment filtering is not a sandbox.

Before enabling each boundary, define finite limits and test both sides. Include hostile fixture paths, duplicate keys, cyclic exhaustion, token leakage on redirect, cache races, truncated gzip, expansion bombs with bounded test sizes, disk-full and interrupted commits. Fuzz parsers and extraction in disposable directories. Review dependency licences, advisory reports and unsafe code before releases. Report suspected issues privately to maintainers without publishing secrets or live credentials.
