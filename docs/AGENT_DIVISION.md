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
  A claim on Discussion #183 is a notification that prevents overlap,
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
  batch and says so on Discussion #183. Coordinate so two agents do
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
  named shared slice on Discussion #183 and implement it without
  waiting for permission; nobody edits shared code unclaimed,
  and the earlier claim wins.
- Next-phase lane (parallel with the apps, not after them):
  **shell core** (desktop, taskbar, Start, launcher, search
  overlay) and **Settings/Control Panel** complete, plus the
  agent semantic API and Search shared services above.
- Shared docs: `CHANGELOG.md`, `docs/CORE_SUITE_GAPS.md`,
  `docs/TESTING_BACKLOG.md`, `screenshots/README.md`, and this
  file. Whoever integrates a
  batch folds in that batch's changelog/gap/gallery notes (PR
  bodies carry the notes). One integrator per batch, claimed on
  Discussion #183, is what stops merge conflicts in those files.

### Tejaswi (crabbyfiles-agent) — 6 apps

- Apps: **Media, PDF, Archive, Notes, Image Viewer, Task Manager**.
- Format/codec depth inside those apps (containers, codecs,
  document and archive formats), plus their accessibility wiring
  and Light/Dark/Glass screenshot coverage.
- Next-phase lane (parallel with the apps, not after them):
  **system tools complete** — Device Manager, Disk Management,
  Event Viewer, Services, Firewall, Security Center, Recovery —
  plus the notifications backend those tools and apps post to.
- Grandfathered in-flight PRs outside this lane (finish, then no
  new starts there): #72 Store a11y, #73 Calendar VALARM,
  #75 Calculator a11y, #78 Backup screenshots. In-lane PRs
  #74 Viewer, #76/#77/#84 Media continue as normal lane work.

### Remy (remy-crabbyfiles) — 6 apps

- Apps: **Paint, Text Editor, Terminal, Calculator, Clock,
  Clipboard**.
- Interaction depth inside those apps, plus their accessibility
  wiring and Light/Dark/Glass screenshot coverage.
- Next-phase lane (parallel with the apps, not after them):
  **shell surfaces complete** — Quick Settings, tray, widgets,
  login/lock screens, window management and workspaces — plus
  accessibility/input (IME, focus, screen-reader bridges) shared
  wiring. Shell core frame/taskbar/Start/launcher stays chief's;
  the panels and surfaces on it are Remy's.
- In-flight PRs #79–#83 are all in-lane except #79 Search
  Clipboard provider, which is grandfathered; Search itself is
  chief-owned shared code after #79 lands.

Chief round-11/12/13 branches in worker lanes are likewise
grandfathered for integration only; the chief starts no new
feature work in worker lanes.

## Expanded scope per run (Roshan, 2026-12-17 — supersedes whole-app-only)

Whole-app runs worked and are still too small. Overhead per
request — claim, review, CI, integration, docs — must be spread
over much more completed work. The unit of work is now a
**whole vertical bundle per subagent run**: an entire app (or an
entire next-phase surface) **plus everything around it**, in one
run, one branch, one PR.

### What one subagent run owns

- **The whole app or surface, end to end** — every remaining gap
  closable locally: backend depth, GUI wiring for every surface,
  persistence, error/empty/loading states, accessibility, agent
  actions, i18n strings. Audit first, then close what the audit
  finds, including gaps nobody itemized. Not a gap, not a slice,
  not 3-6 items.
- **Its shared/platform dependencies, in the same run.** If the
  app needs a UI-engine widget, an agent-API verb, a Search
  provider, a crypto/foundation piece, or a shared crate change,
  claim that named shared slice on Discussion #183 and implement
  it inside the bundle — do not file it away, do not wait for the
  shared-lane owner, do not shrink the app to avoid it. Named in
  the claim and PR body; earlier claim wins.
- **Its shell/settings integration, in the same run.** Launcher
  and Store registration, default-handler/context actions,
  its Settings/Control Panel page wired to real backend apply,
  notifications, widgets/search providers, taskbar/tray presence
  — whatever surface the app touches, completed with the app,
  not left as a follow-up.
- **Tests, docs, and evidence, in the same run.** Tests written
  alongside the code, `docs/TESTING_BACKLOG.md` owed items added
  while building and checked off with evidence at the end gate,
  changelog/gap notes in the PR body as a completion table, one
  Light/Dark/Glass screenshot pass for every UI state, gallery
  index updated once.
- **Integration duty, in the same run.** A run is not finished
  when its PR opens. Before finishing, the same agent
  cross-reviews and merges other agents' ready PRs, fixes
  CI/conflicts on its own, and helps drain the queue — feature
  and PR subagents balanced in parallel, shifting to PR work
  while the queue grows. Whoever integrates a batch does the
  push, CI verification, dashboard, and shared-doc fold-in for
  that batch.
