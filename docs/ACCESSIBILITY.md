# Accessibility: status and plan

Honest status as of 2026-12-15 (accessibility-bridges slice): all three
platform bridges now exist in code — AT-SPI (Linux, runs on the a11y
bus), UI Automation (Windows, COM provider behind `WM_GETOBJECT`), and
NSAccessibility (macOS, element tree on the content view) — and AT can
**operate** controls, not just browse: Action/Text/EditableText/Value/
Selection (AT-SPI), Invoke/Toggle/Selection/Value/RangeValue/
ExpandCollapse patterns (UIA), and press/focus/set-value
(NSAccessibility) all queue commands the app routes through the same
paths as keyboard input. But **none of it has been verified with a real
screen reader** (Orca/Accerciser, Narrator, VoiceOver): the Windows and
macOS bridges are compile-checked for their targets only and have never
run on those OSes. Nothing in this document should be read as
"accessibility is done."

## What exists

- **Accessibility tree in the app** (`crates/app/src/a11y.rs`): built
  from live UI state on every redraw — window, tab list, toolbar,
  sidebar places, column headers, file rows (viewport + focused row),
  preview group, dialogs, status bar — with names, values, states, and
  bounds. Keyboard focus traversal (Tab/Shift+Tab) with a visible ring
  covers the same controls. `CRABBY_A11Y_DUMP=1` prints the tree with
  its AT-SPI payloads.
- **Two-way model** (`crates/ui/src/accessibility.rs`): `A11yShared`
  holds the latest snapshot plus a bounded AT command queue
  (`A11yCommand`: activate/focus/set-text/set-selection/set-value/
  select-child/select-all/clear). Nodes carry a stable semantic
  `action_id` (`nav.back`, `row:/path`, `field.search`, ...) used by
  commands and exposed as AT-SPI `AccessibleId` / UIA `AutomationId` /
  NSAccessibility identifier, a `RangeValue` for scroll/progress
  nodes, and character-offset text selection for fields. The app
  drains commands each frame and applies them via
  `activate_kb_focus`/`menu_action`/field editing, so AT activation
  cannot diverge from keyboard behavior.
- **Tree types** (`crates/ui/src/accessibility.rs`): roles (including
  toggle button, distinct from check box), names, values, states
  (focused/selected/checked/expanded/disabled/read-only/
  multi-selectable), bounds, builder, focusable queries. Pure data,
  no platform coupling. Toolbar pane toggles are toggle buttons, view
  modes are radio buttons, Settings is a plain button, the file list
  is multi-selectable, the active sort header keeps its `selected`
  state on the wire, and a pinned tab is announced via its description
  instead of a `checked` flag AT-SPI would drop.
- **WCAG AA text contrast** (`crates/ui/src/theme.rs`, enforced by
  `all_themes_meet_wcag_aa_text_contrast`): text/muted/faint/danger
  tokens clear 4.5:1 on every effective (composited) surface in
  Light, Dark, and Glass, including hover and selected rows.
  `with_accent` shades user accents until they clear AA as text and
  weakens the selection tint until row text clears AA on it, so
  custom accents cannot reintroduce illegible rows. Disabled
  controls remain dimmer (WCAG-exempt).
- **Roving tabindex** for the file list: one Tab stop for the whole
  list, arrow keys (plus Home/End/PageUp/PageDown) move within it,
  and the focus ring / AT focus follows arrow-key selection.
- **Tree coverage** includes the context menu (items, highlight,
  checked/disabled, shortcuts), command palette (query + matches),
  confirm-delete dialog (title, restore note, both buttons), and
  the selection count in the status bar.
- **D-Bus wire codec** (`crates/platform/src/dbus.rs`): message
  framing, signatures, variant/struct/array/dict values with spec
  alignment, SASL `AUTH EXTERNAL` bytes. Verified against a real
  `dbus-daemon` in addition to unit tests.
- **D-Bus client connection** (`crates/platform/src/dbus_client.rs`):
  bus-address parsing (unix path/abstract, tcp), SASL EXTERNAL auth,
  `Hello`, framed send/receive, synchronous method calls with
  interleaved-message queueing, `RequestName`/`AddMatch`. Tested
  against a fake bus and a real `dbus-daemon` (including a call routed
  by the daemon back to our own well-known name).
- **AT-SPI mapping + reply payloads** (`crates/ui/src/atspi.rs`):
  roles/states map to `AtspiRole`/`AtspiStateType` wire values; pure
  builders produce the payloads for `GetRole`, `GetRoleName`, the
  `Name`/`ChildCount`/`Parent` properties, `GetChildren`,
  `GetChildAtIndex`, `GetState`, `GetAttributes`, `GetInterfaces`,
  `Component.GetExtents`.
