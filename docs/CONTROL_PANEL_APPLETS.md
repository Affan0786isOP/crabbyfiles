# Classic Control Panel Applets — registry, mapping & QA

Status: **pure model landed, UI wiring pending** (2026-12-15).
Code: `crates/crabby-shell/src/settings_control_applets.rs`
(pure `std`, no new dependencies, no I/O, **no process execution**).
Companions: `docs/SETTINGS_CONTROL_PANEL.md` (integration contract),
`docs/DEVICE_MANAGER.md`, `docs/DISK_MANAGEMENT.md`,
`docs/EVENT_VIEWER.md`, `docs/FIREWALL.md`, `docs/SERVICES.md`,
`docs/SECURITY_CENTER.md`, `docs/RECOVERY.md`.

The registry exists so a user who thinks in classic Windows names
("Programs and Features", `appwiz.cpl`, "where is Device Manager?")
lands somewhere honest: a shipped Crabby sibling binary, a Settings
page deep-link, a collection view, or an explicit
*not implemented* with the reason — never a placebo tile.

## 1. Coverage (generated from the catalogue, not hand-counted)

61 applets catalogued (60 classic + 1 Crabby-native) across the 8 classic categories:

| Status | Count | Meaning |
|---|---:|---|
| Available | 8 | Sibling binary crate exists in the workspace |
| Partial | 9 | Equivalent covers part of the classic applet |
| Model only | 27 | `settings_*.rs` pure model exists; rendered UI / system wiring pending |
| Not implemented | 17 | Honest gap, reason carried in the mapping |
| **Mapped total** | **44 / 61 = 72.1%** | Available alone is 13.1% — do not quote 72.1% as "done" |

`coverage()` / `coverage_in(category)` compute this in code;
`validate_catalogue()` (unique ids/names, allowlisted targets,
status↔mapping agreement, no empty category) runs in tests and
should run in debug shell startup. Every mapped applet must
produce a launch plan and every gap must refuse with a reason —
both directions are test-asserted, so the table below cannot
silently drift from the code.

## 2. Applet catalogue

### System and Security

_total=22 avail=6 partial=4 model=5 gap=7_

| Applet | Classic ref | Status | Crabby equivalent | Admin |
|---|---|---|---|---|
| Administrative Tools | `Administrative Tools folder` | Model only (UI wiring pending) | Control Panel collection: admin | yes |
| Advanced System Settings | `sysdm.cpl (Advanced)` | Not implemented | not implemented: environment variables are shell config files today; no editor model yet | yes |
| Backup and Restore | `sdclt.exe` | Available | crabby-backup | no |
| BitLocker Drive Encryption | `BitLocker (Control Panel)` | Partial | Settings > privacy-security#device-encryption | yes |
| Computer Management | `compmgmt.msc` | Model only (UI wiring pending) | Control Panel collection: admin | yes |
| Defragment and Optimize Drives | `dfrgui.exe` | Not implemented | not implemented: no trim/defrag scheduling model; storage overview is in Settings > Storage | yes |
| Disk Cleanup | `cleanmgr.exe` | Model only (UI wiring pending) | Settings > storage#cleanup | no |
| Install Crabby Linux | `none (Crabby native)` | Partial | crabby-installer (dry-run prototype: digest-sealed manifest, real disk writes refused) | yes |
| Event Viewer | `eventvwr.msc` | Available | crabby-eventviewer | no |
| Group Policy Editor | `gpedit.msc` | Not implemented | not implemented: no policy engine by design; preferences are plain local config files | yes |
| Performance Monitor | `perfmon.msc` | Partial | crabby-task-manager | no |
| Recovery | `recovery (Control Panel)` | Available | crabby-recovery | yes |
| Registry Editor | `regedit.exe` | Not implemented | not implemented: no registry by design; configuration is documented local files | yes |
| Services | `services.msc` | Available | crabby-services | yes |
| Storage Spaces | `Storage Spaces (Control Panel)` | Not implemented | not implemented: no pooled-storage model; single-disk tools live in Disk Management | yes |
| System | `sysdm.cpl` | Model only (UI wiring pending) | Settings > system-update#about | no |
| System Configuration | `msconfig.exe` | Partial | Settings > apps#startup | yes |
| Task Scheduler | `taskschd.msc` | Not implemented | not implemented: no scheduler model yet; startup apps are in Settings > Apps | yes |
| Troubleshooting | `Troubleshooting (Control Panel)` | Not implemented | not implemented: no guided-diagnostics model yet | no |
| Windows Defender Firewall | `firewall.cpl` | Available | crabby-firewall | yes |
| Windows Security | `wscui.cpl` | Available | crabby-security | no |
| Windows Update | `wuapp / Settings > Windows Update` | Model only (UI wiring pending) | Settings > system-update#updates | yes |

