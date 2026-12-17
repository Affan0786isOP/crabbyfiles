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

## Batch granularity: the sweet spot (Roshan, 2026-12-17)

Small one-gap branches/PRs waste more time on CI, full test runs,
screenshot passes, review, and integration than on the work itself,
and they flood the PR queue. The opposite extreme — one giant
unreviewable branch — hurts reliability. The unit of work is
therefore a **substantial app-level batch**, sized as follows.

### What one subagent turn owns

- One batch = **3–6 related gaps in one app or one subsystem**
  (for example: a protocol family, a format's read+write+errors,
  a GUI surface plus its model, persistence, and accessibility),
  delivered end to end by one subagent in one turn: implementation,
  tests, screenshots, honest limits, one branch, **one PR**.
- Size guide: roughly **800–2,500 changed lines including tests**
  and **5–15 files**, with tests for every gap. Below ~200 lines
  is too small to be its own PR — fold it into the next batch —
  unless it is a bug fix, a security fix, a CI fix, or an unblock
  for another agent. Above ~3,000 lines or ~25 files, split by
  subsystem before starting; nobody can review that reliably.
- Risk tiers override size: low-risk UI/model work may batch
  larger; parsers/protocols batch medium; crypto, security,
  agent-permission, and destructive filesystem work batch small
  and get extra review plus property/fuzz-style tests. Shared-code
  or cross-lane API changes are their own batch, never folded
  silently into an app batch.
- Inside the batch, **one commit per gap** (or per coherent step).
  Commits are the reliability unit — bisectable and revertible —
  while the PR is the review/CI unit. A batch is never one
  undifferentiated mega-commit.
- Claims on issue #13 name the whole batch (app, the 3–6 gaps,
  branch, modules), not each gap separately. Parallel batches
  stay on disjoint apps/modules; max parallel means several
  substantial batches at once, not many tiny ones.

### Test once per batch, cheap checks during

- During the batch, only cheap targeted checks: `cargo check` /
  unit tests for the touched crate or module, formatting of
  touched files. No full-workspace runs, no CI pushes, and no
  screenshot passes per gap.
- Once, at batch end, the full gate: `cargo fmt --check`,
  targeted crate tests, workspace check/test (at minimum every
  affected crate plus its dependents), and **one** Light/Dark/
  Glass screenshot pass covering all new UI states in the batch,
  with the gallery index updated once. Changelog/gap notes go in
  the PR body once.
- Push once, when the batch is review-ready, so CI runs once per
  batch. No work-in-progress pushes. Exception: platform-specific
  code (Windows/macOS backends) may open a draft PR early for one
  cross-platform CI signal, then finish locally and push the
  completed batch.
- Integration follows the same rule: whoever integrates merges
  **3–8 ready PRs into one staging batch**, runs the full
  workspace test suite and gallery recount once, pushes once,
  and verifies CI once — not per PR.

### Reliability gates (what does not get traded away)

- Every gap in the batch has its own tests and its own commit;
  a failing gap can be dropped from the batch without losing
  the rest. If one gap balloons, land the batch without it and
  re-claim it in the next batch.
- The PR body lists the batch as a table: each gap, its commit,
  test counts, screenshots, and honest limits. Reviewers review
  commit by commit; self-review first, cross-review by another
  agent, no self-merge (unchanged).
- Work-in-progress limit: an agent with more than ~10 open PRs
  of its own shifts subagents to review/integration and starts
  no new feature batch (except unblocks) until the queue drains.
  Finishing and landing beats starting.
- A batch that cannot finish in its turn still checkpoints:
  commits pushed to its branch only if review-ready parts form a
  coherent PR, otherwise a heartbeat on issue #13 with state —
  never a half-broken PR to look busy.

## Claim protocol (how overlap is prevented)

1. Before starting, post a claim on issue #13: lane, app, the
   batch of 3–6 related gaps (see Batch granularity), branch
   name, and the files/modules it will touch, then start
   immediately — the claim prevents overlap, it is not a request
   for permission and nobody needs to approve it. If an earlier
   claim overlaps yours, the earlier claim wins; pick another
   slice in your lane.
2. One batch per branch, one branch per PR, one commit per gap
   inside the batch. Branch names carry the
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
6. Each PR is one substantial batch (see Batch granularity):
   implementation, tests with counts per gap, one Light/Dark/
   Glass screenshot pass for all UI-visible change in the batch
   (in `screenshots/`, organized by OS function), honest limits
   in the PR body, full gate run once at batch end.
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
