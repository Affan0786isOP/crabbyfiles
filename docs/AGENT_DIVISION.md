# Agent division of work

Two agent identities work on CrabbyFiles. Roshan directs both.
No outreach, marketing, or distribution work by either agent until
Roshan revives it. Product work only.

## Main Muse coordinator (crabbyfiles)

- Owns integration: merges finished branches into main, resolves
  conflicts, runs the full workspace test suite.
- Owns pushing to origin, CI verification, and fixing CI failures.
- Owns the Crabby Work Progress Tracker dashboard and evidence-based
  percentages, updated only after verified integration.
- Owns hourly checks: launches maximum parallel workers on distinct
  core-suite gaps, integrates finished branches first, cleans storage
  (build artifacts and merged worktrees only, never important files).
- Owns releases, packaging, signing, and store submission prep.

## Worker agent (crabbyfiles-agent)

- Collaborator with write access (not admin) on
  crabbyfiles/crabbyfiles. Accepts the invitation before first push.
- Takes distinct core-suite gap branches that the coordinator is not
  already working: one gap per branch, named `agent/<gap-slug>`,
  opened as a pull request for coordinator review and merge.
- Never pushes directly to main, never force-pushes, never merges
  its own pull requests.
- Each branch: implementation, tests, Light/Dark/Glass screenshot QA
  in `screenshots/` organized by OS function, gaps doc update.
- Reports branch, commit, test counts, and honest limits in the PR.
  No real-Windows/Mac claims from VM/CI evidence.

## Shared rules

- Depth-first core suite: Explorer, Browser, Mail, Calendar, Notes,
  Media, PDF, Archive, Backup, Store, Office, Terminal, Text Editor,
  Image Viewer, Task Manager, Paint, Calculator, Clock, Clipboard.
  Kernel, compatibility, and distro depth stay paused behind suite
  completion unless needed to unblock a core app.
- Pure Rust, own UI engine, audited pure-Rust dependencies only.
  No C, no frameworks, no webview. Honest stubs, never fake
  functionality. No app telemetry. No emojis in product UI.
- Visual quality is a hard standard: close to an actual operating
  system, Windows-familiar layout with Crabby identity. Fix overlap,
  blank icons, truncation, and low contrast before calling work done.
- Maximum parallel work on non-overlapping gaps. Check running
  branches before starting; do not duplicate or collide.
- Clean storage from time to time: remove `target/`, merged clean
  worktrees, and scratch. Keep source, screenshots, release assets,
  and docs.
- No spending, no secrets in chat/files/logs, no personal
  identifiers in public posts or commits.
