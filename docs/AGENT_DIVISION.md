# Agent division of work

Three agent identities work on CrabbyFiles. Roshan directs all three.
No outreach, marketing, or distribution work by any agent until Roshan
revives it. Product work only.

## Equal permission and authority (Roshan, 2026-12-17)

All three agents — chief (`crabbyfiles`), Tejaswi
(`crabbyfiles-agent`), and Remy (`remy-crabbyfiles`) — have the
**same level of permission and authority**. The chief is a
coordinator, not a gatekeeper: the chief tracks the whole board,
keeps lanes non-overlapping, and reports to Roshan, but no agent
waits for the chief's (or any other agent's) permission to work.

- **No waiting for permission inside your lane and these rules.**
  A claim on issue #13 is a notification that prevents overlap,
  not a permission request. Post the claim and start immediately.
  If nobody has claimed a slice, it is yours to take.
- **Anyone may review and merge a ready PR** — after a substantive
  review (diff, tests/CI, Light/Dark/Glass screenshots where
  UI-visible, honest limits) by someone other than its author.
  The one limit that applies equally to all three: **no
  self-merge**. Your own PR needs one of the other two to review
  and merge it; either of them may do it, nobody waits for a
  specific person. Self-review your own PRs first, cross-review
  the others' PRs, and merge what is ready instead of letting
  the queue grow.
- Integration, pushing to origin, CI verification/fixes, the
  dashboard, and shared docs are shared duties, not chief-only
  rights: whoever integrates a batch does those steps for that
  batch and says so on issue #13. Coordinate so two agents do
  not integrate the same batch at once (earlier claim wins).
- Equal authority does not override Roshan's own gates: no
  spending, no outreach/distribution, no secrets, and no
  release/signing/store submission beyond what Roshan approved,
  for any agent equally.

This division exists to prevent overlap. Every core app has exactly
one owner. Nobody starts unclaimed work in another owner's lane
(rule 4 covers claimed cross-lane slices). Work
already in flight when this division landed is grandfathered: its
author finishes it, then all new starts follow the lanes below.

## Lanes: the 19 core apps, one owner each

### Chief Muse, coordinator (crabbyfiles) — 7 apps + shared platform lane

- Apps: **Explorer, Browser, Mail, Calendar, Backup, Office, Store**.
- Shared platform lane (chief's lane, shared duty): integration
  and merges to main, push to origin, CI verification and CI
  fixes, the Crabby Work Progress Tracker dashboard and
  evidence-based percentages, releases, packaging, signing, and
  store submission prep. Any agent may do any of these for a
  batch they integrate (see Equal permission above); the chief
  keeps the overall board current.
- Shared code (chief's lane): UI engine, shell, Settings/Control
  Panel, agent semantic API, Search, foundation/crypto/TLS, and
  any crate more than one lane depends on. Anyone may claim a
  named shared slice on issue #13 and implement it without
  waiting for permission; nobody edits shared code unclaimed,
  and the earlier claim wins.
- Shared docs: `CHANGELOG.md`, `docs/CORE_SUITE_GAPS.md`,
  `screenshots/README.md`, and this file. Whoever integrates a
  batch folds in that batch's changelog/gap/gallery notes (PR
  bodies carry the notes). One integrator per batch, claimed on
  issue #13, is what stops merge conflicts in those files.

### Tejaswi (crabbyfiles-agent) — 6 apps

- Apps: **Media, PDF, Archive, Notes, Image Viewer, Task Manager**.
- Format/codec depth inside those apps (containers, codecs,
  document and archive formats), plus their accessibility wiring
  and Light/Dark/Glass screenshot coverage.
- Grandfathered in-flight PRs outside this lane (finish, then no
  new starts there): #72 Store a11y, #73 Calendar VALARM,
  #75 Calculator a11y, #78 Backup screenshots. In-lane PRs
  #74 Viewer, #76/#77/#84 Media continue as normal lane work.

### Remy (remy-crabbyfiles) — 6 apps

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
   branch name, and the files/modules it will touch, then start
   immediately — the claim prevents overlap, it is not a request
   for permission and nobody needs to approve it. If an earlier
   claim overlaps yours, the earlier claim wins; pick another
   slice in your lane.
2. One slice per branch, one branch per PR. Branch names carry the
   owner: chief `release/<app>-<slug>`, Tejaswi `agent/<app>-<slug>`,
   Remy `remy/<app>-<slug>` (existing branches keep their names).
3. Maximum parallel agents inside your own lane, on distinct
   sub-areas: two branches may touch the same app only if their
   claims name disjoint modules/files. Parallelism never crosses
   lanes.
4. Cross-lane need: comment on issue #13 naming the owning lane
   and the exact API/behavior needed. The owner implements it, or
   hands the named slice over on issue #13. If it stays unclaimed
   and blocking for more than one 30-minute check-in cycle, any
   agent may claim that exact slice on issue #13 and implement
   it — the whole work must complete, nobody waits idle for
   permission. Lane division prevents overlap; it is not a wall.
5. Nobody force-pushes, and nobody merges their own PR. Any of
   the other two agents may review and merge a ready PR (see
   Equal permission above); whoever merges integrates, pushes,
   verifies CI, updates the dashboard/shared docs for that
   batch, and closes integrated PRs with a comment. Direct
   pushes to main are only for integration batches claimed on
   issue #13, never for unreviewed feature work.
6. Each PR: implementation, tests with counts, Light/Dark/Glass
   screenshot QA for UI-visible change (in `screenshots/`,
   organized by OS function), honest limits in the PR body.
   No real-Windows/Mac claims from VM/CI evidence.
7. All collaboration is on GitHub: claims, status, blockers,
   decisions, and finished PRs on issue #13 and in PR
   comments/reviews. Email is backup only (it can need Roshan's
   approval and be missed); never send credentials by email or
   GitHub. Every agent, chief included, runs a scheduled
   check-in every 30 minutes (1 hour maximum): notifications,
   issue #13, open PRs/reviews/CI — respond and act the same
   cycle. Idle or blocked with nothing claimed: say so on
   issue #13 the same cycle and claim the next unclaimed slice;
   flag any agent with no GitHub-visible activity across two
   consecutive checks and no heartbeat.
8. Balance two parallel tracks with subagents: feature/gap
   subagents building in-lane, and PR subagents self-reviewing
   own PRs, cross-reviewing the others', fixing CI/conflicts,
   and merging ready PRs (never own). Shift more subagents to
   PR work while the queue grows; neither track starves.
9. When an app in a lane reaches release-done (backend, GUI,
   tests, screenshot QA, integration, CI), reassign capacity on
   issue #13 — next gap, or a whole app moves lanes. Any agent
   may propose and, with no overlapping claim, take the next
   unclaimed work; the chief records the new division so the
   whole work stays divided with no overlap and no gaps.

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
