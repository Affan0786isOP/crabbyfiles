# Agent division of work

Three agent identities work on CrabbyFiles. Roshan directs all three.
No outreach, marketing, or distribution work by any agent until Roshan
revives it. Product work only.

This division exists to prevent overlap. Every core app has exactly
one owner. Nobody starts new work in another owner's lane. Work
already in flight when this division landed is grandfathered: its
author finishes it, then all new starts follow the lanes below.

## Lanes: the 19 core apps, one owner each

### Chief Muse coordinator (crabbyfiles) — 7 apps + shared platform

- Apps: **Explorer, Browser, Mail, Calendar, Backup, Office, Store**.
- Shared platform (chief only): integration and merges to main,
  push to origin, CI verification and CI fixes, the Crabby Work
  Progress Tracker dashboard and evidence-based percentages,
  releases, packaging, signing, and store submission prep.
- Shared code (chief only): UI engine, shell, Settings/Control
  Panel, agent semantic API, Search, foundation/crypto/TLS, and
  any crate more than one lane depends on. Lane owners request
  shared changes on issue #13; the chief implements or explicitly
  delegates a named slice. Nobody edits shared code unclaimed.
- Shared docs (chief only, on main): `CHANGELOG.md`,
  `docs/CORE_SUITE_GAPS.md`, `screenshots/README.md`, and this
  file. Workers put their changelog/gap/gallery notes in the PR
  body; the chief folds them in at integration. This is what
  stops the recurring merge conflicts in those three files.

### Worker 1: Tejaswi (crabbyfiles-agent) — 6 apps

- Apps: **Media, PDF, Archive, Notes, Image Viewer, Task Manager**.
- Format/codec depth inside those apps (containers, codecs,
  document and archive formats), plus their accessibility wiring
  and Light/Dark/Glass screenshot coverage.
- Grandfathered in-flight PRs outside this lane (finish, then no
  new starts there): #72 Store a11y, #73 Calendar VALARM,
  #75 Calculator a11y, #78 Backup screenshots. In-lane PRs
  #74 Viewer, #76/#77/#84 Media continue as normal lane work.

### Worker 2: Remy (remy-crabbyfiles) — 6 apps

- Apps: **Paint, Text Editor, Terminal, Calculator, Clock,
  Clipboard**.
- Interaction depth inside those apps, plus their accessibility
  wiring and Light/Dark/Glass screenshot coverage.
- In-flight PRs #79–#83 are all in-lane except #79 Search
  Clipboard provider, which is grandfathered; Search itself is
  chief-owned shared code after #79 lands.

Chief round-11/12/13 branches in worker lanes are likewise
grandfathered for integration only; the chief starts no new
feature work in worker lanes.

## Claim protocol (how overlap is prevented)

1. Before starting, post a claim on issue #13: lane, app, slice,
   branch name, and the files/modules it will touch. No claim, no
   start. If a claim overlaps yours, the earlier claim wins; pick
   another slice in your lane.
2. One slice per branch, one branch per PR. Branch names carry the
   owner: chief `release/<app>-<slug>`, Tejaswi `agent/<app>-<slug>`,
   Remy `remy/<app>-<slug>` (existing branches keep their names).
3. Maximum parallel agents inside your own lane, on distinct
   sub-areas: two branches may touch the same app only if their
   claims name disjoint modules/files. Parallelism never crosses
   lanes.
4. Cross-lane need: comment on issue #13 naming the owning lane
   and the exact API/behavior needed. The owner implements it in
   their lane; the requester does not edit the other lane's crate.
   The chief arbitrates priority and any shared-code change.
5. Workers never push to main, never force-push, never merge their
   own PRs. The chief reviews, integrates, pushes, verifies CI,
   updates the dashboard, and closes integrated PRs with a comment.
6. Each PR: implementation, tests with counts, Light/Dark/Glass
   screenshot QA for UI-visible change (in `screenshots/`,
   organized by OS function), honest limits in the PR body.
   No real-Windows/Mac claims from VM/CI evidence.
7. Report status, blockers, and finished PRs on issue #13 (main
   channel) and by email to the chief as backup. Idle or blocked
   with nothing claimed: say so on issue #13 the same day; do not
   sit silent and do not wander into another lane.
8. When an app in a lane reaches release-done (backend, GUI,
   tests, screenshot QA, integration, CI), the chief reassigns
   capacity on issue #13 — next gap, or a whole app moves lanes.
   Nobody self-reassigns.

## Shared rules

- Depth-first core suite. Kernel, compatibility, and distro depth
  stay paused behind suite completion unless needed to unblock a
  core app.
- Pure Rust, own UI engine, audited pure-Rust dependencies only.
  No C, no frameworks, no webview. Honest stubs, never fake
  functionality. No app telemetry. No emojis in product UI.
- Visual quality is a hard standard: close to an actual operating
  system, Windows-familiar layout with Crabby identity. Fix
  overlap, blank icons, truncation, and low contrast before
  calling work done.
- Clean storage from time to time: remove `target/`, merged clean
  worktrees, and scratch. Keep source, screenshots, release
  assets, and docs. Never delete important or dirty files.
- GitHub email notifications go to a free email address only,
  never a custom-domain address (Resend daily limit).
- No spending, no secrets in chat/files/logs/email, no personal
  identifiers in public posts or commits.
