# Security policy

CrabbyFiles parses untrusted input (archives, images, PDFs, network
protocols) with hand-written parsers, so security reports are welcome
and taken seriously. Cryptographic primitives (SHA-2/HMAC/HKDF,
AES-GCM, ChaCha20-Poly1305, X25519, Ed25519, P-256 ECDH, AES block)
are audited pure-Rust
crates (RustCrypto/dalek), exact-pinned in `Cargo.lock`, allowlisted
in CI, and checked with `cargo audit` on every push
(`docs/DEPENDENCY_AUDIT.md`); our own implementations remain only as
labeled reference/fallback. TLS, X.509, RSA/ECDSA verification, and
the AES-CMAC/CCM constructions are still our code and in scope below.

- **Reporting:** use GitHub's private vulnerability reporting
  (Security tab → Report a vulnerability) if available, or open an
  issue describing the input class *without* attaching private files.
  We'll arrange a safe repro.
- **Scope:** parser crashes/memory issues, path traversal in archive
  extraction, nearby-sharing pairing/encryption, TLS/SSH/SMB client
  flaws, update-manifest verification bypass.
- **Please don't** test against other people's machines or shares.
  Local files and your own LAN only.

No telemetry is collected, so we can't detect issues remotely — your
report is how we find out. Thank you.
