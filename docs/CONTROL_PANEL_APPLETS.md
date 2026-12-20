# Classic Control Panel Applets — registry, mapping & QA

Status: **catalogue wired into Settings** (model 2026-12-15; seventeen
later-applet models added 2026-12-18, completing the map; activation,
confirmation, and anchor wiring verified 2026-12-19). The 61 applets
render as registry rows under Default Apps > Control Panel; admin
applets (24) and Credential Manager render danger-styled, say they ask
for confirmation, and park in the pending-confirm dialog before
anything opens or launches. Settings-page applets carry their page and
anchor through activation and scroll the anchor row into view.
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
| Model only | 44 | `settings_*.rs` pure model exists; rendered UI / system wiring pending |
| Not implemented | 0 | No honest gaps remain in the catalogue |
| **Mapped total** | **61 / 61 = 100%** | Available alone is 13.1% — do not quote 100% mapped as "done"; 44 are model-only |

`coverage()` / `coverage_in(category)` compute this in code;
`validate_catalogue()` (unique ids/names, allowlisted targets,
status↔mapping agreement, no empty category) runs in tests and
should run in debug shell startup. Every mapped applet must
produce a launch plan and every gap must refuse with a reason —
both directions are test-asserted, so the table below cannot
silently drift from the code.

## 2. Applet catalogue

### System and Security

_total=22 avail=6 partial=4 model=12 gap=0_

| Applet | Classic ref | Status | Crabby equivalent | Admin |
|---|---|---|---|---|
| Administrative Tools | `Administrative Tools folder` | Model only (UI wiring pending) | Control Panel collection: admin | yes |
| Advanced System Settings | `sysdm.cpl (Advanced)` | Model only (UI wiring pending) | Settings > advanced#environment-variables | yes |
| Backup and Restore | `sdclt.exe` | Available | crabby-backup | no |
| BitLocker Drive Encryption | `BitLocker (Control Panel)` | Partial | Settings > privacy-security#device-encryption | yes |
| Computer Management | `compmgmt.msc` | Model only (UI wiring pending) | Control Panel collection: admin | yes |
| Defragment and Optimize Drives | `dfrgui.exe` | Model only (UI wiring pending) | Settings > storage#optimize | yes |
| Disk Cleanup | `cleanmgr.exe` | Model only (UI wiring pending) | Settings > storage#cleanup | no |
| Install Crabby Linux | `none (Crabby native)` | Partial | crabby-installer (dry-run prototype: digest-sealed manifest, real disk writes refused) | yes |
| Event Viewer | `eventvwr.msc` | Available | crabby-eventviewer | no |
| Group Policy Editor | `gpedit.msc` | Model only (UI wiring pending) | Settings > policy#computer | yes |
| Performance Monitor | `perfmon.msc` | Partial | crabby-task-manager | no |
| Recovery | `recovery (Control Panel)` | Available | crabby-recovery | yes |
| Registry Editor | `regedit.exe` | Model only (UI wiring pending) | Settings > config_editor#tree | yes |
| Services | `services.msc` | Available | crabby-services | yes |
| Storage Spaces | `Storage Spaces (Control Panel)` | Model only (UI wiring pending) | Settings > storage_spaces#pools | yes |
| System | `sysdm.cpl` | Model only (UI wiring pending) | Settings > system-update#about | no |
| System Configuration | `msconfig.exe` | Partial | Settings > apps#startup | yes |
| Task Scheduler | `taskschd.msc` | Model only (UI wiring pending) | Settings > scheduler#tasks | yes |
| Troubleshooting | `Troubleshooting (Control Panel)` | Model only (UI wiring pending) | Settings > troubleshooting#flows | no |
| Windows Defender Firewall | `firewall.cpl` | Available | crabby-firewall | yes |
| Windows Security | `wscui.cpl` | Available | crabby-security | no |
| Windows Update | `wuapp / Settings > Windows Update` | Model only (UI wiring pending) | Settings > system-update#updates | yes |

### Network and Internet

_total=4 avail=0 partial=1 model=3 gap=0_

| Applet | Classic ref | Status | Crabby equivalent | Admin |
|---|---|---|---|---|
| Internet Options | `inetcpl.cpl` | Partial | crabby-browser --settings | no |
| Network Connections | `ncpa.cpl` | Model only (UI wiring pending) | Settings > network#adapters | yes |
| Network and Sharing Center | `ncpa.cpl (sharing center)` | Model only (UI wiring pending) | Settings > network#status | no |
| Remote Settings | `sysdm.cpl (Remote)` | Model only (UI wiring pending) | Settings > remote#desktop | yes |

### Hardware and Sound

_total=13 avail=2 partial=2 model=9 gap=0_

