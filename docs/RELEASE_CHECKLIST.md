# Release checklist

Run top to bottom for every release. Nothing ships with an unchecked box
unless the exception is written next to it.

## Version & docs
- [ ] Bump version in every `crates/*/Cargo.toml` and
      `packaging/windows/crabbyfiles.iss` (`AppVersion`) — they must match.
- [ ] Update `CHANGELOG.md` (move Unreleased → version + date).
- [ ] Update `docs/TRACKER.md` status table and log.
- [ ] README status/features still accurate; screenshots current.

## Quality gates
- [ ] `cargo test --workspace` green (record the count).
- [ ] `cargo fmt --check` and clippy clean (zero warnings).
- [ ] Parser fuzz suite passes (`crates/core/tests/fuzz_parsers.rs`).
- [ ] No new external dependencies (`Cargo.lock` contains only workspace crates).
- [ ] Budgets re-measured: binary size, idle RSS, cold start, 100k-folder scroll.

## Linux
- [ ] `cargo build --release` on a clean checkout.
- [ ] `packaging/linux/install.sh` installs to `~/.local`; app launches from
      the desktop entry; icon shows at all sizes; `--uninstall` removes cleanly.
- [ ] Smoke test: navigate, search, copy/paste, trash, rename, tabs, dual
      pane, dark mode, nearby-share dialog.
- [ ] X11 session verified; Wayland session checked (note limitations).

## Windows
- [ ] `cargo build --release` on Windows; app launches, navigates, copies.
- [ ] Inno Setup installer builds (`ISCC.exe packaging\windows\crabbyfiles.iss`).
- [ ] Install / upgrade / uninstall on clean Windows 10 and 11 VMs.
- [ ] Exe + installer code-signed; SmartScreen behavior checked.
- [ ] `.ico` embedded (exe resources + `SetupIconFile`).

## Cross-platform
- [ ] Nearby sharing between a real Windows and Linux machine (PIN match,
      file + folder transfer, wrong-PIN rejection).
- [ ] Settings persist across restarts on both OSes.
- [x] License: MIT, `LICENSE` at repo root; include it in installers/zips.

## Updates & signing
- [ ] Release signing seed generated offline and backed up; only the
      public key is in the binary (`UPDATE_PUBLIC_KEY`).
- [ ] Manifest signed with `build_signed_manifest`, artifact SHA-256/size
      match the published binaries, manifest + artifacts served over HTTPS.
- [ ] Update path smoke-tested: previous version checks, downloads,
      verifies, restarts into the new version; tampered manifest refused.
- [ ] `docs/PRIVACY.md` still accurate (no new data leaves the machine
      without an opt-in documented there first).

## Publish
- [ ] Tag the release commit (`vX.Y.Z`) with clean git history.
- [ ] Attach binaries/installers + checksums (SHA-256) to the release.
- [ ] Push to GitHub (public repo: crabbyfiles/crabbyfiles).
- [ ] CI green on the release commit (fmt, tests, zero-deps, native
      Linux/Windows/macOS artifacts).
- [ ] GitHub Release: tag, per-OS artifacts (Windows zip = exe +
      crabby_shell.dll + LICENSE), SHA-256 checksums, honest
      known-limits + unsigned-build note in release notes.
- [ ] Signing status stated: unsigned until Authenticode/Developer ID
      certs exist; never imply signed when not.