### Network and Internet

_total=4 avail=0 partial=1 model=2 gap=1_

| Applet | Classic ref | Status | Crabby equivalent | Admin |
|---|---|---|---|---|
| Internet Options | `inetcpl.cpl` | Partial | crabby-browser --settings | no |
| Network Connections | `ncpa.cpl` | Model only (UI wiring pending) | Settings > network#adapters | yes |
| Network and Sharing Center | `ncpa.cpl (sharing center)` | Model only (UI wiring pending) | Settings > network#status | no |
| Remote Settings | `sysdm.cpl (Remote)` | Not implemented | not implemented: no remote-desktop host model | yes |

### Hardware and Sound

_total=13 avail=2 partial=2 model=5 gap=4_

| Applet | Classic ref | Status | Crabby equivalent | Admin |
|---|---|---|---|---|
| AutoPlay | `AutoPlay (Control Panel)` | Partial | Settings > devices#autoplay | no |
| Bluetooth & Devices | `Settings > Bluetooth & devices` | Model only (UI wiring pending) | Settings > devices#bluetooth | no |
| Color Management | `colorcpl.exe` | Not implemented | not implemented: no ICC profile model; display basics are in Settings > Display | no |
| Device Manager | `devmgmt.msc` | Available | crabby-devmgr | yes |
| Devices and Printers | `Devices and Printers` | Model only (UI wiring pending) | Settings > devices#printers | no |
| DirectX Diagnostic Tool | `dxdiag.exe` | Not implemented | not implemented: no hardware-diagnostics report model yet | no |
| Disk Management | `diskmgmt.msc` | Available | crabby-diskmgr | yes |
| Game Controllers | `joy.cpl` | Model only (UI wiring pending) | Settings > gaming#controllers | no |
| Keyboard | `main.cpl (Keyboard)` | Model only (UI wiring pending) | Settings > input#keyboard | no |
| Mouse | `main.cpl` | Model only (UI wiring pending) | Settings > input#mouse | no |
| Phone and Modem | `telephon.cpl` | Not implemented | not implemented: obsolete on modern hardware; no modem model planned | no |
| Power Options | `powercfg.cpl` | Not implemented | not implemented: no power-plan model yet; brightness lives in Settings > Display | no |
| Sound | `mmsys.cpl` | Partial | Settings > sound#output | no |

### Programs

_total=4 avail=0 partial=0 model=4 gap=0_

| Applet | Classic ref | Status | Crabby equivalent | Admin |
|---|---|---|---|---|
| Default Programs | `Default Programs (Control Panel)` | Model only (UI wiring pending) | Settings > apps#defaults | no |
| Programs and Features | `appwiz.cpl` | Model only (UI wiring pending) | Settings > apps#installed | yes |
| Startup Apps | `Task Manager > Startup` | Model only (UI wiring pending) | Settings > apps#startup | no |
| Turn Windows Features On or Off | `OptionalFeatures.exe` | Model only (UI wiring pending) | Settings > apps#optional-features | yes |

### User Accounts

_total=4 avail=0 partial=1 model=2 gap=1_

| Applet | Classic ref | Status | Crabby equivalent | Admin |
|---|---|---|---|---|
| Credential Manager | `Credential Manager (Control Panel)` | Model only (UI wiring pending) | Settings > accounts#credentials | no |
| Family Safety | `Family Safety (Control Panel)` | Not implemented | not implemented: no parental-controls model | yes |
| Mail | `mlcfg32.cpl` | Partial | crabby-mail | no |
| User Accounts | `netplwiz / User Accounts` | Model only (UI wiring pending) | Settings > accounts#users | yes |

### Appearance and Personalization

_total=8 avail=0 partial=1 model=5 gap=2_

| Applet | Classic ref | Status | Crabby equivalent | Admin |
|---|---|---|---|---|
| Display | `desk.cpl` | Model only (UI wiring pending) | Settings > display#resolution | no |
| File Explorer Options | `Folder Options (Control Panel)` | Not implemented | not implemented: CrabbyFiles view options live in the app; no shared settings model yet | no |
| Fonts | `Fonts (Control Panel)` | Not implemented | not implemented: no font catalogue model yet | no |
| Indexing Options | `Indexing Options (Control Panel)` | Model only (UI wiring pending) | Settings > search#indexing | no |
| Notification Area Icons | `Notification Area Icons` | Model only (UI wiring pending) | Settings > notifications#icons | no |
| Personalization | `Personalization (Control Panel)` | Partial | Settings > personalization#theme | no |
| Privacy | `Settings > Privacy` | Model only (UI wiring pending) | Settings > privacy-security#permissions | no |
| Taskbar and Navigation | `Taskbar and Navigation` | Model only (UI wiring pending) | Settings > multitasking#taskbar | no |

