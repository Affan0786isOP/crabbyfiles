# CrabbyFiles QA matrix

Audit date: 2026-12-15. Baseline: pre-release v0.1.3, working tree at
audit time (counts include in-flight, uncommitted crates
`crabby-task-manager` / `crabby-terminal`; re-count on the release
commit). This doc is the exit-evidence contract per area: a box is
only "done" when the named evidence exists, not when code compiles.
Companion: `docs/RELEASE_CHECKLIST.md` (per-release gates).

## Current coverage inventory

664 `#[test]` functions in the tree, 654 in the shipped workspace
(`crates/tls-rustls` is quarantined, excluded, own lockfile, 10 tests
run separately in CI). Only 2 `#[ignore]`d: a live-network TLS test
(`foundation::tls_client::live_example_com`, needs
`CRABBY_TEST_CONNECT_PROXY`) and a manual perf bench
(`core::opqueue::bench_parallel_copy_10k_small_files`). No coverage
percentage is measured anywhere (no llvm-cov/tarpaulin in CI), so
counts below are breadth, not line coverage.

| Crate | Tests | Notes |
|---|---|---|
| crabby-core | 204 | archives, index, nearby, net/SFTP/SMB, opqueue, parsers; + `tests/fuzz_parsers.rs` (3) |
| platform | 88 | X11/Wayland/Win32-COM/macOS, dbus, IME, single-instance; `windows.rs` itself 0 (covered via `windows_com`/`windows_mouse`) |
| foundation | 83 | crypto (+reference impls), TLS client, config, i18n, geometry |
| crabbyfiles (app) | 81 | network, terminal, properties, settings, migration; 0 in `features.rs`, `ops_ui.rs`, `plugins.rs`, `update_ui.rs`, `speedtest.rs`, `icons.rs` |
| render | 73 | painter, image codecs, PDF, GPU |
| ui | 58 | menu, widgets, wasm/plugin, AT-SPI |
| crabby-text | 40 | shaping, bidi, fallback; + `tests/text.rs` (8); 0 in `cff.rs`, `raster.rs`, `segment.rs` |
| crabby-task-manager | 10 | uncommitted at audit |
| crabby-terminal | 9 | uncommitted at audit |
| crabby-shell | 4 | verified green locally 2026-12-15 (`cargo test -p crabby-shell`, 4/4) |
| crabby-shell-dll | 4 | COM thumbnail/property handlers |

Integration tests are thin: only `core/tests/fuzz_parsers.rs` and
`text/tests/text.rs`. Everything else is unit tests beside the code.
There is no end-to-end test that drives the real app except the CI
GUI smokes below.

## CI inventory (.github/workflows/ci.yml)

Triggers: push to `main`, PRs, manual dispatch. Concurrency cancels
superseded runs per ref (a "cancelled" older run is expected, judge
the newest). Permissions: `contents: read`.

| Job | Runner | What it proves |
|---|---|---|
| Test (Linux) | ubuntu-latest | `cargo fmt --check`, full `cargo test --workspace`, dependency allowlist vs `Cargo.lock` (ADR 0002, exact pins), `cargo audit --deny warnings`, quarantined rustls prototype fmt+tests+allowlist+audit (one documented ignore, RUSTSEC-2024-0436) |
| Build (matrix) | ubuntu/windows/macos | release binary per OS uploaded as artifact; Windows also builds `crabby_shell.dll` |
| Test + GUI smoke (Windows) | windows-latest, 30 min timeout | full workspace tests, release build, `.github/scripts/windows-smoke.ps1` |
| Test + GUI smoke (macOS) | macos-latest (arm64), 30 min timeout | full workspace tests, release build, `.github/scripts/macos-smoke.sh` |
| Nix flake build | ubuntu-latest, 30 min timeout | `nix build .#crabbyfiles` incl. workspace tests in checkPhase; asserts installed layout (bin, .desktop, icons, LICENSE) |

Gaps vs `docs/RELEASE_CHECKLIST.md`: clippy is required by the
checklist ("zero warnings") but **not run in CI**; the Linux and
build-matrix jobs have no `timeout-minutes`; there is no Linux GUI
smoke (X11/Wayland launch is only ever verified manually/by
screenshot); no screenshot/golden-image comparison in CI; the build
matrix duplicates the Windows/macOS release builds already done in
the smoke jobs (see flake risks).

### GUI smoke: what is actually asserted

