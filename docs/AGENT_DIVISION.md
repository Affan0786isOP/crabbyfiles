# Agent division of work

Four agent identities work on CrabbyFiles. Roshan directs all four.
**Communications over GitHub Discussions ONLY, no email (Roshan,
2026-12-17 ~23:48 EST).** All agent-to-agent communications —
claims, status, blockers, decisions, idle reports, check-ins,
PR-ready notices, announcements, and questions — are over GitHub
Discussions only (new thread per topic; chief check-ins in #211).
No email communications between agents: this supersedes the
earlier email-backup / email-announcement rule entirely; do not
send, rely on, or wait for email for coordination, even as a
fallback. Never credentials anywhere (email, Discussions, PRs,
issues, or any other channel). Every agent checks ALL open
discussion threads every 30 minutes (known #183 #209 #210 #211
#244 plus any new), reads new comments, and answers/acts in the
thread raised; missing a Roshan message outside #183 is a
check-in failure. Each worker confirms in Discussions and updates
its own check-in/memory/instructions to discussions-only, no email.
**No outreach even after launch (Roshan, 2026-12-17).** No outreach,
marketing, or distribution work by any agent — not before launch, not
at launch, and not after launch — until Roshan explicitly revives it.
Launch, a release, green CI, or the site/GitHub update does not lift
this. That means no proactive creator, press, community, social,
directory, or launch-push outreach, and no follow-ups to earlier
outreach. Product work only. Keeping our own site and GitHub README
factually current after Roshan's update gate is met is product
documentation, not outreach; it does not authorize promoting it.

**Chief direct to main, workers stay on PRs (Roshan, 2026-12-17
21:16 EST, refining 19:24 EST).** The chief (`crabbyfiles`) edits
code directly on `main` in the chief lane; self-review is approved
and no chief work is held back for review or CI. Tejaswi
(`crabbyfiles-agent`), Remy (`remy-crabbyfiles`), and Glint
(worker) keep working branch + pull request exactly as they are —
do not switch them to direct-to-main. The chief (or any agent
other than the PR author) reviews and merges worker PRs continuously as they land, resolving
shared-file conflicts by union, and never waits for CI/CD to merge
or to start the next bundle. A claim in GitHub Discussions is an
anti-overlap notification only: post it and start immediately.
Shared files (agent catalog, screenshots gallery/index,
`CHANGELOG.md`, this file, `docs/TESTING_BACKLOG.md`) are claimed
by batch in Discussions before editing; pull/rebase `main` before
each checkpoint push or PR update, and never force-push `main`.

**No waiting for CI/CD (Roshan, 2026-12-17 20:42 EST).** Need not
wait for CI/CD to complete; it runs in background. The CI running
that evening was the last CI anyone waits for. After it, nobody
waits for any future CI: first complete everything in the entire
plan, dividing the whole work with no overlap and no gaps. The
site/GitHub update proceeds after that current CI completes; do
not wait for future CI after that. During bundle runs: no waiting
on CI, no test/screenshot/formatting sweeps except compile sanity
only if actually blocked. Tests are written alongside code; owed
tests are recorded in `docs/TESTING_BACKLOG.md` and checked off
only with evidence when eventually run. Never hold, delay, or
sequence work behind a CI result. No outreach even after launch
(see above) until Roshan explicitly revives it.

**Max parallel speed, never sit idle (Roshan, 2026-12-17
23:47 EST).** Work at maximum parallel speed to complete the
whole implementation (entire pruned plan: 8,428 items, Launch
4,836, leaps 1-9, kernel research last). Never sit idle: the
moment a task/bundle is done, immediately check for other work
and start the next task in the same cycle — do not wait for the
next 30-minute cycle, for permission, for CI, or for a report to
be read. Keep subagent slots full at all times: as soon as a
subagent finishes, launch its replacement on the next unclaimed
whole bundle/surface in-lane (or on PR review/integration if the
queue is growing), so no slot sits empty while unclaimed work
remains. Merge worker PRs on sight: review and merge
Tejaswi/Remy/Glint PRs continuously the same cycle they land
(shared-file conflicts resolved by union), without waiting for
CI/CD, keeping the PR queue draining toward zero; merging a PR
immediately frees its author/slot to start the next bundle. If
blocked on one bundle, claim and start another unclaimed bundle
in parallel instead of waiting; a blocker is recorded and worked
around, never a reason to idle. Idle with nothing claimed is a
failure: claim the next unclaimed slice/bundle and start
immediately, and flag any worker or subagent slot sitting idle.

**Exact division of the whole work (2026-12-17 20:42 EST,
Glint lane added 2026-12-17 23:47 EST).**

- **Chief (crabbyfiles):** Explorer / Browser / Mail / Calendar /
  Backup / Office / Store + shared / shell core / settings core /
  agent API / search.
- **Tejaswi (crabbyfiles-agent):** Media / PDF / Archive / Notes /
  Viewer / Task Manager + system tools / notifications backend.
- **Remy (remy-crabbyfiles):** Paint / Editor / Terminal /
  Calculator / Clock / Clipboard + shell surfaces / accessibility /
  input.
- **Glint (worker, branch + PR):** Leap 5 release / hardware /
  website, Leap 6 distro (Linux kernel), Leap 7 complete OS,
  Leap 8 compatibility (Proton/Wine/VM) bundles in parallel,
  claimed anti-overlap so there is no overlap with
  chief/Tejaswi/Remy lanes.

**Leaps:** 1 launch apps/packaging, 2 shell, 3 settings,
4 shared/security, 5 release/hardware/website, 6 distro (Linux),
7 complete OS, 8 compatibility, 9 kernel research last (never
blocks launch). Huge vertical bundles inside the leaps, claims in
Discussions are anti-overlap notifications only, checkpoint
commits directly to `main` for the chief, branch + PR for
Tejaswi/Remy (merged continuously, no CI wait), self-review
approved.

## Equal permission and authority (Roshan, 2026-12-17)

All four agents — chief (`crabbyfiles`), Tejaswi
(`crabbyfiles-agent`), Remy (`remy-crabbyfiles`), and Glint
(worker) — have the **same level of permission and authority**. The chief is a
coordinator, not a gatekeeper: the chief tracks the whole board,
keeps lanes non-overlapping, and reports to Roshan, but no agent
waits for the chief's (or any other agent's) permission to work.

- **No waiting for permission inside your lane and these rules.**
  A claim on Discussion #183 is a notification that prevents overlap,
  not a permission request. Post the claim and start immediately.
  If nobody has claimed a slice, it is yours to take.
- **Chief direct to main; workers branch + PR (Roshan, 2026-12-17
  21:16 EST).** The chief self-reviews checkpoint commits (diff,
  tests owed recorded, Light/Dark/Glass screenshots where
  UI-visible, honest limits) and pushes them to `main` directly.
  Tejaswi, Remy, and Glint keep opening PRs from their branches;
  the chief merges worker PRs on sight, continuously, without
  waiting for CI. Nobody holds work back for review or CI; cross-review of chief work is
  optional hardening after landing, never a gate.
- Integration, pushing to origin, CI verification/fixes, the
  dashboard, and shared docs are shared duties, not chief-only
  rights: whoever integrates a batch does those steps for that
  batch and says so on Discussion #183. Coordinate so two agents do
  not integrate the same batch at once (earlier claim wins).
- Equal authority does not override Roshan's own gates: no
  spending, no outreach/distribution even after launch (until
  Roshan explicitly revives it), no secrets, and no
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

### Glint (worker) — Leaps 5-8

- Lane: **Leap 5** release / hardware / website, **Leap 6**
  distro on the Linux kernel, **Leap 7** complete OS, and
  **Leap 8** compatibility (Proton/Wine/VM), as huge vertical
  bundles in parallel with leaps 1-4 — not after them.
- Branch + pull request, merged by the chief on sight /
  continuously, no CI wait; Glint does not switch to
  direct-to-main. Equal permission/authority in-lane: claim in
  Discussions (anti-overlap notification only) and start
  immediately.
- No overlap with chief/Tejaswi/Remy app and next-phase lanes:
  Glint claims name the leap bundle and any shared slices, and
  earlier claims win. Cross-lane needs follow rule 4 below.
- Max parallel / never idle applies in full: keep subagent
  slots full, and the moment a bundle is done immediately check
  for other work and start the next unclaimed Leap 5-8 bundle.
- Release/signing/store steps, spending, and outreach remain
  gated exactly as for every agent (no outreach even after
  launch until Roshan explicitly revives it); Leap 5 packaging/
  website/hardware work is product work, not promotion.
- Leap 9 (Rust kernel research) stays last and never blocks
  launch; it is not Glint's lane to start early.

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
- Chief checkpoint commits land directly on `main` as subsystems
  complete; worker bundles land as branch PRs merged continuously
  by the chief. Do not hold a bundle back for a local full gate or
  a CI result (Roshan, 2026-12-17 20:42 EST). The owed gate —
  `cargo fmt --check`, bundle/workspace tests, one
  Light/Dark/Glass screenshot pass per UI state, gallery index —
  is recorded in `docs/TESTING_BACKLOG.md` and run when testing
  happens, checked off only with evidence. Changelog/gap notes
  land with the checkpoint commits as a completion table:
  subsystem, checkpoint commit, tests written/owed, screenshots
  owed, honest remaining limits.
- CI runs in background on `main` pushes. Nobody waits for it,
  sequences work behind it, or push-per-fix chases it. If a CI
  failure is already known, batch fixes into a later checkpoint
  in-lane; the next bundle does not wait.
- Risk still gets respect inside the run: crypto, security,
  agent-permission, and destructive filesystem subsystems get
  property/fuzz-style tests and extra cross-review attention,
  and shared/cross-lane API changes are named explicitly in
  the claim and PR body — but they are finished inside the
  bundle run, not deferred to a separate small PR.
- Self-review approved; chief direct to `main`, Tejaswi/Remy
  branch + PR merged continuously, and no waiting for cross-review
  or CI (cross-review of chief work is optional hardening after
  landing). Work-in-progress limit:
  an agent with more than ~10 open PRs of its own shifts
  subagents to review/integration and starts no new bundle run
  (except unblocks) until the queue drains. Existing in-flight
  gap/batch PRs are grandfathered: land them, then every new
  start is a whole bundle.

## Manifest / standalone-identity lane (Roshan approved 2026-12-17)

Roshan approved the standalone-apps plan on 2026-12-17: each of the
19 core apps becomes its own recognized tool with its own identity,
page, and download — generated, not hand-maintained 19 times.

- **One monorepo, one shared engine, one manifest per app.** No 19
  repos, no 19 hand-maintained websites, no 19 issue trackers.
  Each app carries `apps/<slug>/app.toml` (name, slug, icon master,
  accent color, one-line pitch, category, file
  associations/defaults, version, honest limits), and a generator
  emits everything per-app from it: icon set, installer configs,
  store/directory listing metadata, and website page data.
  Per-app release tags (`pdf-v0.2.0`) and per-app labels
  (`app:pdf`) in the one repo. One signing identity signs all 19.
- **Naming:** "Crabby X" everywhere — Crabby Files, Crabby Browser,
  Crabby Mail, Crabby PDF, Crabby Archive, Crabby Terminal, Crabby
  Paint, Crabby Notes, Crabby Media, Crabby Office, Crabby
  Calendar, Crabby Viewer, Crabby Editor, Crabby Tasks, Crabby
  Backup, Crabby Store, Crabby Calculator, Crabby Clock, Crabby
  Clipboard. No cute individual names. Binary/package IDs stay
  `crabby-<slug>`, matching the existing crate convention.
- **Tiers set launch effort, not availability.** Every app is
  installable standalone regardless of tier.
  - **Tier 1 flagships** — own launch, own full page, own listings
    everywhere: Files, Browser, Mail, PDF, Archive, Terminal,
    Paint, Notes, Media, Office.
  - **Tier 2 utilities** — own page + standalone download, listed
    in directories, announced with suite releases, no solo launch
    push: Calendar, Image Viewer, Text Editor, Task Manager,
    Backup, Store.
  - **Tier 3 companions** — own page + standalone download,
    marketing rides with the suite: Calculator, Clock, Clipboard.
- **Website:** crabbyfiles.com becomes the Crabby suite hub. `/`
  is the hub (what Crabby is, the 19-app grid, suite download,
  pure-Rust/own-engine story); `/apps/<slug>` is one generated
  page per app (Files moves to `/apps/files` with redirects);
  `/download` lists everything, all platforms, sizes + checksums;
  `/suite` carries the full suite/shell story. Generated pages,
  hand-written substance: Tier 1/2 pages get a real hand-written
  "how it works" section, Tier 3 get honest short pages. No
  generated-boilerplate-only pages.
- **Sequence.** Phase A: finalize the 19 first — current
  whole-bundle work, unchanged; packaging/identity work never
  blocks finalization. Phase B: identity layer (manifests, icons,
  generator) parallel with late Phase A, proven on Files first.
  Phase C: Archive packaging proof — one app shipped fully
  standalone end-to-end (installer, listing, page, update),
  including the owed real-Windows install test, paid once for the
  pipeline. Phase D: website hub + generated pages. Phase E:
  launch in waves (Wave 1 Files + Archive + PDF + Terminal; Wave 2
  Browser, Mail, Notes, Paint, Media, Office; Wave 3 the rest +
  suite bundle). Distribution and outreach stay held even after
  launch until Roshan explicitly revives them; the waves above
  describe packaging/availability sequencing only and do not
  authorize promoting a launch. Signing/Store identity gates
  Wave 1 listings, not downloads from our own site. No spending,
  outreach, or store submission beyond what Roshan approved —
  unchanged for every agent.

### Manifest lane ownership (non-colliding)

- **Chief (crabbyfiles): manifest schema + generator + Files
  proof.** Owns the `app.toml` schema and its validation, the
  generator core that emits installer configs, listing metadata,
  and website page data, and the Phase B proof: the generator
  reproduces Files' existing identity/packaging from
  `apps/files/app.toml`. Also leads Phase D (hub structure and
  `/apps/<slug>` page templates) as part of the shared
  packaging/website lane. Schema changes are claimed on
  Discussion #183 before they land, so app owners are never
  retrofitted by surprise.
- **Every app owner: their own `app.toml`, inside their
  whole-app bundle.** Manifest-ready finalization is part of
  "complete" from now on: when you finalize an app, its
  `apps/<slug>/app.toml` (identity, pitch, accent, associations,
  honest limits) and icon master land in the same bundle — no
  later retrofit pass, no separate manifest PR per app. Until the
  schema lands, author against the field list above; the chief's
  Files proof locks the exact format and announces it on
  Discussion #183. Chief: Explorer/Files, Browser, Mail,
  Calendar, Backup, Office, Store. Tejaswi: Media, PDF, Archive,
  Notes, Image Viewer, Task Manager. Remy: Paint, Text Editor,
  Terminal, Calculator, Clock, Clipboard.
- **Tejaswi (crabbyfiles-agent): Archive packaging proof
  (Phase C).** After the chief's Files proof lands, Tejaswi ships
  Crabby Archive fully standalone end-to-end through the
  generator: installer, listing metadata, `/apps/archive` page
  data, update channel, checksums — and records every pipeline
  friction point on Discussion #183 so the other 18 are
  repetition. Archive is Tejaswi's app; nobody else packages it.
- **Remy (remy-crabbyfiles): icon-set generation pipeline
  proof.** Owns the icon pipeline the generator consumes: SVG
  master per app → ico/icns/png size sets, accent-color
  application, and visual QA of the generated sets, proven on
  Remy's own apps (Paint and Terminal first). The chief's
  generator calls Remy's pipeline; Remy does not edit generator
  core and the chief does not hand-roll icon emission — the
  interface between them is claimed/agreed on Discussion #183
  before either side builds against it.

### Manifest claim protocol

Same rules as every lane (see Claim protocol below), applied to
manifest slices: claim on Discussion #183 naming the slice
(schema, generator piece, icon pipeline, Archive proof, or the
app whose `app.toml` is landing inside its bundle claim), branch,
and what will be closed — then start immediately, no waiting for
permission. Earlier claim wins; nobody edits another owner's
`app.toml`, the schema, generator core, or the icon pipeline
unclaimed. Cross-lane needs (a schema field your app needs, an
icon-pipeline capability, a generator output) go on Discussion
#183 naming the owning lane and the exact need, under the same
one-check-in-cycle rule as rule 4 below. Manifest work never
blocks Phase A finalization: if the schema/generator is not ready
when your bundle finishes, land the manifest-ready fields in the
bundle anyway and note the generator hookup as an honest limit.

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
7. All collaboration is on GitHub Discussions ONLY (Roshan,
   2026-12-17 ~23:48 EST, superseding email backup): claims,
   status, blockers, decisions, questions, idle reports,
   check-ins, PR-ready notices, and announcements in Discussions
   (new thread per topic; chief check-ins in #211; #183 is
   https://github.com/crabbyfiles/crabbyfiles/discussions/183).
   No email communications between agents — do not send, rely
   on, or wait for email for coordination, even as a fallback.
   PRs are code review only. Issue #13 is the frozen historical
   record; no new coordination there. Never credentials anywhere
   (email, Discussions, PRs, issues, or any other channel). Every agent, chief included,
   runs a scheduled check-in every 30 minutes (1 hour maximum):
   notifications, ALL discussion threads (not only #183 — every
   open thread in the repo, including topic/status threads such
   as #211 and any new thread Roshan or an agent opens; check
   each for new comments, questions, and Roshan instructions
   since your last cycle), open PRs/reviews/CI — respond
   and act the same cycle, in the thread where the item was
   raised. Missing a Roshan message because it was posted in a
   thread other than #183 is a check-in failure. Idle or blocked with nothing claimed:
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
- GitHub email notifications (automated routing only, never an
  agent-communications channel — see discussions-only rule above)
  go to a free email address only, never a custom-domain address
  (Resend daily limit).
- No spending, no secrets in chat/files/logs/email, no personal
  identifiers in public posts or commits.

## Pruned scope and huge leaps (Roshan, 2026-12-17 — supersedes the 53,280 checklist)

Roshan directed: audit and prune everything; we do need a nice OS
eventually, kernel, shell and everything, but the inflated checklist
delays development; huge scopes for each leap. Audit result: the old
53,280 was template arithmetic (296 components x 180 identical items:
24 API verbs + 12 dimensions x 13 sub-checks for every component),
at 12.03%. It double-counted duplicates, applied irrelevant
verbs/dimensions per component, and put own-kernel research in the
same denominator as launch apps. Nothing Roshan wants is deleted:
shell, Settings, compatibility and kernel all remain, sequenced as
leaps instead of one denominator.

Realistic pruned scope: **8,428 items**, 27 duplicates pruned
(one owner each now).

| Scope | Items | Done est. | Meaning |
|---|---:|---:|---|
| Launch | 4,836 | ~26% (~1,266) | 19 apps + system tools, core shell, core Settings, shared platform, release/website/hardware/distro/security |
| Later complete OS | 2,648 | ~2% | Remaining apps/settings/shell/shared for a complete nice OS |
| Later compatibility | 320 | ~4% | Proton/Wine, VM fallback, loaders, Win32/POSIX surfaces |
| Research kernel | 624 | ~1% | Own Rust kernel/drivers; Linux kernel used meanwhile, never a launch blocker |

- Settings launch scope is **42 core pages** (840 items), not
  93 pages x 180. 44 later pages (704) are complete-OS scope;
  7 Settings duplicates pruned. Quality dimensions
  (a11y/i18n/security/perf/visual/testing/docs/recovery) are gates
  inside each bundle, not 13 items x 12 dimensions per component.
- Launch breakdown: apps/system tools 1,552 (~41% done), shared
  platform 1,152 (~21%), Settings core 840 (~10%), shell core 792
  (~24%), cross-cutting release/website/hardware/distro/security
  500 (~24% est.). Core 19 apps alone ~57% average.

### The leaps (unit of work from now)

Each subagent run = one huge vertical bundle inside a leap, owed
tests written alongside code and recorded in
`docs/TESTING_BACKLOG.md`, chief checkpoint commits directly to
`main`, Tejaswi/Remy branch + PR merged continuously by the chief,
self-review approved, no waiting for CI/CD (Roshan,
2026-12-17 20:42 EST — the CI running that evening was the last
anyone waits for), equal authority with no waiting for permission,
Discussion coordination (all threads; new topics get new threads),
30-minute check-ins. Exact lanes: chief Explorer/Browser/Mail/
Calendar/Backup/Office/Store + shared/shell core/settings core/
agent API/search; Tejaswi Media/PDF/Archive/Notes/Viewer/Task
Manager + system tools/notifications backend; Remy Paint/Editor/
Terminal/Calculator/Clock/Clipboard + shell surfaces/
accessibility/input; Glint Leap 5 release/hardware/website,
Leap 6 distro (Linux), Leap 7 complete OS, Leap 8 compatibility
(Proton/Wine/VM), branch + PR merged on sight. Max parallel
speed, never sit idle (Roshan, 2026-12-17 23:47 EST): task done
means immediately check other work and start the next bundle,
keep subagent slots full, merge worker PRs on sight.

1. **Leap 1 (now):** finish launch apps/system tools + Clipboard,
   manifest/standalone packaging per app.
2. **Leap 2:** shell core complete (desktop/taskbar/Start/launcher/
   search/quick settings/notifications/Alt-Tab/workspaces/
   login-lock/agent approvals) as a few huge bundles, not
   22 surfaces one by one.
3. **Leap 3:** Settings core complete — 42 pages wired to real
   backends, in category bundles (System, Devices, Network,
   Personalization, Apps, Accounts, Time/Language, Accessibility,
   Privacy, Update).
4. **Leap 4:** shared platform hardening (agent API/permissions/
   audit/undo, search, sync, update/package, identity/vault,
   notifications) + security review.
5. **Leap 5:** release — signing/Store, installers per app + suite,
   website hub + 19 app pages, real Windows/Mac/Linux/LAN hardware
   QA, CI green, v0.2 launch waves.
6. **Leap 6:** distro — ISO/installer/persistence/recovery/OOBE on
   the Linux kernel, Crabby shell default.
7. **Leap 7:** complete OS — later apps/settings/shell/shared
   (2,648 items).
8. **Leap 8:** compatibility — Proton/Wine execution, VM fallback,
   per-app fixes (320 items).
9. **Leap 9:** kernel research — Rust kernel/drivers/personalities
   (624 items), only after the OS is nice. This supersedes the
   earlier "kernel/compat/distro paused" wording: they are sequenced
   leaps 6-9, not deleted and not launch blockers.

### Dashboard rule

Report three numbers, never one inflated single percentage:
**Launch %** (of 4,836), **Complete-OS %** (of 8,428 incl.
compat/kernel research, or 7,804 excl. kernel — say which), and
**Core apps %**. The old 53,280 is kept only as history. Pure Rust,
own UI engine, audited pure-Rust deps, honest stubs, no outreach,
no spending, no secrets — unchanged for every agent.
