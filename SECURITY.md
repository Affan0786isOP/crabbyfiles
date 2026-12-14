# Security policy

CrabbyFiles parses untrusted input (archives, images, PDFs, network
protocols) with hand-written parsers, so security reports are welcome
and taken seriously.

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