Windows (`.github/scripts/windows-smoke.ps1`, hard asserts, exit 1
on any failure): PE subsystem == GUI (no console window), process
alive, window title contains "CrabbyFiles", alive at 30 s and 60 s
(RAM working-set/private logged at ~5/30/60 s, not asserted),
synthetic double-click using the exact `WM_LBUTTONDOWN/UP/
WM_LBUTTONDBLCLK/UP` sequence opens a folder (title change asserted;
this is the regression test for the real-hardware 3-click bug),
single-instance (second launch leaves exactly 1 process). Tab "+"
click is evidence-only (screenshot hash diff logged, not asserted,
because tab count is not observable externally). Screenshots at 4
stages uploaded as the `windows-smoke` artifact even on failure.

macOS (`.github/scripts/macos-smoke.sh`): hard asserts are only
process alive, alive at 30/60 s (RSS logged), single-instance.
Window title (System Events) and screenshots (`screencapture`) are
soft/best-effort because runner sessions often deny
Accessibility/Screen Recording. On early exit it captures crash
reports (`.ips`) and attempts an lldb backtrace. There is no
synthetic click/double-click test on macOS.

## Flake / false-red risks

1. **Two macOS jobs per run (live risk).** The build matrix and the
   macOS test+smoke job both need a `macos-latest` arm64 runner.
   On 2026-12-15 a run went red solely because the second macOS job
   was never acquired (hosted-runner capacity) while all code jobs
   passed. Fix: one macOS job per run — upload the macOS (and
   Windows) release artifact from the test+smoke job that already
   builds it, keep a Linux-only build job. (A branch implementing
   exactly this, `ci-repo-fix`, existed at audit time; land it
   rather than re-deriving.) Same logic removes the duplicate
   Windows build.
2. **Timing/sleep-based tests.** The opqueue race was fixed, but
   the area remains sleep-adjacent (`opqueue.rs` test sleeps,
   `index.rs` 1 ms sleep, `nearby_net.rs` 120 ms sleep). Any new
   sleep-based assertion needs a poll-with-deadline, not a fixed
   sleep, and a note here when it flakes once.
3. **COM/global-state tests.** Precedent: "Fix flaky shell-dll COM
   test: serialize object-creating tests" (5154e3e). New
   shell-dll/platform tests touching process-global state must
   serialize the same way.
4. **Single-instance tests** depend on unique socket/named-pipe
   keys per run (fixed once in 1ec47a2); parallel CI jobs or a
   leaked process on a self-hosted runner would false-fail them.
5. **Smoke click coordinates** are layout constants (sidebar 232,
   content top 134, row height 36, tab width formula) scaled by
   DPI. Any toolbar/tab layout change silently breaks the Windows
   double-click assert — update `.github/scripts/windows-smoke.ps1`
   in the same commit as layout changes.
6. **macOS soft checks can mask regressions**: title/screenshot
   failures never fail the job, so a blank-window macOS build can
   pass CI. Mitigation is the manual real-Mac row below, not
   harder CI asserts the runner permissions cannot support.
7. **Fork PRs** from first-time contributors show
   `action_required` until a maintainer approves the run. That is
   GitHub policy, not a failure; never bypass with
   `pull_request_target`.
8. **Ignored tests rot**: the live TLS test and the opqueue bench
   only run manually; run both before any TLS/opqueue release
   change and record the result in the PR.

## Screenshot QA process

`docs/screenshot-*.png` (~70 images) is the visual evidence set.
Rules: fresh screenshots for Light, Dark, and Glass themes on any
UI-affecting change (hero set: `screenshot-light.png`,
`screenshot-dark-mode.png`, `screenshot-glass.png`); no emojis in
UI or screenshots; inspect at 100% for overlapping text, blank/
tofu glyphs, missing icons, and theme-inconsistent colors — visual
polish is a hard standard, not a nice-to-have. Screenshots are
manual evidence today: CI uploads smoke screenshots as artifacts
but nothing diffs them. Until a golden-image step exists, the
reviewer of a UI change must eyeball the three theme shots and say
so in the PR. Regenerate the README hero shots whenever the
default look changes; stale screenshots are a release-checklist
failure.

## QA matrix: exit evidence per area

