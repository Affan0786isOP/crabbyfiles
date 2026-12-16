# Unmerged-branch + CI audit (2026-12-16)

Base: `main` 788fa4f. Branch: `suite/ci-integration`.
Scope: audit nine unmerged branches, cherry-pick only unique
valuable non-conflicting work, fix CI portability / fmt /
packaging drift. No merge to main, no push, no dashboard edit
in this slice. Pure-Rust audited-dependency policy unchanged;
no telemetry, no spending, no new dependencies.

## Method

For each branch: `git log main..<branch>`, merge-base,
ahead/behind counts, `git diff --stat <merge-base>..<branch>`,
per-file comparison against main (file size, share of the
branch's added lines already present verbatim in main),
symbol/feature spot-checks in main, and a
`git merge-tree` conflict probe. Every branch is a single
commit, 285-382 commits behind main, so a whole-branch
cherry-pick was never a candidate; the question was whether
any *content* survived only on the branch.

## Verdicts: all nine superseded, nothing cherry-picked

| Branch | Tip | Behind | Verdict / where it lives in main now |
| --- | --- | --- | --- |
| `batch/agent-terminal-task-editor-viewer` | 93ce37d | 352 | Superseded. All four `agent.rs` facades exist in main and are far larger (terminal 969 vs 704 lines, task-manager 1090 vs 612, text-editor 1276 vs 530, image-viewer 1323 vs 549) with host-issued confirmation tokens; the branch doc `docs/AGENT_API_TTEV.md` is the only file absent from main and its "confirmation is caller-asserted" caveat is stale (`docs/AGENT_API.md`, `docs/AGENT_API_MATRIX.md`, `docs/AGENT_MCP_HOST.md` cover this). Importing it would regress the security story. |
| `batchb/settings-missing` | a6d5059 | 352 | Superseded. Sound/Personalization/Power modules exist in main at roughly double size (5441/5198/5024 vs 1949/2610/2156 lines). `settings_classic.rs` (1902 lines) is absent by name but its job is done by `settings_control_applets.rs` (2780 lines, classic Control Panel/MMC registry). |
| `batchc/widgets-login-wm` | 59d881f | 352 | Superseded. All three crates are workspace members in main with larger model/agent/main files. Branch-only files are the pre-workspace duplicates (`chrome.rs`/`png.rs`/`time.rs` per crate, per-crate `Cargo.lock`) that `crabby-suite-ui` replaced; re-adding them would re-duplicate shared chrome. |
| `visual-glass-fix` | c44be0f | 382 | Superseded under a different name. The branch added `Theme::overlay()/overlay_page()`; main has `Theme::dialog_surface()/dialog_card()` in `crates/ui/src/theme.rs` (opaque in Glass, forced-opaque surface otherwise), used at 32 call sites across every file the branch touched plus newer ones (`explorer_depth.rs`, `views.rs`). No modal site in those files still paints `t.surface`. |
| `visual/explorer` | 9980c66 | 285 | Superseded. Command-bar/This-PC-capacity/richer-chrome work landed via later slices; main's `crates/app/src/main.rs` (5244 lines) plus `explorer_depth.rs`/`settings_depth.rs` carry the evolved version. Branch `icons.rs` (1281 lines) vs main (678) reflects icons moving to shared suite-ui glyphs, not lost icons. Screenshots on the branch predate the current gallery. |
| `visual/overlays` | eb5e194 | 285 | Superseded, and its own note says how: the per-crate `overlay_style.rs` copies (8 x 388 lines, absent from main) were explicitly "consolidate into suite-ui chrome once that slice lands". Main's `crabby-suite-ui/src/chrome.rs` (2180 lines) provides `draw_background`/`panel`/`panel_gradient`/`card`/`draw_os_header`; all eight overlay mains are larger in main. |
| `visual/settings` | f55f515 | 285 | Superseded. Main `crabby-shell/src/main.rs` is 7460 vs 5487 lines and `settings.rs` 6165 vs 4559, with the icon-rail/grouped-card design carried forward and density scaling added. Merge-tree probe conflicts in `main.rs`. |
| `visual/shell-desktop` | 9d0ea32 | 285 | Superseded. Desktop icons, centered taskbar and Start menu are in main's larger shell (7460 vs 5663 lines) with later density/customization work. Merge-tree probe conflicts in `main.rs`. |
| `visual/suite-ui` | dedda3e | 285 | Superseded. Main `chrome.rs` is 2180 vs 1588 lines and exports everything the branch added (`type_scale`, `draw_scrollbar`, `draw_window_controls` via `os`/`chrome`, `button_ex`/`BtnState`, gradient panels/cards) plus `a11y`/`density`/`os` modules the branch predates. 697 of its 801 added chrome lines are already verbatim in main. |

Recommendation: these nine branches are safe to delete once
the integrator confirms; they contain no unique code, only
older versions of work main already carries in evolved form.
Deletion was not done here (out of scope for this slice).

## CI / packaging findings and fixes

1. **Packaging suite was red on main (doc drift).**
   `python3 packaging/test-packaging.py` failed one check:
   `docs/DISTRO_INSTALLER.md` claimed 38 crabby-installer
   tests; `crates/crabby-installer/src/` has 48 `#[test]`
   (plus 5 end-to-end in `tests/dry_run_e2e.rs`, as the doc
   already noted). Fixed the count to 48 (the integrator landed the same
   fix on main as c0bcaaf during this audit; this branch
   was rebased onto it and keeps only the path-filter
   root-cause fix below).
2. **Root cause: packaging path filter hole.** The drift
   checker (`packaging/distro/check-doc-drift.py`, run via
   `validate-distro.sh` inside `test-packaging.py`) compares
   `docs/DISTRO.md` / `docs/DISTRO_INSTALLER.md` against
   `crates/crabby-installer/**`, but neither side was in
   `.github/workflows/packaging.yml`'s path filters, so the
   drift only surfaced on an unrelated packaging change.
   Added all three paths to both the push and pull_request
   lists (kept identical, as the test asserts) and added
   them to the required-coverage list in
   `packaging/test-packaging.py` so the hole cannot reopen
   silently.
3. **Formatting is clean.** `cargo fmt --check` passes on
   the workspace and on both excluded crates
   (`crates/tls-rustls`, `research/kernel`); no fmt churn
   needed. Note CI only fmt-checks the workspace +
   tls-rustls; `research/kernel` is intentionally not built
   by CI, and it is fmt-clean today.
4. **Portability already handled, verified not regressed:**
   `.gitattributes` pins `eol=lf` (Windows CRLF checkout
   guard) with binary types declared; shell scripts are
   mode 100755 in the index; Windows jobs use `pwsh` +
   `python` (not `python3`) where they run on
   `windows-latest`; workflow YAML parses; one macOS job
   only (runner-capacity lesson already documented in
   `ci.yml`); dependency allowlist + `cargo audit` gates
   unchanged.
5. **Known gap left as-is:** clippy is in
   `docs/RELEASE_CHECKLIST.md` and recommended in
   `docs/QA_MATRIX.md` but not in CI. Adding
   `clippy -D warnings` as a gate needs a full-workspace
   clippy run to prove it passes first; that was not
   claimed here, so no unverified gate was added.

## Verification (this branch, local Linux VM)

- `cargo fmt --check` (workspace, tls-rustls, research/kernel): clean.
- `python3 packaging/check-suite-catalog.py`: OK (40 rows).
- `python3 packaging/windows/validate-iss.py`: OK (static
  validation only; ISCC compile is the Windows CI job).
- `python3 packaging/test-packaging.py`: all checks passed,
  309 ok (was 305 ok / 1 failure before the drift fix; the
  +4 are the new path-filter coverage checks and the
  validate-distro pass). Also green standalone:
  `test_validate_iss.py` (13 tests), signing generator
  tests (5 + winget), `validate-distro.sh`.
- `cargo test -p crabby-installer`: 48 unit + 5 end-to-end
  passed, confirming the corrected doc count.
- Not run: full workspace test suite, Windows/macOS jobs,
  ISCC, QEMU ISO boot — those are CI / real-hardware proof,
  not claimed from this VM.