| Applet | Classic ref | Status | Crabby equivalent | Admin |
|---|---|---|---|---|
| AutoPlay | `AutoPlay (Control Panel)` | Partial | Settings > devices#autoplay | no |
| Bluetooth & Devices | `Settings > Bluetooth & devices` | Model only (UI wiring pending) | Settings > devices#bluetooth | no |
| Color Management | `colorcpl.exe` | Model only (UI wiring pending) | Settings > color#profiles | no |
| Device Manager | `devmgmt.msc` | Available | crabby-devmgr | yes |
| Devices and Printers | `Devices and Printers` | Model only (UI wiring pending) | Settings > devices#printers | no |
| DirectX Diagnostic Tool | `dxdiag.exe` | Model only (UI wiring pending) | Settings > graphics_diag#report | no |
| Disk Management | `diskmgmt.msc` | Available | crabby-diskmgr | yes |
| Game Controllers | `joy.cpl` | Model only (UI wiring pending) | Settings > gaming#controllers | no |
| Keyboard | `main.cpl (Keyboard)` | Model only (UI wiring pending) | Settings > input#keyboard | no |
| Mouse | `main.cpl` | Model only (UI wiring pending) | Settings > input#mouse | no |
| Phone and Modem | `telephon.cpl` | Model only (UI wiring pending) | Settings > phone_modem#locations | no |
| Power Options | `powercfg.cpl` | Model only (UI wiring pending) | Settings > power_plans#plans | no |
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

_total=4 avail=0 partial=1 model=3 gap=0_

| Applet | Classic ref | Status | Crabby equivalent | Admin |
|---|---|---|---|---|
| Credential Manager | `Credential Manager (Control Panel)` | Model only (UI wiring pending) | Settings > accounts#credentials | no |
| Family Safety | `Family Safety (Control Panel)` | Model only (UI wiring pending) | Settings > family#children | yes |
| Mail | `mlcfg32.cpl` | Partial | crabby-mail | no |
| User Accounts | `netplwiz / User Accounts` | Model only (UI wiring pending) | Settings > accounts#users | yes |

### Appearance and Personalization

_total=8 avail=0 partial=1 model=7 gap=0_

| Applet | Classic ref | Status | Crabby equivalent | Admin |
|---|---|---|---|---|
| Display | `desk.cpl` | Model only (UI wiring pending) | Settings > display#resolution | no |
| File Explorer Options | `Folder Options (Control Panel)` | Model only (UI wiring pending) | Settings > explorer_options#view | no |
| Fonts | `Fonts (Control Panel)` | Model only (UI wiring pending) | Settings > fonts#families | no |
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

_total=3 avail=0 partial=0 model=3 gap=0_

| Applet | Classic ref | Status | Crabby equivalent | Admin |
|---|---|---|---|---|
| Character Map | `charmap.exe` | Model only (UI wiring pending) | Settings > charmap#browse | no |
| Ease of Access Center | `Ease of Access Center` | Model only (UI wiring pending) | Settings > accessibility#overview | no |
| Speech Recognition | `Speech Recognition (Control Panel)` | Model only (UI wiring pending) | Settings > speech#profiles | no |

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
item count + coverage ("61 items · 61 mapped · 0 not yet").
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

## 8. Wiring (done; verified 2026-12-19)

1. `lib.rs`: `pub mod settings_control_applets;` — done.
2. Settings renders the catalogue as registry rows
   (`ext.control_applets.*` under Default Apps) with panel search;
   the classic category/icon views above remain the layout spec for
   a dedicated Control Panel surface, not yet a separate window.
3. Activation: `plan_launch(id, &[])` → `AppletActivation` carrying
   `requires_confirmation` + page + anchor → pending-confirm dialog
   for admin/Credential Manager → execute plan / navigate to the
   anchor row / switch to collection filter → `record_launch` +
   persist state (only after confirmation, where required).
4. `UserState` persists in the settings file
   (`ext.control_applets.__state`); load prunes stale ids.
5. `crabby-shell settings applets [query]` lists the catalogue;
   `crabby-shell settings applet-plan <module>` reports read-only
   plan/status for the 16 applet-backend modules plus
   `graphics_diag` (inventory absent = explicit "not probed";
   no helper/process spawned).
6. As each `settings_*.rs` page gains a real backend, flip its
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

## 10. Known gaps (2026-12-19)

0 not-implemented: every applet maps to a sibling program, a
Settings page, or a collection. 44 applets are still `ModelOnly`
in catalogue status — their Settings pages render in the panel
and 16 applet modules have guarded file backends, but the
classic applet surface itself (a dedicated Control Panel window
with category/icon views) is not built, and several backends are
state-only with no external consumer driven (the rows and
`applet-plan` output say so). 8 Available + 9 Partial is the
honest "real equivalent" count; do not quote 61/61 mapped as
61 done. (Historical note: the 2026-12-15 draft of this section
reported 17 not-implemented / 27 model-only; superseded above.)
