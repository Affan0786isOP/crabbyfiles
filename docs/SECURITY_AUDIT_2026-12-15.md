# Security audit — 2026-12-15

Scope: dependency policy, crypto/TLS, nearby sharing, archive
extraction, plugin WASM sandbox, update-manifest signing, tracked-file
secrets scan, `SECURITY.md`. Audit only; no code changed. State audited:
pre-release v0.1.3, unsigned, working tree as of 2026-12-15 (other
in-flight changes present; findings cite file paths, not line numbers
where churn is likely).

`cargo audit` was **not run locally**: `cargo-audit` is not installed in
this environment and installing it needs network. CI runs
`cargo audit --deny warnings` on both lockfiles (`.github/workflows/ci.yml`),
so advisory status rests on the last green CI run, not this audit.

## Top risks, ranked

### 1. High — Hand-rolled TLS 1.3 + X.509 + P-256/RSA/CMAC still production

Migrated to audited pure-Rust crates (step 1, done): SHA-2/HMAC/HKDF,
AES-GCM, ChaCha20-Poly1305, X25519, Ed25519 (`verify_strict`), exact
pinned in `crates/foundation/Cargo.toml`, own code kept as labeled
`reference` modules with dual-run tests. That part is in good shape.

Still ours in the shipped path: TLS 1.3 client
(`crates/foundation/src/tls.rs` + `tls_client.rs`, ~4.4k lines), X.509
chain building (`verify.rs`, ~1.7k), P-256 ECDH/ECDSA (`p256.rs`),
RSA verify, AES block/CMAC/CCM (`aes_reference.rs`, re-exported as
production for SMB). Documented gaps in `tls_client.rs`: no revocation
(CRL/OCSP), no name constraints, no certificate policies, no SCTs;
roots only from a PEM bundle / `$SSL_CERT_FILE` (no Windows/macOS native
root-store loading, so trust behavior diverges by platform or fails
closed where no bundle exists); EOF without `close_notify` reads as
clean EOF (truncation risk for callers that don't check
`received_close_notify`); TLS 1.2 refused (availability, not security).

The rustls replacement is correctly quarantined: `crates/tls-rustls`
excluded from the workspace, own lockfile, empty stub by default,
`prototype` feature only, `default-features = false` + `custom-provider`
so aws-lc-rs/ring cannot sneak in, CI tree check proves no C provider
is built. But the provider (`rustls-rustcrypto 0.1.0-pre.0`) is a
pre-release that says do not use in production, so the switch is
genuinely blocked, not just pending. Until it lands, every HTTPS/WebDAV
connection and the update channel depend on unaudited TLS/X.509.

Fix: keep step 2 as the top security priority; gate criteria already in
`docs/RUSTLS_PROTOTYPE.md` (non-prerelease or reviewed own glue, native
root stores, real-server sweep). Interim: fuzz `verify.rs`/`tls.rs`
parsers in CI, and migrate `p256`/`rsa`/`cmac`/`ccm` crates (already
named follow-ups) to shrink the own-crypto surface before TLS lands.

### 2. High — Unsigned releases; update trust overridable by environment

Update design is sound: Ed25519-signed canonical-JSON manifest, HTTPS
only (loopback HTTP exception, enforced after redirects), SHA-256+size
checked at download and re-hashed before replace, executable-magic
check, no downgrades, user-initiated install, 256 MiB cap
(`crates/core/src/update.rs`, `docs/UPDATES.md`).

But: `UPDATE_PUBLIC_KEY` is `None`, no update server, and releases are
unsigned — users have no authenticity check beyond the download site.
Worse, `crates/app/src/update_ui.rs` (`configured_with`) lets
`CRABBY_UPDATE_PUBKEY` **override** the pinned key, and
`CRABBY_UPDATE_URL`/Settings override the manifest URL. Today that is
the developer mechanism; once a real key is pinned, anyone who can set
environment variables for the process (launcher script, shortcut,
parent process) can silently repoint update trust to their own key and
server. Env control usually implies code execution already, so this is
defense-in-depth, not a standalone exploit — but a pinned key that an
env var can replace is not pinned.

Fix: before pinning the production key, make env/Settings overrides
inert when `UPDATE_PUBLIC_KEY` is `Some` (or compile them out of
release builds). Generate the signing seed offline per `docs/UPDATES.md`,
pin the public half, and treat code signing / SignPath reapplication as
the release-trust track.

### 3. Medium — Archive extraction: lexical slip check, no size caps