- **AT-SPI runtime server** (`crates/ui/src/atspi_server.rs`, Unix
  only): background thread that discovers the a11y bus
  (`$AT_SPI_BUS_ADDRESS`, else `org.a11y.Bus.GetAddress` on the session
  bus, respecting `org.a11y.Status.IsEnabled` unless
  `CRABBY_A11Y_FORCE=1`), embeds with the registry via
  `org.a11y.atspi.Socket.Embed`, and serves from the latest tree
  snapshot:
  - `/org/a11y/atspi/accessible/root`: synthesized Application object
    (`ToolkitName`/`Version`/`AtspiVersion`, `GetLocale`, `GetId`)
    plus `Cache.GetItems` for the whole tree.
  - Every node: `Accessible` (role/name/children/index/relations/
    state/attributes/application/interfaces; the `Description`
    property and the Cache description field carry the node's value —
    file kind/size, place path, field contents, status detail — which
    previously never reached the wire) and `Component`
    (extents/position/size/contains/accessible-at-point/layer/alpha;
    geometry `Set*` honestly returns `false`).
  - `org.freedesktop.DBus.Properties` Get/GetAll (read-only except
    `Value.CurrentValue`),
    `Introspectable`, `Peer`.
  - Snapshot-diff events (`atspi::diff_events`, emitted by the
    server on every publish): `ChildrenChanged` add/remove,
    `StateChanged` (focused/checked/selected/expanded/enabled/
    sensitive), `PropertyChange` (accessible-name/-description/
    -value), `TextChanged` insert/delete with character offsets,
    `TextCaretMoved`/`TextSelectionChanged`, `SelectionChanged`
    on containers, `BoundsChanged`, `Announcement` for
    live-region nodes (`A11yNode.live`, polite/assertive), and
    `Cache` AddAccessible (full cache-item struct) /
    RemoveAccessible, plus `Cache.Ready` after embedding and the
    legacy `Event.Focus:focus` when a node gains focus. Identity
    for diffing is the stable `action_id` when present; a
    renumbered node is remove+add so the cache never points at a
    stale path. The first snapshot emits no diff events (clients
    use `Cache.GetItems`). Capped at 2048 events per snapshot,
    structural events first.
  - Reconnects with backoff if the bus drops; no bus / no registry /
    accessibility disabled all degrade quietly (the app never fails
    because assistive tech is absent). `CRABBY_A11Y_DISABLE=1` opts
    out, `CRABBY_A11Y_DEBUG=1` logs connection problems.
  - Tested end-to-end against a fake a11y bus in-process
    (auth/Hello/Embed, then AT-style `GetRole`, `Name`, `GetChildren`,
    `Parent`, `GetExtents` calls, and focus-signal capture).
  - **Action/Text/EditableText/Value/Selection now answer** and are
    advertised only where they work: Action on actionable nodes
    (stable id + enabled; `click`/`toggle`/`activate` names),
    Text + EditableText on fields (character-offset slicing,
    caret/selection, insert/delete/set-contents; clipboard
    copy/cut/paste honestly return `false`), Value on range nodes
    (the file-list scroll bar; `CurrentValue` is writable),
    Selection on the file list / places / tab list.
    `Component.GrabFocus`/`ScrollTo` queue a focus command instead
    of returning `false`. A `true` reply means "queued"; the next
    snapshot shows the result.
- **Windows UIA provider** (`crates/ui/src/uia.rs`): pure-Rust COM
  FFI declarations (no `windows` crate), following the
  `platform::windows_com` pattern — vtables and mapping compile and
  are unit-tested on Linux, only `UiaReturnRawElementProvider` /
  BSTR / SAFEARRAY / event raising are `cfg(windows)`. The Win32
  backend answers `WM_GETOBJECT` through a handler the app
  registers. Served: `IRawElementProviderSimple`/`Fragment`/
  `FragmentRoot`, Invoke/Toggle/Selection/SelectionItem/Value/
  RangeValue/ExpandCollapse patterns (same gating as AT-SPI),
  property mapping (control type, name, automation id, bounding
  rectangle with client origin, pattern availability, toggle/
  selection/range state), navigate/runtime-id (hashed from the
  stable id)/element-from-point/get-focus, and focus-change event
  raising from the app loop. **Never run on Windows or against
  Narrator**; the Text pattern is declared but not served.
- **macOS NSAccessibility bridge** (`crates/ui/src/ns_accessibility.rs`):
  runtime-registered `CrabbyA11yElement` (`NSAccessibilityElement`
  subclass) per tree node, installed as the content view's
  `accessibilityChildren` and rebuilt when the snapshot generation
  changes; role/subrole/label/value/identifier/frame-in-parent/
  enabled/focused/selected, `accessibilityPerformPress`,
  `setAccessibilityFocused:`, `setAccessibilityValue:`, and
  layout/focus change notifications. The mapping layer is tested
  on Linux. **Never run on a Mac or against VoiceOver**; frames use
  `accessibilityFrameInParentSpace` relative to the parent node
  (flipped-view behavior unverified), element identity churns on
  rebuild, and there is no text-marker/range support.
- **Keyboard audit fixes**: Tab/Shift+Tab move through an open
  context menu instead of falling through to focus traversal behind
  it; modal overlays (settings, properties, confirm-delete, wizard,
  compare, organize, global search, tag/batch/network/speed
  dialogs, quicklook, menu, palette, nearby) suppress the focus
  ring and block Tab traversal of the controls underneath. The
  rename field and file-list scroll bar joined the tree.

## What does not exist yet

- **No verification with real assistive technology.** Orca/Accerciser
  have not been run against the bridge; role/state choices follow GTK
  conventions but are unproven, and event shapes (especially the
  5-argument event signature) need a real client to confirm.
- **AT operation is queued, not synchronous.** DoAction/Invoke/press
  return after queueing; if the app is busy or the node vanished,
  the command is dropped silently. There is no completion or error
  channel back to the AT client.
- **Events are diff-derived, not app-native.** Children/text/
  selection/property/state/bounds/announcement and Cache
  add/remove signals now fire from snapshot diffs, but a change
  that happens and reverts between two publishes is invisible,
  and the app does not yet mark any node as a live region, so
  `Announcement` is bridge-ready but unused by the app.
- **Node ids are only as stable as the tree shape.** The app's tree
  builder renumbers by position, so a structural change (tab opened,
  rows scrolled) can make an object path refer to a different node.
  Stable ids keyed by control/file identity are needed.
- **Extents are window coordinates** for every `coord_type`; the app
  does not track its screen position, so screen-coordinate queries
  (magnifiers) will be wrong by the window offset.
- **UIA/NSAccessibility are unverified skeletons.** Both compile for
  their targets and their mapping/COM logic is unit-tested on Linux,
  but neither has run against Narrator/VoiceOver; GUIDs, vtable
  layouts, frame conversion, and event shapes are from headers/docs,
  not from a working session. UIA has no Text/Grid/Table patterns;
  NSAccessibility has no text markers, announcements, or stable
  element identity across rebuilds.
- **Tree model gaps**: no description/help text distinct from value,
  no heading levels, no table row/column structure, no live-region
  politeness (status changes are not announced). Range values and
  text caret/selection ranges now exist on `A11yNode`.

## Wiring (2026-12-16, morning3/a11y-wiring)

The overnight6 model pieces (focus registry, semantics, AAA
high-contrast palettes, reduced motion/text scaling) are now
wired into the surfaces instead of sitting beside them:

- **Shared controller** (`crates/ui/src/a11y_wiring.rs`,
  `A11ySurface`): one object per surface owning the focus
  registry, accessibility settings resolution, announcements
  and sticky/slow/bounce key aids. Entries re-sync per layout
  with focus preserved by stable `action_id`; the ring honours
  modality (suppressed after pointer focus) and the user's
  focus-indicator preference; themes/durations resolve through
  it so high contrast, reduced transparency, reduced motion
  and text scale cannot be forgotten per-surface.
  `publish_semantics` enriches (set position, current markers,
  orientation), audits, and converts the rich tree; set
  position/current/shortcut/heading/level/required now fold
  into the bridge description channel instead of being dropped.