### Clock and Region

_total=3 avail=0 partial=0 model=3 gap=0_

| Applet | Classic ref | Status | Crabby equivalent | Admin |
|---|---|---|---|---|
| Date and Time | `timedate.cpl` | Model only (UI wiring pending) | Settings > time-language#date-time | yes |
| Language | `Language (Control Panel)` | Model only (UI wiring pending) | Settings > time-language#language | no |
| Region | `intl.cpl` | Model only (UI wiring pending) | Settings > time-language#region | no |

### Ease of Access

_total=3 avail=0 partial=0 model=1 gap=2_

| Applet | Classic ref | Status | Crabby equivalent | Admin |
|---|---|---|---|---|
| Character Map | `charmap.exe` | Not implemented | not implemented: no character-picker model yet | no |
| Ease of Access Center | `Ease of Access Center` | Model only (UI wiring pending) | Settings > accessibility#overview | no |
| Speech Recognition | `Speech Recognition (Control Panel)` | Not implemented | not implemented: no speech-recognition model | no |

## 3. Views and layout spec

Classic "View by" selector, top-right of the content pane:
**Category / Large icons / Small icons** (`ViewMode`). Geometry is
pinned by `layout_for(view, content_width_px)` so screenshot QA
compares against numbers, not vibes:

| View | Icon | Cell | Grouped | Content |
|---|---:|---:|---|---|
| Category | 32px | 360×72 | yes, 8 headings in classic order | Heading, up to 3 task links (first mapped applets), then all applets in the category |
| Large icons | 48px | 112×96 | no | Flat A–Z grid, name under icon (2 lines max, ellipsis) |
| Small icons | 16px | 220×28 | no | Flat A–Z list-grid, name right of icon, single line |

Columns = `max(1, content_width / cell_w)`. Chrome, Explorer-like:
breadcrumb `Control Panel` (+ `> Category` when drilled in),
search box top-right ("Search Control Panel"), left nav with
Favourites / Recent / Administrative Tools, status line showing
item count + coverage ("60 items · 43 mapped · 17 not yet").
Tiles for `NotImplemented` applets render at reduced opacity with
a "Not yet" badge and open an explanation card (reason + nearest
equivalent) instead of launching anything. `ModelOnly` tiles get
a "Preview" badge until their Settings page is wired; `Partial`
tiles show the scope note from the mapping on hover/focus.
Admin applets carry a shield glyph; activation goes through the
confirmation dialog (§5) before any plan is executed.
Keyboard: arrows move in grid order, Enter activates, type-ahead
jumps by name prefix, `Ctrl+F` focuses search, `Alt+1/2/3`
switches view. Favourite toggle is a star on hover/focus and in
the context menu; favourites and recent (cap 12, most-recent
first) persist via `UserState`'s line format — hand-editable,
corrupt-tolerant, unknown ids pruned on load.

## 4. Search and ranking

`search(query, limit)` over name, keywords, description,
category, id, and the classic reference (`appwiz.cpl` finds
Programs and Features). Weights are explainable and pinned in
`score_applet`: exact name 1000 > name prefix 600 > classic-ref
exact 500 > word prefix 450 > keyword exact 400 > name substring
350 > keyword prefix/substring 250/150 > description 80 >
category 60 > fuzzy subsequence 40. Multi-token queries get a
bonus when every token appears somewhere ("disk partitions" →
Disk Management). Ties break by name then id — never declaration
order — so results are stable as the catalogue grows. Empty
query = full A–Z list (the icon-view state). No results shows
the classic "No items match your search" plus the three nearest
fuzzy suggestions, never a blank pane.

## 5. Launch plans (shell-free, registry-authored)

`plan_launch(id, extra)` returns a `LaunchPlan` and nothing in
the module can execute it. Three kinds: `SiblingBinary`
(program + fixed argv), `SettingsDeepLink`
(`crabby://settings/<page>#<anchor>`, page allowlisted),
`Collection` (filtered registry view, e.g. Administrative Tools).
Safety rules, all test-pinned:

- Programs must be bare names in `ALLOWED_PROGRAMS`; paths,
  shells/launchers (`sh`, `bash`, `cmd.exe`, `powershell`,
  `rundll32`, `control.exe`, `xdg-open`, `sudo`, …) are refused
  by name in `SHELL_PROGRAMS`.
- Args: ≤4, ≤64 chars, slug-or-allowlisted-flag only
  (`--settings`, `--about`); shell metacharacters, quoting,
  expansion, redirection, URLs, `..`, and absolute paths refused.