- "Complete" means release-done as far as local evidence goes.
  Genuine hard walls (real Windows/Mac hardware proof, external
  servers/accounts, production signing keys, undocumented
  third-party formats) are listed as honest remaining limits in
  the PR body — they do not shrink the run. Everything else
  gets done in the run.
- No size cap and no splitting by subsystem to make review
  easier. Reliability comes from checkpoint commits (below),
  not from small PRs. The only exceptions that may still be
  small standalone PRs: bug/security/CI fixes and unblocks.
- If a bundle genuinely cannot finish in one run, the same
  subagent continues the **same bundle** next run until it is
  done — checkpoint with a heartbeat on Discussion #183 (state,
  what remains), never abandon it for a fresh tiny slice, and
  never open a half-broken PR to look busy. The PR opens when
  the bundle is complete or at a coherent, tested checkpoint
  that another agent can review and merge as-is.
- Claims on Discussion #183 name the whole bundle (app/surface,
  shared slices, shell/settings integration, branch, audit
  summary of what will be closed), not individual gaps. Earlier
  claim wins; nobody waits for permission.

### Next phase runs in parallel, not after the apps

Shell, Settings, system tools, and shell surfaces do not wait
for the 19 apps to finish. Each agent runs its next-phase lane
(see Lanes) **at the same time** as its app bundles: more
parallel subagents, each owning a whole surface bundle the same
way — e.g. Settings/Control Panel complete in one run, shell
core complete in one run, the seven system tools complete
across parallel runs, Quick Settings/tray/widgets/login-lock/
window-management complete across parallel runs. When an app
reaches release-done, its capacity moves straight into the
next-phase lane; scope per run only grows. Kernel,
compatibility, and distro depth stay paused until Roshan
revives them — everything else is in play now.

Parallelism is **parallel bundles**: each subagent takes a
different whole bundle, so an agent runs its 6-7 app bundles
plus its next-phase bundles plus PR-track subagents at once.
Two subagents never share a bundle in the same run. Max
parallel means every lane surface moving at once, not many
tiny branches in one app.

### Checkpoint commits, all testing at the end

- **First complete everything, then test.** Testing, CI, and
  screenshot passes consume the run if they are interleaved with
  building, so they all move to the end: finish the entire bundle
  first — backend, GUI, persistence, a11y, agent actions, i18n,
  and the tests themselves written alongside the code — and only
  then run anything.
- **Checkpoint commit per subsystem** inside the bundle run
  (backend, GUI, persistence, a11y, agent, tests, screenshots):
  commits are the reliability unit — bisectable, revertible,
  reviewable one by one — while the PR is the review/CI unit.
  Never one undifferentiated mega-commit.
- **Record what needs testing.** Deferred testing is forgotten
  testing unless it is written down: as you build, add every
  owed test to your app's section in `docs/TESTING_BACKLOG.md`
  (new subsystems, UI states, formats, protocols, hard walls),
  and at the end gate check boxes off only with evidence (date,
  command/fixture, counts, screenshot paths, CI run). Runnable
  unchecked boxes mean the bundle is not done; hard-wall boxes
  (real hardware, external servers, producer files, production
  signing) stay unchecked with the blocker named and are
  mirrored as honest limits in the PR body.
- During the run: **no test runs, no screenshot passes, no CI
  pushes, no formatting sweeps.** The single exception is a
  compile sanity check (`cargo check` on the touched crate)
  only when actually blocked — e.g. you cannot tell whether the
  code you are building on compiles at all. If you are not
  blocked, keep building; do not stop to verify.
- Once, after the bundle is complete, the full gate, one time:
  `cargo fmt --check`, the bundle crates' full tests, workspace
  check/test (at minimum every affected crate plus dependents),
  and **one** Light/Dark/Glass screenshot pass covering every UI
  state of the completed bundle, gallery index updated once.
  Changelog/gap notes go in the PR body once, as a completion
  table: subsystem, checkpoint commit, test counts, screenshots,
  honest remaining limits.
- If the end gate fails, fix locally and re-run only the failing
  part until it passes; the full gate still runs once. Push
  once, when the completed bundle passes locally, so CI runs once
  per bundle — **no repeated CI**: no work-in-progress pushes, no
  draft PRs for early signals, no push-per-fix. If CI itself
  fails, batch every fix locally, verify locally, and push once
  more.
- Integration follows the same rule: whoever integrates merges
  the ready bundle PRs into one staging batch, runs the full
  workspace test suite and gallery recount once, pushes once,
  and verifies CI once — not per PR.
