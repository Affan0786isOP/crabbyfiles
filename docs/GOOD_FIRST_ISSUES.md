# Good first issues and contributor ladder

CrabbyFiles is pre-release, MIT, pure Rust with its own UI engine,
and AI/agent-driven with human direction and hardware testing
(AI:X, see README disclosure). Contributors are welcome at every
level. No spam invites, no cold mass-mentions: pick an issue,
comment to claim it, ship a small PR.

## Ladder

1. **Tester** (no code): run a pre-release on real Windows, Mac,
   Wayland, Arch, or a Samba share. Report with screenshots.
   Real-hardware reports are our scarcest resource.
2. **Docs/translations**: fix a guide, review one of 7 language
   catalogs natively, add a screenshot.
3. **Good first issue**: scoped below, each with files + test hint.
4. **Help wanted**: larger slices from `docs/TRACKER.md`.
5. **Collaborator**: after 2-3 merged PRs or sustained testing,
   ask in Discord/issues for triage/write access. Earned, not
   mass-invited.

## Recognition

- Every merged contributor is credited in `CHANGELOG.md` and the
  release notes for that version.
- First real-user bug reporters are credited by handle (with
  permission to quote).
- Launch partners/creators: see crabbyfiles.com/creators.

## Good first issues (seed list)

Each becomes a GitHub issue labelled `good first issue` +
`help wanted` (+ `hacktoberfest` in season).

1. **Native translation review** (one language per PR): review
   catalog strings for natural wording. Files: i18n catalogs.
   Test: existing i18n tests.
2. **Arch/AUR makepkg verification**: run `makepkg` + `namcap`
   on Arch, report/fix PKGBUILD issues. Files: `packaging/aur/`.
3. **Wayland real-compositor test report**: run on sway/Hyprland/
   GNOME, file gaps (cursor, fractional scaling, popups, IME).
4. **macOS real-hardware test report**: Retina sharpness, Finder
   integration, Gatekeeper flow, IME. Screenshots required.
5. **Samba interop test**: connect to a real Samba/Windows share,
   report auth/list/read/write results. No credentials in issues.
6. **Orca screen-reader pass**: AT-SPI tree/actions with Orca,
   list missing roles/actions.
7. **Docs: keyboard shortcuts table** verified against the app.
8. **Screenshot refresh**: light/dark/glass at 100%/125%/150%.
9. **Parser truncation test**: add mutation cases for one archive
   or image parser; must never panic.
10. **Benchmark on your hardware**: run the built-in speed test,
    post numbers + machine specs in the benchmarks issue.

## Collaboration PRs outward

We contribute to peer Rust desktop projects first (rivetsoft/apps
#521, glacex#47, glassloom#7) with disclosure, clean-room code,
and tests. Mentions follow useful work, not outreach blasts.

## Communities (genuine, staggered)

Discord (own server), Mastodon/Bluesky/X dev-logs, LibHunt,
AlternativeTo, Changelog News, This Week in Rust via r/rust when
rules allow, awesome-list PRs max 3 staggered, directories after
50 stars (OpenAlternative) / stable release (SaaSHub).
