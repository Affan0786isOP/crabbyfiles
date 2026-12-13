# Contributing / Development Process
- Spec-driven: implement against docs/spec/BLUEPRINT.md + FEATURES.md.
- Every change: tests green (`cargo test`), clippy/fmt clean, tracker updated.
- No external crates. Std + OS APIs only.
- Commit style: `phase-N: imperative summary` with body explaining why.
- Verify UI work with screenshots + simulated interaction; verify perf vs budgets.
