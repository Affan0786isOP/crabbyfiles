# ADR 0002: Pure-Rust dependencies, own engine

Status: Accepted (2026-12-14). Supersedes ADR 0001
("No dependencies above the OS").

Implementation update (2026-12-14): migration step 1 (crypto
primitives — `sha2`/`hmac`/`hkdf`, `aes-gcm`, `chacha20poly1305`,
`x25519-dalek`, `ed25519-dalek`, exact-pinned, default-on behind
the existing internal APIs) has landed, with the CI
zero-dependency check replaced by the named-crate allowlist +
`cargo audit` in the same commit, as required below. "Zero
dependencies" is therefore no longer claimed anywhere; the story
is "pure Rust, own UI engine, audited pure-Rust crypto — no C, no
frameworks." Details and remaining steps:
`docs/DEPENDENCY_AUDIT.md`.

## Context

ADR 0001 (std-only, everything hand-written including TLS 1.3,
X.509, and crypto) gave CrabbyFiles its identity: tiny binary,
identical behavior on Windows/Linux/Mac, no supply-chain surface.
It also created the project's top adoption objection, raised by the
first external reviewer: hand-rolled TLS/X.509 assumes major
maintenance and security risk, and reviewers, enterprises, distro
maintainers, and signing bodies (SignPath Foundation declined us on
visibility/trust grounds) weigh that heavily. Purity is not the
product; a trusted, polished, identical-everywhere desktop is.
System76's COSMIC shipped a Rust desktop by depending on crates
(iced, Smithay, wgpu). We keep our engine — that is the identity —
and stop hand-rolling the parts where audited code is the trust.

## Decision

Dependency policy v2:

- **Pure Rust crates only.** No C/C++ FFI crates, no build scripts
  compiling native code, no vendored native libraries. OS APIs
  (Win32/COM, Cocoa, X11/Wayland/D-Bus) remain the platform, not
  dependencies, as in ADR 0001.
- **Own engine stays ours.** UI, renderer, text, layout, widgets,
  platform layer, and file-operation logic are written by us.
  No UI frameworks (GPUI, egui, iced), no wgpu, no webview/Electron.
  We collaborate with those ecosystems (`docs/ECOSYSTEM.md`); we do
  not depend on them.
- **Audited pure-Rust crates allowed where trust matters most:**
  TLS and cryptography first (rustls + rustls-webpki class;
  RustCrypto class: aes-gcm, chacha20poly1305, x25519-dalek, sha2),
  then other small, focused, well-maintained crates case by case.
- **Every dependency is justified in writing** (this ADR's bar:
  security/trust or correctness we cannot credibly match alone),
  pinned in `Cargo.lock`, license-checked (MIT/Apache-2.0/BSD class),
  and covered by `cargo-audit` in CI. Transitive trees are reviewed,
  not just direct deps; a crate that drags in a framework is out.
- **Our own implementations** (TLS 1.3, crypto, codecs) remain in
  tree as fallback/research and for offline verification, clearly
  labeled, fuzzed, and never silently preferred over the audited
  path for real network connections once migration lands.
- **CI enforcement:** until the first v2 dependency lands, the
  existing zero-external-dependency CI check stays. The commit that
  adds the first dependency replaces it with an allowlist check
  (named crates + versions) plus `cargo-audit`, in the same commit.
  (Done 2026-12-14 with migration step 1.)

## Consequences

- Story changes from "zero dependencies" to **"pure Rust, own UI
  engine, audited pure-Rust crypto — no C, no frameworks."** Docs,
  README, website, and posts must be updated as migration lands.
  (Migration step 1 landed 2026-12-14: "zero dependencies" is
  retired everywhere and must not be revived.)
- Binary grows modestly (rustls-class TLS ≈ 1–2 MiB); budgets in
  `docs/PERFORMANCE.md` are re-measured, not assumed.
- Supply-chain risk becomes real but bounded: few, pinned, audited,
  pure-Rust crates; `cargo-audit` + lockfile review on every bump.
- Contributor onboarding improves: standard crates in security code,
  our engine documented as the platform to learn.
- Migration order: TLS client path first, then crypto primitives
  behind existing internal APIs, keeping RFC-vector tests green
  against both implementations during transition.