| Area | Automated evidence (exists) | Manual / hardware evidence required | Exit bar |
|---|---|---|---|
| Core file ops (copy/move/delete/rename, opqueue, trash, duplicates, search, index) | 204 core tests on Linux/Windows/macOS CI + Nix checkPhase | Real Windows profile with ~2M files: indexer RAM plateaus, folder open/search timings recorded | CI green + dated real-Windows numbers in `docs/PERFORMANCE.md`; synthetic/CI numbers never claimed as real-hardware |
| Archives & parsers (zip/tar/7z/rar/xz/zstd/bzip2/lzma, image/PDF) | unit tests + `fuzz_parsers.rs` | Open one real-world archive per format from a non-CrabbyFiles tool | Fuzz suite green on release commit; no parser panic on the manual set |
| Crypto / TLS / updates | foundation tests, reference-impl cross-checks, cargo-audit, allowlists; rustls prototype quarantined | Live TLS test run manually; signed-manifest update path incl. tampered-manifest refusal (checklist) | Audit clean (documented ignores only); update smoke recorded per release |
| Windows GUI | CI smoke: GUI subsystem, title, double-click opens folder, single-instance, RAM log | Real Windows 10 + 11: two-click open, tab "+", DPI 100/125/150%, installer install/upgrade/uninstall, SmartScreen on unsigned build | Human retest on real hardware per release; CI smoke alone never closes a Windows-feel bug |
| macOS GUI | CI smoke: alive, single-instance, RSS log (title/screenshot soft) | **Real Mac (never done yet)**: launch, Retina sharpness, Gatekeeper right-click-Open flow, Finder coexistence, fonts/CJK | First real-Mac pass recorded with macOS version + chip; until then release notes say CI-verified only |
| Linux X11 | full test suite; manual screenshot verification | Real X11 session: launch from .desktop, XDND drag-out, clipboard | Screenshot set current; issue #1 class (blank text/fonts) checked on Arch + one Debian-family distro |
| Linux Wayland | platform unit tests (11 in `wayland.rs`, 7 client) | Real Wayland session (GNOME + wlroots): launch, input, clipboard, drag, fractional scaling; note limitations honestly | Dated session report per compositor; gaps listed in release notes, not implied working |
| Nearby sharing (LAN) | core nearby tests (13), QR tests | Two real machines on one LAN (Win↔Linux, then Mac): discover, PIN/QR accept, file + folder transfer, wrong-PIN rejection, throughput | Cross-OS transfer recorded with file sizes/timings; localhost-only tests never claimed as LAN proof |
| Network filesystems (SMB/SFTP/WebDAV) | SMB 17, SFTP 13, net 10 unit tests | Real Samba share + real Windows share: browse, copy both ways, auth failure, large file; SFTP/WebDAV against a real server | Interop report naming server + version; no real-server test = "untested against real servers" in notes |
| Themes / visual (Light/Dark/Glass) | render/ui unit tests; CI smoke screenshots (undiffed) | Three-theme screenshot set eyeballed at 100%, no emojis, no overlap/tofu | Fresh hero screenshots in the release commit + reviewer sign-off in PR |
| Text / i18n / accessibility | text tests + integration, i18n tests, AT-SPI/a11y unit tests | CJK + RTL screenshot, screen reader pass (Orca/Narrator/VoiceOver as available), IME composition | Screenshots + named AT/version; known gaps in `docs/ACCESSIBILITY.md` |
| Packaging (Nix/AUR/installer/.app/distro ISO) | Nix CI job + layout asserts; distro ISO workflow boot-tested in QEMU | AUR build on Arch when registration reopens; Inno installer on clean Win VM; .app zip on real Mac | Per-format install evidence; signing status stated honestly (unsigned until certs exist) |
| Performance budgets | opqueue bench (ignored, manual); CI RAM logs | Binary size, idle RSS, cold start, 100k-folder scroll on real hardware per checklist | Numbers with methodology + machine in `docs/PERFORMANCE.md`; budgets re-measured each release |

## Recommendations (priority order)

1. Land the one-macOS-job CI change (`ci-repo-fix`): removes the
   known capacity false-red and two duplicate release builds.
2. Add clippy to the Linux CI job (`-D warnings`) so CI matches
   the release checklist; add `timeout-minutes` to the Linux and
   build jobs.
3. Add a Linux GUI smoke (Xvfb launch + screenshot + single
   instance) mirroring the macOS script's hard asserts, so Linux
   launch regressions stop depending on manual screenshots.
4. Record test count + CI run link on every release commit
   (checklist already asks; make it mechanical).
5. First real-Mac and real-LAN/Samba/Wayland passes are the
   highest-value manual QA; each closes a row that CI cannot.
6. Consider golden-image diffing for the three theme hero shots
   once screenshot generation is scripted end-to-end; do not add
   a flaky pixel-diff gate before generation is deterministic.
7. Measure coverage once (llvm-cov) to find dead zones in the
   zero-test app files, then target tests there; do not gate on a
   percentage.