- **Explorer** (`crates/app/src/a11y.rs`): Tab/Shift+Tab route
  through the registry (tabs and sidebar places are roving
  groups — one Tab stop each, arrows move inside; the file
  list keeps its roving row), Alt+letter access keys focus
  controls (Alt+N new tab, Alt+B back, Alt+F forward, Alt+U
  up, Alt+R refresh, Alt+D address, Alt+E search, Alt+H show
  hidden, Alt+S settings), arrows on non-list controls move
  focus spatially/groupwise instead of moving the file
  selection, pointer clicks record pointer modality, and the
  focus ring uses the Settings focus-highlight thickness/
  always-visible preference. Settings > Accessibility > High
  contrast now actually applies (Desert for light themes,
  Night Sky for dark/glass, AAA, opaque) live, as do focus
  highlight and large pointer. The published tree goes through
  the semantics layer (set position/current/shortcuts reach
  AT), the status bar is a polite live region, and navigation
  queues a live-region announcement.
- **Suite UI** (`crates/crabby-suite-ui/src/a11y.rs`,
  `SuiteA11y`): the click-hit registry is the single source
  for pointer, keyboard and AT. `Hits::push_semantic` carries
  label/role/state/access-key/group/shortcut; `SuiteA11y`
  syncs hits into focus entries + a semantics tree, routes
  Tab/arrows/Home/End/PageUp/PageDown/Alt+letter/Enter/Space,
  paints the modality-aware ring, and resolves palette/theme
  with high contrast (AAA, opaque), reduced transparency,
  reduced motion and text scale from the shared settings file
  (`SuiteA11y::load`). Suite apps still have to adopt
  `push_semantic` + key routing per app — the shared path
  exists and is tested, per-app adoption is the remaining
  work, and plain `push` controls are flagged by the audit.
- **Crabby Notes** (release/notes-a11y, following the Clock
  pattern): adopted `SuiteA11y` over a semantic hit registry
  rebuilt each frame in Tab order — theme radios, sidebar
  views, New Notebook, New Note, search, note cards, title,
  Pin/Archive/Trash/Export, Add Tag, inspector tabs, body,
  checklist boxes and open-panel controls, with
  name/role/selected/checked state. Tab/Shift+Tab traverse
  with a visible ring, arrows move within the roving groups
  (selection follows focus), Enter/Space and AT
  Action/EditableText/Selection commands activate through the
  same `activate` path as pointer clicks, and the tree is
  published to the AT-SPI bridge on Unix. Honest limits: the
  body/title/search expose names (search/title include their
  text) but no caret/selection interface, an open inspector
  panel is not focus-trapped, and no real screen reader has
  verified any of it.