Good: one shared `safe_join` (`crates/core/src/archive.rs`) used by ZIP,
TAR, 7z, RAR, and single-file wrappers; rejects absolute paths, drive
letters, `..`, empty names; ZIP symlink entries rejected, TAR
symlink/hardlink/device/fifo entries skipped, RAR link entries never
created; slip tests exist.

Gaps:
- `safe_join` is purely lexical. A pre-existing symlink/junction inside
  the destination (or a TOCTOU swap during extraction) is followed by
  `create_dir_all`/`fs::write`, writing outside `dest`. Extracting into
  a fresh folder is safe; extracting over an existing tree is not
  fully contained.
- Windows-specific names not rejected: NTFS alternate data streams
  (`file:stream` as a component), reserved device names (`CON`, `NUL`,
  …), trailing dot/space components.
- No decompression-bomb caps: no total-uncompressed-size, entry-count,
  or ratio limit in ZIP extraction; `read_zip_entry` inflates fully in
  memory before checking the declared size; TAR sparse entries call
  `set_len(entry.size)` uncapped on extraction. A small archive can
  fill disk or RAM. (7z/RAR have header/count caps; TAR in-memory read
  caps at 2 GiB, extraction does not.)

Fix: canonicalize `dest`, verify each created path's parent chain stays
under it (or open with no-follow semantics per component); reject
`:`/reserved/trailing-dot components on all platforms; add total-size
and entry-count budgets with a user-facing error, checked against
declared sizes before inflating.

### 4. Medium — Plugins: default-grant capabilities, own WASM interpreter

Sandbox mechanics are solid: own interpreter (`crates/ui/src/wasm.rs`)
with 50M fuel, 64 MiB memory, 1M table, depth 256, module-size caps;
unknown imports fail to load; host calls re-check capabilities
(`crates/ui/src/plugin_wasm.rs`); entry path cannot escape the plugin
folder; grants intersected with manifest requests.

Policy gap: with no `grants.toml`, a plugin is granted **everything its
manifest requests** (`load_one`: `None => manifest.permissions.clone()`),
and `init` runs at load. That includes `fs.read` — whose `read_dir`
accepts any absolute path, not just the current folder — plus
`shell.open` on any path and `clipboard.write`. "Installing is consent"
is documented in `docs/PLUGINS.md`, but there is no first-run prompt
showing what was granted, and a plugin dropped into the folder by
another program runs with full requested caps at next startup. The
interpreter also type-checks at runtime rather than validating at load,
so sandbox soundness rests entirely on the interpreter's runtime
checks (no `wasmi`-class audited runtime; adoption is on the watch
list in `docs/DEPENDENCY_AUDIT.md`).

Fix: first-load consent prompt listing requested capabilities (persist
grants on approval; default-deny until approved), scope `fs.read` to
the current folder or a granted root, and keep `wasmi` re-evaluation
on the release checklist.

### 5. Medium — Nearby sharing: 6-digit PIN is the weak link (acknowledged)

Strong parts: Noise-style `XXpsk0` (X25519 + ChaCha20-Poly1305 +
SHA-256, now on dalek/RustCrypto primitives), PSK mixed before the
first message so a wrong PIN fails before metadata leaks, static-key
TOFU pinning with loud `KeyMismatch`, v1 plaintext rejected, OS RNG
with hard failure (no weak fallback), identity secret file written
owner-only on Unix, per-file SHA-256 as second integrity layer.

Residual risk, honestly documented in `crates/core/src/nearby.rs`: a
6-digit PIN stretched with 50k iterated SHA-256 is offline-guessable
from a captured handshake (fast hash, 10^6 space); only a PAKE fixes
this. No attempt rate-limit/lockout or PIN expiry was found in the
core — mitigations are the short-lived PIN and receiver accept prompt,
which live in UI flow. The pairing QR carries the PIN in plaintext
(`pairing_payload`), so a photo/screenshot of the QR is a credential.
TOFU auto-accept is opt-in per device; `trust()` silently replaces a
pinned key for the same device name when the user accepts, so the
warning UX carries the whole impersonation defense. The Noise framing
is own-code, not `snow`.

Fix: rate-limit + expire PINs in core (not just UI), consider a longer
PIN or PAKE (`snow` watch item), warn in UI that the QR contains the
PIN, and never auto-accept on first contact.

### 6. Low — Dependency policy: exemplary, two CI hardening gaps

