## What and why

<!-- One logical change. Link the issue it fixes. -->

## Verification

- [ ] `cargo test --workspace` green
- [ ] `cargo fmt --all -- --check` clean
- [ ] Screenshots attached for UI changes (light + dark)
- [ ] Real hardware/OS tested (say which), or honestly marked untested
- [ ] `docs/TRACKER.md` + `CHANGELOG.md` updated

## Disclosure

- [ ] AI/agent assistance disclosed if used (what tool, what level:
      AI:R read / AI:W write / AI:X execute, see 0rwx.com)
- [ ] No new dependency, or pure-Rust justification + allowlist +
      audit per docs/adr/0002-pure-rust-dependencies.md
- [ ] Honest limits stated for partial/mock-tested work