- **Crabby Archive** (agent/archive-a11y, 2026-12-17, issue
  #9): adopted `SuiteA11y` over a semantic hit registry
  rebuilt each frame in Tab order — command bar (Extract
  All/Selected, Test, Inspect, Format, Level, Create, Clear
  Queue, Theme), create-queue remove controls, filter entry,
  Sort/Preview/overwrite, visible entry rows as a roving
  list (name/size/method/protection, selected state), and
  the status bar, with honest disabled states (Create with
  an empty queue, Extract Selected/Preview with no
  selection). Tab/Shift+Tab traverse with a visible ring,
  arrows/Home/End/PageUp/PageDown move within groups with
  selection following focus in the entry list (paging and
  edge arrows scroll so every entry is reachable),
  Alt+E/T/I/P/F mnemonics focus, Enter/Space and AT
  Action/EditableText/Selection commands activate through
  the same `activate` path as pointer clicks, and the tree
  is published to the AT-SPI bridge on Unix. Inspect,
  preview and password dialogs are modal in the registry
  (only their own controls reachable, focus lands inside on
  open and returns on close; inspect/preview gained visible
  Close buttons). The password field's accessible name
  carries only a character count — the password never
  reaches the tree, a status string, or a log, and AT
  SetText lands in the masked prompt buffer only. Honest
  limits: only visible entry/queue rows are in the tree,
  the filter/password fields expose no caret/selection
  interface, multi-select is pointer-only (Ctrl+click), and
  no real screen reader has verified any of it.

- **Crabby Task Manager** (agent/taskmgr-a11y, issue #9):
  adopted `SuiteA11y` over a semantic hit registry rebuilt
  each frame — theme radios, Refresh, tab strip, summary
  cards, search field, sort headers, visible process rows
  (name/pid/state/CPU/memory in the accessible name), and
  Suspend/Priority/End/Force actions with armed and disabled
  states. Tab/Shift+Tab traverse with a visible ring, arrows
  move within roving groups (selection follows focus in the
  process list), Alt+R/Alt+S mnemonics, Enter/Space and AT
  Action/EditableText/Selection commands activate through the
  same path as pointer clicks, typing searches only while
  search is focused, and the tree is published to the AT-SPI
  bridge on Unix. Honest limits: only visible rows are in
  the tree, graphs/cards expose summary names not data
  series, and no real screen reader has verified any of it.

- **Crabby Backup** (agent/backup-a11y, following the
  Clock/Notes pattern): adopted `SuiteA11y` over a semantic
  hit registry rebuilt each frame in Tab order — theme radios,
  header Back up / Run demo backup, visible job rows (name,
  status, schedule, last run, snapshot, files, size) as a
  roving list, Previous/Next paging with honest disabled
  states, selected-job detail label, Back up/Verify/Restore/
  Health, and the status bar. Tab/Shift+Tab traverse with a
  visible ring, arrows move within theme/job/policy groups
  (selection follows focus; job arrows step past the visible
  rows and focus follows), Alt+B/V/R/H/P/N mnemonics,
  Enter/Space and AT Action/Focus/Selection commands activate
  through the same `activate` path as pointer clicks, and
  the tree is published to the AT-SPI bridge on Unix.
  Restore-plan and Health dialogs are modal in the registry
  (background controls unregistered), focus lands inside on
  open and returns on close. Palette resolves through the
  accessibility settings (high contrast / reduced
  transparency). Honest limits: only visible job rows are in
  the tree, detail/history/health text is exposed as summary
  labels (no caret/selection interface; Backup has no text
  fields, so EditableText is unhandled), and no real screen
  reader has verified any of it. Screenshots:
  `screenshots/apps/backup/backup-a11y-focus-{light,dark,glass}.png`.

- **Crabby Store** (agent/store-a11y, following the
  Clock/Notes/Backup pattern): adopted `SuiteA11y` over a
  semantic hit registry rebuilt each frame in Tab order —
  search text field, nav views as a roving list (Updates
  carries its pending count), visible app cards/rows (name,
  category, version, availability, install state, tagline)
  as a roving list with per-app action buttons naming their
  app, detail Back/action/Uninstall with summary/About/facts
  labels, Check for updates (disabled while checking), the
  update-channel button, Library Verify/Reclaim (two-step
  arm state announced) with the integrity-audit summary
  label, and the status bar. Tab/Shift+Tab
  traverse with a visible ring, arrows move within the nav /
  app-list / channel groups (selection follows focus; Enter
  opens the focused app), Alt+F/B/C/U mnemonics, Ctrl+F
  focuses search, Enter/Space and AT Action/Focus/Selection/
  EditableText (search) commands activate through the same
  path as pointer clicks, and the audited tree is published
  to the AT-SPI bridge on Unix (`CRABBY_A11Y_DISABLE=1` opts
  out). The update-channel dialog is modal in the registry
  with focus-on-open and return-on-close, rollback consent
  checkboxes carry checked state, and the suite palette
  (buttons, nav rows, dialog) honours high contrast / reduced
  transparency. The legacy invisible detail-Uninstall click
  target is gone; Uninstall registers only while painted.
  Honest limits: only visible cards/rows are in the tree,
  detail text is summary labels, search has no caret/
  selection interface, and no real screen reader (Orca/
  AT-SPI desktop, Narrator, VoiceOver) has verified any of it.

- **Crabby Calculator** (agent/calculator-a11y, following the
  Clock/Notes pattern): adopted `SuiteA11y` over a semantic hit
  registry rebuilt each frame in Tab order on all six tabs —
  theme radios, tab strip, the expression display as a text
  field (name carries expression, result, angle mode and
  memory; EditableText set-text replaces the expression), Copy,
  memory row with honest disabled states, standard/scientific
  keypads with spoken names (Divide, Square root, Memory
  recall), unit category/from/to radio groups and digit pad,
  programmer base/word radios, bitwise ops, digit pad (invalid
  digits disabled) and bit toggles with on/off state, graph
  expression field, presets and legend select/show/remove,
  date/loan steppers named with current values, dataset field,
  history rows as a roving list, and the status bar.
  Tab/Shift+Tab traverse with a visible ring (Tab previously
  cycled app tabs; arrowing inside the strip selects the tab),
  arrows move within roving groups (keypad, tab strip, radio
  groups; selection follows focus), Space presses the focused
  control, Alt+C/Alt+E copy/evaluate, and AT
  Action/Focus/EditableText/Selection commands activate
  through the same `activate` path as pointer clicks; the tree
  is published to the AT-SPI bridge on Unix. Calculator-native
  input is preserved: digits/operators type the expression
  wherever focus is, Enter still evaluates on Standard/
  Scientific (Space presses a focused key), and Backspace/
  Escape/Ctrl+C/Ctrl+V are unchanged. Palette resolves through
  the accessibility settings (high contrast / reduced
  transparency). Honest limits: no caret/selection interface
  on the text fields, graph curves and statistics/date/loan
  results are summary labels, only visible history rows are in
  the tree, and no real screen reader has verified any of it.
  Screenshots:
  `screenshots/apps/calculator/calculator-a11y-focus-{light,dark,glass}.png`.

Still owed, unchanged: **no verification with a real screen
reader** (Orca/Accerciser, Narrator, VoiceOver). Nothing here
claims it.

## Input-path wiring (2026-12-16, morning5/a11y-input)

Sticky/slow/bounce keys are no longer models beside the input
path; Explorer routes every platform key event through them:

- **Pipeline** (`crates/ui/src/input_aids.rs`, `InputAids`,
  owned by `A11ySurface`): a modifier pressed and released
  alone is a sticky tap (latch, then lock, then release); a
  modifier held during another key is an ordinary chord and
  never latches. Delivered keys carry latched/locked modifiers
  merged in, latches consumed on delivery. Slow keys hold the
  press pending and deliver on poll once the accept delay
  elapses (early release discards); bounce keys suppress a
  same-key repeat inside the window. Auto-repeat of a pending
  slow key does not restart its timer.
- **Explorer** (`crates/app/src/a11y.rs`, main loop): key-down
  goes through `process_key_down`, key-up through
  `process_key_up` (releases were previously ignored entirely),
  slow keys poll every loop iteration with a 10 ms wake while
  pending. Companion text is gated: buffered while a slow key
  is pending, dropped after a sticky shortcut or bounce
  suppression, uppercased after sticky Shift. Latched/locked
  modifiers show as status-bar pills (outlined/filled) and are
  announced on the live region.
- **Settings**: Settings > Accessibility gained Sticky keys /
  Slow keys / Bounce keys toggles (nine compact rows), persisted
  as `accessibility.sticky_keys` / `slow_keys` /
  `slow_keys_delay_ms` / `bounce_keys` /
  `bounce_keys_window_ms` (delays clamped 50-5000 ms, config
  only for now) and resolved into `a11y_settings()` instead of
  the previous hardcoded off/default.
- **Screenshots**: `screenshots/accessibility-i18n/
  a11y-input-{light,dark,glass}.png`, live-state panel driven
  by a real `InputAids` run (Ctrl latched, Shift locked).

Honest limits: modifier presses arrive as backend-coded
`Key::Unknown` (Windows VK, X11 keysym, Wayland evdev — all
recognised); the macOS backend emits no modifier-only events
yet, so sticky taps cannot be detected there until the
platform layer sends them. Suite apps do not yet route keys
through `InputAids` (Explorer only). Slow-key delivery
granularity is the loop poll (~10 ms while pending). Mouse
keys remain settings-only. Real-AT verification (issue #9)
is still owed.

## Ranked gaps (2026-12-15, after bridges slice)

1. **No real-AT verification anywhere.** Orca/Accerciser, Narrator,
   and VoiceOver have not been run against any bridge. This is the
   top gap: role/state/event choices follow GTK/UIA/AppKit
   conventions but are unproven, and the Windows/macOS code paths
   have never executed.
2. **UIA/NSAccessibility events are still focus/layout-only**
   (AT-SPI now emits the full diff event set above). Narrator/
   VoiceOver clients must still poll for structural changes, and
   no app node is marked live-region yet.
3. **Tree coverage is partial.** Breadcrumbs, preview contents (empty
   group), shelf, operation progress, and most dialogs' inner
   controls are absent; dialogs are single leaf nodes (confirm-delete
   and the palette/menu/rename/scroll-bar are covered).
4. **Node ids are only as stable as the tree shape** for object
   paths/providers without an `action_id`; commands and automation
   ids use the stable semantic id, but a held AT-SPI object path or
   UIA fragment for a structural node can still retarget after
   scrolling/tab changes.
5. **Extents are window coordinates** at the model level; UIA adds
   the client origin on Windows, AT-SPI reports window coordinates
   for every `coord_type` (magnifiers will be wrong by the window
   offset), and NSAccessibility frame-in-parent conversion is
   unverified.
6. **Model gaps**: no help text, heading levels, table structure,
   live regions; the terminal is exposed as a single-line entry,
   which misdescribes it (and is not editable through AT).

## Contrast (WCAG ratios, computed from `crates/ui/src/theme.rs`)

Glass surfaces are translucent, so Glass ratios composite them over
the theme background (`#122238`); a lighter wallpaper/gradient stop
behind the window would lower them. Dialogs are opaque
(`dialog_surface`/`dialog_card`), so dialog text is stable.

| Pair | Light | Dark | Glass |
| --- | --- | --- | --- |
| text on content | 17.2 | 14.9 | 14.5 |
| text_muted on content | 6.6 | 8.9 | 8.7 |
| text_faint on content | **3.5** | 5.3 | 5.2 |
| text_faint on selected | **2.8** | **4.1** | **3.3** |
| accent (focus ring/links) on content | 5.7 | 7.5 | 7.2 |
| accent_text on accent | 5.7 | 6.5 | 6.5 |
| danger on content | 4.8 | 5.4 | 5.3 |
| text on dialog / dialog card | — | — | 13.0 / 11.0 |
| text_faint on dialog card | — | — | **3.9** |

Normal text needs 4.5:1. Body and muted text pass everywhere;
`text_faint` (hints/placeholders/disabled labels) fails in Light
(3.5:1 on content) and on selected rows in all themes. Fixing it
means darkening Light `text_faint` toward ~`#6e6e6e` (4.5:1 on white)
or restricting faint to large/decorative text — a theme-token change
left for the theme owner, not done in this slice. Borders are
~1.2–2.2:1, fine for decoration but too faint to be the only cue for
a control boundary.

## Plan, in order

1. **Verify with real AT**: Accerciser + Orca on Linux, Narrator +
   Accessibility Insights on Windows, VoiceOver + Accessibility
   Inspector on macOS; fix role/state/event mismatches they reveal.
2. **Change events from snapshot diffs**: children/text/selection/
   property events (AT-SPI + `Cache` add/remove, UIA structure/
   property changed, NSAccessibility announcements), so clients
   stop polling.
3. **Tree coverage**: dialog inner controls, breadcrumbs, preview
   contents, operation progress (with range values), shelf.
4. **Screen-coordinate extents** on AT-SPI once the platform layer
   reports window position; verify NSAccessibility frames.
5. **UIA Text pattern** (ITextProvider/ITextRangeProvider) and
   NSAccessibility text markers, once field editing through AT is
   proven with real clients.
6. **Model extensions** as the bridges demand them: descriptions,
   levels, table structure, live regions.
7. **Localized role names** (`GetLocalizedRoleName`) once the i18n
   catalogs carry UI strings.

## Design rules

- One tree, two bridges: platform code translates, it does not invent
  structure. If AT-SPI and UIA disagree, the tree is missing a field.
- Keyboard parity: anything reachable by pointer is reachable and
  operable by keyboard, and therefore by AT action invocation.
- No silent advertising: only claim interfaces/patterns that actually
  answer correctly.

## Update 2026-12-16 (overnight6, accessibility-input slice)

Additive models landed in `crates/ui` (no existing widget was
restyled or changed; `lib.rs` only gained module declarations
and re-exports). **None of this is wired into the app/shell
yet** — the models are tested and screenshot-proven headlessly
on the VM, and wiring them into Explorer/Settings is the next
slice. Nothing here is real-AT, real-Windows or real-Mac proof.

- **Focus order / keyboard navigation registry**
  (`crates/ui/src/focus_nav.rs`): tab order with positive
  `tab_index` priority and `tab_index < 0` arrow/programmatic-
  only entries, disabled/hidden skipping, modal scope stack
  with trap + focus restore (AT focus cannot escape a modal),
  roving-tabindex groups (one Tab stop, arrows/Home/End/
  PageUp/PageDown inside, active member remembered), spatial
  arrow navigation for grids (primary-axis gap + perpendicular
  penalty + alignment bonus, RTL mirroring), Alt+letter access
  keys cycling duplicates, focus-visible modality (ring after
  keyboard/AT focus, not after pointer), vanished-focus repair,
  and `from_a11y_tree` so keyboard order, AT order and the
  semantics tree share one source. The old flat `FocusManager`
  remains for existing callers.
- **Semantics model** (`crates/ui/src/semantics.rs`): rich node
  above `A11yNode` — description/help distinct from value,
  heading levels, labelled-by/described-by, pos-in-set/set-size,
  tree level, orientation, required/invalid+error, busy,
  aria-current, hidden/presentational, shortcut, placeholder.
  Converts down to `A11yNode` for today's bridges (description
  folds into the value/Description channel, hidden pruned) and
  lifts snapshots back up. Includes ARIA-style accessible
  name/description computation, document + visual (row-grouped,
  RTL-aware) reading order, an announcement queue (polite
  coalescing/expiry, assertive pre-emption, bounded), and
  `audit_tree`, a lint pass (unnamed interactive, duplicate
  action_id, dangling relations, placeholder-as-label, nested
  interactive, heading skips, structural parent rules, range /
  set-position / validity sanity) so surfaces can fail unit
  tests instead of screen-reader users. This closes the
  "model gaps" item above at the model level; bridges still
  need to expose the new fields natively (AT-SPI relations,
  UIA HelpText/HeadingLevel, NSAccessibility help) before AT
  sees them.
- **Settings model** (`crates/ui/src/a11y_settings.rs`): one
  `AccessibilitySettings` object — high contrast (four
  Windows-family palettes: Night Sky, Aquatic, Desert, Dusk;
  every text token clears WCAG AAA 7:1 on every surface and
  borders clear 4.5:1, enforced by test; fully opaque),
  reduced motion and reduced transparency as
  `System | On | Off` preferences resolved against host
  `SystemPreferences` (explicit choice beats the system),
  text-size presets over the existing 80-225% scale with
  system-following, focus-indicator thickness/offset/
  always-visible with ring geometry, underline-links, cursor
  scale, minimum target size that grows with text scale, and
  keyboard input aids: sticky keys (latch/lock/release state
  machine), slow keys + bounce keys time filters, mouse-keys
  settings. `apply_to_theme` composes density/text metrics,
  reduced transparency (Glass opaque-ified) and high contrast
  in that order. Persistence is forgiving `key=value` text
  (unknown keys ignored, values clamped); `diff` reports what
  changed so surfaces repaint/relayout only as needed.
- **Demo surface + screenshots**
  (`crates/ui/src/a11y_demo.rs`,
  `crates/ui/examples/a11y_demo_shots.rs`): a Settings >
  Accessibility page (nav rail, Vision card with palette
  swatches and text-size slider, Motion/transparency card,
  Keyboard card with numbered Tab-order preview and focus
  ring) painted headlessly from the real theme/settings
  tokens. Screenshots: `screenshots/accessibility-i18n/
  a11y-settings-{light,dark,glass,high-contrast}.png`
  (1280x800, VM-rendered, visually inspected). Regenerate with
  `cargo run -p ui --example a11y_demo_shots --
  screenshots/accessibility-i18n`.

Honest gaps after this slice: the app still builds its tree
with `A11yNode` directly and does not run `audit_tree` in CI;
the focus registry is not yet the app's traversal engine;
settings are not persisted by the shell or sampled from the
host OS (`SystemPreferences` has no platform filler yet);
sticky/slow/bounce keys were models without an input-path hook
(since wired, see Input-path wiring above);
and the top ranked gap is unchanged — no verification with
Orca/Narrator/VoiceOver anywhere.

## Update 2026-12-16 (Clock adoption, issue #9)

Issue #9 is the Orca screen-reader pass (AT-SPI roles/actions).
This slice moves one suite app from model-ready to wired, as
far as this VM allows:

- **Crabby Clock** is the first suite app to adopt
  `SuiteA11y` end to end: every control on every tab registers
  a name/role/state via `push_semantic` (a test fails if any
  control is left as a plain unnamed push), Tab/Shift+Tab
  traverse with a visible ring, arrows move within the tab
  strip (selecting the tab) and between controls,
  Enter/Space activates, and the palette resolves through the
  accessibility settings (high contrast / reduced
  transparency). Tab previously cycled app tabs; it now moves
  focus, and tabbing onto the strip does not switch tabs.
- **Shared chrome** registers semantics for the theme
  switcher (radio group, checked state), the tab strip (page
  tabs, selected state) and window controls (named buttons),
  so every suite app gets those names/roles when it adopts
  the wiring. Roving-group Tab stops in the focus registry
  now land on the selected member (active tab / checked
  radio) instead of always the first member.
- **AT-SPI bridge in Clock**: the audited semantics tree is
  published per redraw and the Unix AT-SPI server is spawned
  (`CRABBY_A11Y_DISABLE=1` opts out, as in Explorer).
  Action (activate), Focus, EditableText set-text (city
  search, alarm label) and Selection select-child (Tabs,
  Theme, city list, repeat days) commands route through the
  same activation paths as keyboard input. Range/caret/
  multi-selection commands are honestly unhandled — Clock has
  no such controls.
- **Evidence**: unit tests cover Tab/arrow traversal with
  redraws between keys, activation parity, tab-strip arrow
  selection, AT-SPI role names for the published tree, a
  clean semantics audit on every tab, and AT command routing.
  Screenshots: `screenshots/apps/clock/
  clock-a11y-focus-{light,dark,glass}.png` (focus ring on the
  stopwatch toggle after Tab traversal).

Honest limits, unchanged at the top: **no real Orca or
AT-SPI desktop session has verified any of this** — there is
no Orca/Accerciser or desktop a11y bus proof on this VM, so
role/state/event choices remain convention-based and
unproven with a real screen reader. Narrator/VoiceOver are
likewise unverified, Clock's bridge is AT-SPI-only (no UIA/
NSAccessibility wiring in suite apps yet), and the remaining
suite apps still need per-app `push_semantic` + key-routing
adoption.

## Update 2026-12-17 (Text Editor adoption, issue #9)

- **Crabby Text Editor** adopts `SuiteA11y`: tabs (page-tab
  role, selected, unsaved state in the name), close-tab,
  toolbar (roving group, Outline toggle checked state),
  find/replace fields and buttons (match-case/whole-word
  toggles), path/go-to fields (modal: only the field
  registers while the card is open), outline symbols
  (list items, current selected), minimap and status bar
  all register name/role/state via `push_semantic`.
- **F6 chrome-focus mode**: plain Tab still indents and
  expands snippets in the document; F6 moves keyboard
  focus to the chrome, where Tab/Shift+Tab and arrows
  traverse with a visible ring, arrowing onto a tab or
  outline symbol selects/jumps, Alt+letter access keys
  reach New/Open/Save/Find, Enter/Space activates through
  the same path as pointer/AT, and Esc/F6 returns to the
  editor. Typing is suppressed while traversing (except
  into a focused text field).
- **AT-SPI bridge**: audited tree published per redraw,
  Unix server spawned (`CRABBY_A11Y_DISABLE=1` opts out);
  Action, Focus, EditableText set-text (find/replace/
  path/go-to) and Selection select-child (Editor tabs,
  Toolbar, Find and replace, Outline symbols) route
  through activation. Range/caret/multi-selection
  commands are honestly unhandled.
- **Evidence**: unit tests cover F6 traversal with redraws,
  tab/outline focus-follow, activation parity, Alt access
  key, published-tree AT-SPI role names with a clean audit
  and unique ids, AT command routing, and modal
  containment. Screenshots:
  `screenshots/apps/text-editor/editor-a11y-focus-{light,dark,glass}.png`
  (focus ring on Save).
- **Honest limits**: no real Orca/AT-SPI desktop
  verification on this VM; Narrator/VoiceOver unverified;
  AT-SPI only. The document text/caret/selection are not
  yet exposed as a screen-reader text object — the editor
  surface is named with file and caret position only.

## Update 2026-12-17 (Paint adoption, issue #9)

- **Crabby Paint** adopted `SuiteA11y` following the
  Clock/Notes pattern: all controls register via
  `push_semantic` (toolbar, 15 tools as a radio group,
  brush-size/palette radio groups, harmony/recent colours,
  layer list items with visibility toggles, mask/adjustment
  buttons with disabled states, text/font controls, dynamics
  presets and sliders named with their values, zoom, and the
  canvas as a named image with size/tool/layer). Tab/Shift+Tab
  traverse with a visible ring, arrows rove within groups
  (selection follows focus), Alt+letter access keys and
  Enter/Space activate through the same path as pointer
  clicks, arrows move a canvas cursor (Shift = 1 px) and
  Enter applies the current tool there, and Left/Right adjust
  a focused slider. The font picker is modal for keyboard/AT
  (only dialog controls are registered while it is open, via
  the new `Hits::retain_id_prefix`). The audited tree is
  published to the Unix AT-SPI bridge (`CRABBY_A11Y_DISABLE`
  opts out); Action/Focus/EditableText (path, hex, font
  search)/Selection (tools, palette, layers)/Value (sliders)
  commands route through the same activation paths.
  Range/caret/multi-selection commands are honestly
  unhandled. Evidence: Paint tests cover traversal with
  redraws, roving tool selection, canvas-cursor drawing,
  AT-SPI role names + clean audit + unique named controls,
  AT command routing, and font-picker modal containment;
  screenshots `screenshots/apps/paint/
  paint-a11y-focus-{light,dark,glass}.png` show the focus ring
  on the Brush tool.

Honest limits: **no real Orca/Accerciser or AT-SPI desktop
session has verified Paint** (nor Narrator/VoiceOver); the
bridge is AT-SPI-only. Canvas pixels, layer contents and
text-object contents are not exposed beyond the named canvas
and control names — there is no rich image/text object model
for the artwork yet. Remaining suite apps still need per-app
adoption.

## Update 2026-12-17 (Terminal adoption, issue #9)

- **Crabby Terminal** adopts `SuiteA11y` following the
  Clock/Notes pattern: tabs (Tab role, selected state, roving
  group), tab-close, new-tab, split toggles (ToggleButton,
  checked state), profile launchers (not-installed named),
  panes (Group, selected/focused in the name), pane-close,
  find field (TextField) with prev/next/close, and the status
  bar (StatusBar) all register via `push_semantic`; a test
  fails on any unnamed/plain-push or duplicate-id control and
  audits the published tree. Terminal output text itself is
  not in the tree (pane names carry profile + title only).
- **Keyboard**: plain Tab still reaches the shell. F6 enters
  chrome-focus mode (status bar explains it): Tab/Shift+Tab
  and arrows/Home/End/PageUp/PageDown traverse with a visible
  ring, arrowing onto a tab selects it, Alt+letter mnemonics
  work in chrome mode, Enter/Space activates through the same
  `activate` path as pointer/AT, activating a tab/pane/
  profile returns typing focus to the terminal, and Esc/F6
  exits. Find-field Enter still steps matches.
- **AT-SPI bridge in Terminal**: audited tree published per
  redraw, Unix server spawned (`CRABBY_A11Y_DISABLE=1` opts
  out). Action, Focus, EditableText set-text (find query) and
  Selection select-child (Terminal tabs) route through the
  same activation paths. Range/caret/multi-selection are
  honestly unhandled — Terminal chrome has no such controls.
- **Evidence**: unit tests cover named/unique/audited
  controls, F6 traversal + split activation parity, and AT
  command routing. Screenshots:
  `screenshots/apps/terminal/terminal-a11y-focus-{light,dark,
  glass}.png` (ring on Split right after F6 + Tab).

Honest limits unchanged: **no real Orca/AT-SPI desktop
verification** (no Orca/Accerciser/bus proof on this VM),
Narrator/VoiceOver unverified, bridge AT-SPI-only, and the
terminal grid's text/cursor are not yet exposed as a text
object for screen readers — chrome only in this slice.

## Update 2026-12-17 (Clipboard adoption, issue #9)

- **Crabby Clipboard** adopts `SuiteA11y` end to end on the
  Clock/Notes pattern: every control registers a
  name/role/state via `push_semantic` (a test fails if any
  control is left as a plain unnamed push or reuses an id) —
  theme radios, Capture now, the Watch toggle (checked
  state), the filter list and entry list (list items,
  selected state, roving groups), pin toggles and copy
  buttons per row, the search and manual-add text fields,
  detail Copy/Pin/Reveal/Delete (Reveal a toggle, disabled
  for non-sensitive entries), the transform prev/next/apply
  row (Apply disabled for sensitive entries), Clear
  sensitive/unpinned, and the Insights overlay (toggle,
  close, most-copied list, prune). Sensitive entries are
  named by their masked preview only; the secret text never
  reaches the semantics tree (asserted in tests).
- **Keyboard**: Tab/Shift+Tab traverse with a visible ring,
  arrows/Home/End/PageUp/PageDown move within the roving
  groups with selection following focus, Alt+C/W/F/I
  mnemonics jump to Capture/Watch/Search/Insights, and
  Enter/Space activates the focused control. Legacy
  shortcuts are preserved: Ctrl+F search, Ctrl+T/U transform
  cycle/apply, Ctrl+P pin, Up/Down selection in search or
  with nothing focused, Enter copies, Delete removes.
  Disabled controls are announced but skipped by traversal
  and ignore pointer clicks.
- **AT-SPI bridge in Clipboard**: the audited tree is
  published per redraw and the Unix AT-SPI server is spawned
  (`CRABBY_A11Y_DISABLE=1` opts out). Action, Focus,
  EditableText set-text (search, manual add) and Selection
  select-child (Theme, Filter, Entries groups) commands
  route through the same activation paths as keyboard
  input. Range/caret/multi-selection commands are honestly
  unhandled — Clipboard has no such controls; the insights
  overlay is not focus-trapped.
- **Evidence**: unit tests cover Tab traversal with redraws
  between keys, activation and mnemonic parity, roving-arrow
  selection, AT-SPI role names for the published tree, a
  clean semantics audit with and without the insights
  overlay, AT command routing, and the no-secret-leak name
  check. Screenshots: `screenshots/apps/clipboard/
  clipboard-a11y-focus-{light,dark,glass}.png` (focus ring
  on Capture now after Tab traversal, visually inspected).

Honest limits, unchanged at the top: **no real Orca or
AT-SPI desktop session has verified any of this**, and
Narrator/VoiceOver remain unverified (Clipboard's bridge is
AT-SPI-only, no UIA/NSAccessibility wiring in suite apps
yet). The remaining suite apps still need per-app
`push_semantic` + key-routing adoption.

## Update 2026-12-17 (Calendar adoption, issue #9)

Calendar adopts `SuiteA11y` on the Clock/Notes pattern. It
previously had no hit registry at all — manual click
geometry per view/dialog — so this slice builds the
semantic registry and routes pointer, keyboard and AT
through one `activate(id)` path:

- **Registry in Tab order**, rebuilt each draw: theme
  radios, search entry, Today/previous/next, view radios,
  New event, mini-calendar days, calendar visibility
  checkboxes (checked state, event counts), upcoming
  reminders (named, disabled), CalDAV sync card and
  week-start toggle, recurrence/status labels, then the
  visible view — month day cells and event chips, week/day
  day headers, all-day/timed blocks and schedule rows,
  agenda day headings and rows — plus search results and
  the reminder banner when shown. Day/event names carry
  full dates, today/selected state, event counts, times,
  calendar, location and recurrence. Multi-day occurrences
  get per-visible-day ids so chips never collide.
- **Keyboard**: Tab/Shift+Tab traverse with a visible ring;
  arrows move within roving groups (selection follows
  focus for theme/view/day grids — day grids are spatial,
  Left/Right a day and Up/Down a week — while calendar
  checkboxes, event/search lists and dialog fields only
  move focus, so arrowing never toggles or opens anything);
  Home/End within groups; Enter/Space activates;
  Alt+S/T/M/W/D/A/N jump to search/today/views/New event.
  Legacy behaviour is preserved outside groups: plain
  arrows move the selected day, PageUp/PageDown change
  period, Home is today, type-to-search works before any
  Tab and whenever search is focused, Down from search
  enters its results, Ctrl+N opens New event, and dialog
  text fields keep Enter-to-save. Typing only lands in
  the focused text field once traversal has moved focus
  onto a non-field.
- **Dialogs are modal in the registry**: while the event
  form, event detail or CalDAV dialog is open, background
  controls are painted but not registered, so Tab/AT
  cannot reach them. The event form exposes each row plus
  its steppers/unit cyclers as separate named controls;
  detail exposes a summary label and its actions; CalDAV
  exposes server/username/password entries (the password
  name carries only its character count — never the value),
  local-calendar cycler, conflict-resolution buttons and
  save/sync. Opening a dialog focuses its first field/
  action; closing returns focus to the invoking control
  or selected day. While a CalDAV sync runs, every control
  except the theme switcher is disabled, matching the
  previous click guard.
- **AT-SPI**: audited tree published per redraw, Unix
  server spawned (`CRABBY_A11Y_DISABLE=1` opts out);
  Action/Focus/EditableText set-text (search, event-form
  text rows, CalDAV fields)/Selection select-child
  (Theme, View, day grids, Calendars, Events, Search
  results, dialog field/action groups) route through
  activation. Palette/theme resolve through accessibility
  settings (high contrast, reduced transparency).
- **Evidence**: unit tests cover Tab traversal with
  redraws, modal containment and return focus, roving
  arrows (views/days select, calendars do not toggle),
  Alt mnemonics, search-results keyboard path, AT-SPI
  role names/states, clean audit + unique named controls
  across all four views, search/reminder overlays and all
  three dialogs, password non-leak, and AT command
  routing. Screenshots:
  `screenshots/apps/calendar/calendar-a11y-focus-{light,dark,glass}.png`
  (focus ring on New event after Tab traversal).

Honest limits: **no real Orca/AT-SPI desktop verification**
— roles/actions are unit-tested against the mapping,
published tree, audit and command queue only, so issue #9
stays open. Narrator/VoiceOver unverified; bridge is
AT-SPI-only. Only visible days/events are in the tree
(hidden calendars' events and off-screen agenda rows are
absent, as painted); text fields expose names/values but
no caret/selection interface; remaining suite apps still
need per-app adoption.

## Update 2026-12-17 (Store + Calculator adoption, issue #9)

- **Store** (worker PR #64, union-merged chief round 11):
  every painted control registers in Tab order with a
  spoken name/role/state — search as a text field, nav and
  app cards as roving list items, per-app actions, detail
  back/action/uninstall, check-updates and channel-open
  (Alt+C/Alt+U, Ctrl+F search), Library verify/reclaim,
  and the modal channel dialog (channel radios, rollback
  consent checkboxes/execute, round-11 pin/skip/hold/clear
  policy row, Close/Esc) with background controls
  unregistered while it is open. Pointer, keyboard and
  AT Action/Focus/EditableText/Selection all route
  through one `activate(id)` path; disabled Activate is
  refused. Focus screenshots:
  `screenshots/apps/store/store-a11y-focus-{light,dark,glass}.png`.
- **Calculator**: keyboard/AT-SPI wiring already landed
  chief-side (all six tabs, display text field, bit
  toggles, history rows, disabled memory/programmer keys,
  hex-C id fix, Alt+C/Alt+E); worker PR #65 was the same
  adoption against the older base and is superseded by
  the landed implementation plus the round-11
  multi-argument strip (comma key registered disabled
  outside a multi-argument call). Focus screenshots:
  `screenshots/apps/calculator/calculator-a11y-focus-{light,dark,glass}.png`.

Honest limits unchanged: **no real Orca/AT-SPI desktop
verification** for either app; Narrator/VoiceOver
unverified; issue #9 stays open.