Verified mechanically for this audit: main `Cargo.lock` has exactly 42
external crates and the CI allowlist names all 42 at exact versions —
no unlisted, no stale entries. Direct deps are only the 7 crypto
crates in `foundation`, exact-pinned (`=x.y.z`), `default-features =
false`, minimal features, no `getrandom`; ADR 0002 justification +
allowlist + `cargo audit --deny warnings` in the same CI job; prototype
lockfile separately allowlisted with a built-tree check excluding
ring/aws-lc-rs/cc. `libc` is present only as target-specific
transitive metadata via `cpufeatures`.

Gaps: GitHub Actions are tag-pinned, not SHA-pinned
(`actions/checkout@v5`, `dtolnay/rust-toolchain@stable`,
`taiki-e/install-action@v2`, `cachix/install-nix-action@v27`,
`actions/upload-artifact@v4`) — a compromised tag runs in CI with the
repo token (mitigated: `permissions: contents: read`). No
`cargo-deny`-style license/source check in CI; license review is
documentary. Exact pins mean security fixes require deliberate bumps —
good for review, but nothing alerts when a pinned crate gets an
advisory between pushes; `cargo audit` only runs on push/PR.

Fix: SHA-pin actions; add a scheduled (weekly) `cargo audit` run for
both lockfiles; optionally `cargo-deny` for licenses/sources.

### 7. Low — Secrets scan of tracked files: clean, `.gitignore` thin

Pattern scan (filenames + content patterns, values never printed) over
all 353 tracked files: no AWS/GitHub/Slack token patterns, no tracked
`.env`/credential files. Private-key headers appear only in test
fixtures: `crates/tls-rustls/tests/fixtures/{rsa,ecdsa}-key.pem`
(documented test-only, localhost leaves), embedded test keys in
`crates/core/src/sftp.rs` tests, and a dummy PEM in a
`tls_client.rs` parser test. One generic secret-assignment hit is a
hardcoded test password in `sftp.rs` tests. Nothing here needs
rotation.

Gap: `.gitignore` has no `.env`, `*.pem`, `*.key`, or credential
patterns, so a future real key dropped in the tree would be one
`git add .` from publication. Add ignore patterns (with an exception
for the test fixtures) and consider a CI secret-scanning step.

### 8. Low — `SECURITY.md`: good scope, thin process

Strengths: honest about hand-written parsers and remaining own
crypto/TLS, names in-scope classes (parser crashes, archive traversal,
nearby pairing, TLS/SSH/SMB, update bypass), private vulnerability
reporting first, no-telemetry disclosure.

Missing: supported-versions statement, expected response/acknowledgement
time, safe-harbor language for good-faith research, fallback contact if
GitHub private reporting is unavailable, and credit/embargo practice.
For a pre-release this is proportionate; fill in before 1.0 / Show HN,
when report volume and distro-packager scrutiny arrive.

## Other observations

- ~582 `unsafe` mentions across crates (mostly platform FFI); no crate
  uses `#![forbid(unsafe_code)]`. Consider forbidding it in
  `foundation`/`core` parser code where FFI isn't needed, so new unsafe
  there is a deliberate, reviewed act.
- Release profile uses `panic = "abort"` — parser bugs crash rather
  than unwind; acceptable for a desktop app, and crash logs stay local.
- Hand-written parsers (archives, images, PDF, SMB, SSH, DNS/mDNS) are
  the largest fuzzing surface; `docs/DEPENDENCY_AUDIT.md` already
  sequences image-decoder adoption (png/jpeg/gif) as step 3. Keep
  fuzz targets for archive/network parsers in CI as formats are added.

## Recommended fixes, priority order

1. Land TLS step 2 (rustls + pure-Rust provider) once provider/root-store
   gates clear; meanwhile migrate `p256`/`rsa`/`cmac`/`ccm` and fuzz
   TLS/X.509 parsers in CI.
2. Before pinning an update key: make `CRABBY_UPDATE_PUBKEY`/URL
   overrides inert in release builds with a pinned key; generate seed
   offline; pursue code signing.
3. Archive extraction: symlink-aware containment, Windows name
   rejection, total-size/entry-count caps checked pre-inflation.
4. Plugins: first-load capability consent prompt, default-deny until
   approved, scope `fs.read`.
5. Nearby: core-level PIN rate-limit/expiry; PAKE or longer PIN on the
   roadmap; QR-contains-PIN warning.
6. CI: SHA-pin actions; scheduled `cargo audit` for both lockfiles.
7. `.gitignore` secret patterns + CI secret scan.
8. `SECURITY.md`: supported versions, response time, safe harbor,
   fallback contact before 1.0.