- Caller-supplied extra arguments are refused unconditionally —
  plans are authored by the registry constants alone, so there
  is no injection surface for UI/agent/deep-link input to reach.
- Admin applets and Credential Manager set
  `requires_confirmation`; the integrator shows its elevation /
  confirmation UI, then executes with `Command::new(program)
  .args(args)` — never through a shell — and only then calls
  `UserState::record_launch`.

## 6. Credential Manager model

`CredentialVaultMeta` holds metadata only: id, kind
(Web/Windows/Generic/Certificate), target host/service,
username *hint* (rendered redacted, `a***@example.com`),
timestamps, and whether the keyring layer holds a secret. There
is deliberately no field that could contain a secret value;
targets smuggling URL userinfo or query strings are rejected on
insert. Reveal/edit of a real secret belongs to the platform
keyring layer behind its own confirmation, outside this module.

## 7. Agent surface (deny-by-default + audit)

`AgentGate` is the only agent-facing API: `list`, `search`,
`launch_plan`, `credential_meta` (target/kind/redacted user
only), `toggle_favourite`. Default policy is disabled **and**
rule-less — enabling the agent grants nothing until each action
gets an explicit `Allow` / `RequireConfirmation` rule. There is
no execute action and no reveal-credential action at all: both
are unrepresentable, not merely denied, so no policy edit can
enable them. Every attempt (allowed, denied, needs-confirmation)
appends an `AuditEntry`; search queries are logged by length
only unless `include_queries` is explicitly on. Enabled-without-
audit is a validation error and the gate refuses to construct.

## 8. Wiring (integrator checklist — not done in this change)

1. `lib.rs`: `pub mod settings_control_applets;`
2. Settings sidebar / Start: "Control Panel" entry rendering
   `category_view()` / `icon_view()` with `layout_for()`, search
   box bound to `search()`, view selector bound to `UserState.view`.
3. Activation: `plan_launch(id, &[])` → confirmation if
   `requires_confirmation` → execute plan / navigate deep-link /
   switch to collection filter → `record_launch` + persist state.
4. Persist `UserState::serialize()` next to the other settings
   files; load with `deserialize()` (prunes stale ids).
5. Agent API: expose `AgentGate` behind the same policy/audit
   config surface as the other `settings_*.rs` modules.
6. As each `settings_*.rs` page gets rendered UI, flip its
   applets from `ModelOnly` to `Partial`/`Available` in the
   catalogue — coverage numbers and this table regenerate from
   code; never edit the numbers by hand.

## 9. Screenshot QA matrix (Light / Dark / Glass)

Capture each row in all three themes at 100% and 125% scale;
fail on overlapping text, blank/glyph icons, or badge text
clipping. Glass additionally: tiles and headings must stay
legible over the wallpaper gradient (no text directly on
unblurred backdrop).

| # | Scene | Light | Dark | Glass | Checks |
|---|---|---|---|---|---|
| 1 | Category view, top (System and Security) | ☐ | ☐ | ☐ | 8 headings, task links, shield glyphs |
| 2 | Category view scrolled to Ease of Access | ☐ | ☐ | ☐ | Last block not clipped, scrollbar state |
| 3 | Large icons, full grid | ☐ | ☐ | ☐ | 48px icons, 2-line names, Not-yet/Preview badges |
| 4 | Small icons, full grid | ☐ | ☐ | ☐ | 16px icons, single-line ellipsis |
| 5 | Search "sound" / "appwiz.cpl" / nonsense | ☐ | ☐ | ☐ | Ranking, ref match, empty-state suggestions |
| 6 | Not-implemented explanation card (Fonts) | ☐ | ☐ | ☐ | Reason text, nearest equivalent link |
| 7 | Admin confirmation dialog (Services) | ☐ | ☐ | ☐ | Plan text `crabby-services`, cancel default focus |
| 8 | Favourites + Recent populated | ☐ | ☐ | ☐ | Star state, recent order, caps |
| 9 | Credential Manager list (redacted) | ☐ | ☐ | ☐ | No unredacted username anywhere |
| 10 | Narrow window (1 column) each view | ☐ | ☐ | ☐ | No horizontal scroll, chrome wraps |

## 10. Known gaps

17 not-implemented (see table): largest clusters are power
(Power Options), fonts/character map, task scheduling, remote
settings, and by-design absences (Registry Editor, Group Policy
— configuration is documented local files, and the tiles say
so). 27 model-only applets are the bigger honesty risk: the
models exist and are tested, but until the integrator renders
those Settings pages the tiles must keep their Preview badge.
Power Options and Fonts are the recommended next models —
both are high-frequency classic destinations with no current
equivalent at all.