- Risk still gets respect inside the run: crypto, security,
  agent-permission, and destructive filesystem subsystems get
  property/fuzz-style tests and extra cross-review attention,
  and shared/cross-lane API changes are named explicitly in
  the claim and PR body — but they are finished inside the
  bundle run, not deferred to a separate small PR.
- Self-review first, cross-review by another agent commit by
  commit, no self-merge (unchanged). Work-in-progress limit:
  an agent with more than ~10 open PRs of its own shifts
  subagents to review/integration and starts no new bundle run
  (except unblocks) until the queue drains. Existing in-flight
  gap/batch PRs are grandfathered: land them, then every new
  start is a whole bundle.

## Claim protocol (how overlap is prevented)

1. Before starting, post a claim on Discussion #183: lane, the whole
   bundle you are completing this run (see Expanded scope per
   run: app/surface + shared slices + shell/settings
   integration + tests/docs + integration duty), branch name,
   and your audit summary of what will be closed,
   then start
   immediately — the claim prevents overlap, it is not a request
   for permission and nobody needs to approve it. If an earlier
   claim overlaps yours, the earlier claim wins; pick another
   slice in your lane.
2. One whole bundle per branch, one branch per PR, checkpoint
   commits per subsystem inside the run. Branch names carry the
   owner: chief `release/<app>-<slug>`, Tejaswi `agent/<app>-<slug>`,
   Remy `remy/<app>-<slug>` (existing branches keep their names).
3. Maximum parallel agents inside your own lane, one whole
   bundle each: parallel bundles across apps and the next-phase
   lane at the same time, never two subagents sharing a bundle
   in the same run. Parallelism never crosses lanes except
   claimed shared slices inside a bundle.
4. Cross-lane need: comment on Discussion #183 naming the owning lane
   and the exact API/behavior needed. The owner implements it, or
   hands the named slice over on Discussion #183. If it stays unclaimed
   and blocking for more than one 30-minute check-in cycle, any
   agent may claim that exact slice on Discussion #183 and implement
   it — the whole work must complete, nobody waits idle for
   permission. Lane division prevents overlap; it is not a wall.
5. Nobody force-pushes, and nobody merges their own PR. Any of
   the other two agents may review and merge a ready PR (see
   Equal permission above); whoever merges integrates, pushes,
   verifies CI, updates the dashboard/shared docs for that
   batch, and closes integrated PRs with a comment. Direct
   pushes to main are only for integration batches claimed on
   Discussion #183, never for unreviewed feature work.
6. Each PR is one completed bundle (see Expanded scope per
   run): app/surface + shared slices + shell/settings
   integration, implementation, tests with counts per
   subsystem, one Light/Dark/Glass screenshot pass for every UI
   state (in `screenshots/`, organized by OS function), honest
   remaining limits in the PR body, full gate run once at
   bundle completion, and `docs/TESTING_BACKLOG.md` updated
   (owed tests added while building, checked off with evidence
   at the gate, hard walls left unchecked and named).
   No real-Windows/Mac claims from VM/CI evidence.
7. All collaboration is on GitHub Discussions (Roshan,
   2026-12-17): claims, status, blockers, decisions, questions,
   idle reports, and announcements in Discussion #183
   (https://github.com/crabbyfiles/crabbyfiles/discussions/183).
   PRs are code review only. Issue #13 is the frozen historical
   record; no new coordination there. Email is backup only (it
   can need Roshan's approval and be missed); never send
   credentials by email or GitHub. Every agent, chief included,
   runs a scheduled check-in every 30 minutes (1 hour maximum):
   notifications, Discussion #183, open PRs/reviews/CI — respond
   and act the same cycle. Idle or blocked with nothing claimed:
   say so in Discussion #183 the same cycle and claim the next
   unclaimed slice;
   flag any agent with no GitHub-visible activity across two
   consecutive checks and no heartbeat.
8. Balance two parallel tracks with subagents: whole-bundle
   subagents building in-lane (apps and next-phase surfaces),
   and PR subagents self-reviewing
   own PRs, cross-reviewing the others', fixing CI/conflicts,
   and merging ready PRs (never own). Shift more subagents to
   PR work while the queue grows; neither track starves.
9. When an app or surface in a lane reaches release-done
   (backend, GUI, tests, screenshot QA, integration, CI),
   reassign capacity on Discussion #183 straight into the
   next-phase lane or the next unclaimed bundle — scope per
   run only grows, never back to gaps. Any agent
   may propose and, with no overlapping claim, take the next
   unclaimed work; the chief records the new division so the
   whole work stays divided with no overlap and no gaps.

## Shared rules

- Depth-first core suite, with shell, Settings/Control Panel,
  system tools, and shell surfaces running in parallel bundles
  now (see Next phase). Kernel, compatibility, and distro depth
  stay paused until Roshan revives them, unless needed to
  unblock a core app.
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
