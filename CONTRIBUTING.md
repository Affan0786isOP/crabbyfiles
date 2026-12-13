# Contributing to Unify Explorer

Thanks for looking. This project is spec-driven and deliberately
dependency-free; please read this before opening a PR.

## Ground rules

- **No external crates.** Shipped code uses Rust `std` + OS APIs only.
  If a feature needs a library, we write the subsystem ourselves from
  the spec (see `docs/adr/0001-no-dependencies.md`). PRs adding
  dependencies will be declined, however good the crate is.
- **Spec first.** Implement against `docs/spec/BLUEPRINT.md` and
  `docs/spec/FEATURES.md`. For anything non-trivial, open an issue
  first so the design is agreed before code.
- **Honest limits.** If something is partial, mock-tested, or untested
  on real hardware, say so in code docs and the PR description. We
  would rather ship a documented limitation than a silent one.
- **Parsers are attack surface.** Anything parsing untrusted bytes
  (archives, images, fonts, network, PDFs) must be bounds-checked and
  covered by mutation/truncation tests that never panic.

## Development

```sh
cargo test --workspace          # all tests green, zero warnings
cargo fmt --all -- --check      # formatting clean
cargo check --workspace --target x86_64-pc-windows-gnu
cargo check --workspace --target aarch64-apple-darwin
```

- UI work must be verified with screenshots + simulated interaction
  (Xvfb in CI-like environments) and checked in light + dark themes.
- Performance-sensitive changes: measure against the budgets in
  `docs/PERFORMANCE.md` (≤30 MiB idle, ≤300 ms cold start, 100k-file
  folders without UI freeze) and report numbers in the PR.
- Update `docs/TRACKER.md` and `CHANGELOG.md` with your change.

## Commits and PRs

- Commit style: `phase-N: imperative summary` with a body explaining
  why, not just what.
- One logical change per PR; tests included; no unrelated reformatting.
- Describe how you verified: tests run, screenshots, hardware/OS if
  you tested on real Windows/Mac/Wayland (especially valuable —
  most development happens on Linux).

## Reporting bugs

Use the issue templates. OS + version + steps to reproduce are the
minimum; crash logs live in the data dir under `crashes/`. Security
issues: please don't attach private files; describe the input class
and we'll arrange a safe repro.

## License

The project license is being finalized (see `docs/LAUNCH_PLAN.md`).
Until a LICENSE file lands, contributions are accepted under the
understanding they may be released under the project's eventual
open-source license; if that doesn't work for you, open an issue
before contributing code.
