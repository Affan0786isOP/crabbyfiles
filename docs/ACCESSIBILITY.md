# Accessibility: status and plan

Honest status as of 2026-12-15 (audit slice; see ranked gaps below): **the AT-SPI bridge now runs** — the
app connects to the accessibility bus, embeds with the registry, and
serves its live accessibility tree — but it has **not yet been verified
with a real screen reader** (Orca/Accerciser), and several interfaces
assistive tech relies on are still missing. Nothing in this document
should be read as "accessibility is done."

## What exists

- **Accessibility tree in the app** (`crates/app/src/a11y.rs`): built
  from live UI state on every redraw — window, tab list, toolbar,
  sidebar places, column headers, file rows (viewport + focused row),
  preview group, dialogs, status bar — with names, values, states, and
  bounds. Keyboard focus traversal (Tab/Shift+Tab) with a visible ring
  covers the same controls. `CRABBY_A11Y_DUMP=1` prints the tree with
  its AT-SPI payloads.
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
    `GrabFocus`/`Set*` honestly return `false`).
  - `org.freedesktop.DBus.Properties` Get/GetAll (read-only),
    `Introspectable`, `Peer`.
  - Focus signals: `Event.Focus:focus` and
    `Event.Object:StateChanged` (focused) when the focused node
    changes between snapshots.
  - Reconnects with backoff if the bus drops; no bus / no registry /
    accessibility disabled all degrade quietly (the app never fails
    because assistive tech is absent). `CRABBY_A11Y_DISABLE=1` opts
    out, `CRABBY_A11Y_DEBUG=1` logs connection problems.
  - Tested end-to-end against a fake a11y bus in-process
    (auth/Hello/Embed, then AT-style `GetRole`, `Name`, `GetChildren`,
    `Parent`, `GetExtents` calls, and focus-signal capture).

## What does not exist yet

- **No verification with real assistive technology.** Orca/Accerciser
  have not been run against the bridge; role/state choices follow GTK
  conventions but are unproven, and event shapes (especially the
  5-argument event signature) need a real client to confirm.
- **Action/Text/EditableText/Value/Selection are not implemented**
  and, per the no-silent-advertising rule, not claimed in
  `GetInterfaces` either. An AT user can browse the tree but cannot
  yet activate controls, read/edit text fields, or set selection
  through AT-SPI.
- **Events are focus-only.** No children-added/removed, text,
  selection, or property-change events, and no `Cache`
  AddAccessible/RemoveAccessible signals. Clients must poll
  `GetChildren`/`Cache.GetItems` to see structural changes.
- **Node ids are only as stable as the tree shape.** The app's tree
  builder renumbers by position, so a structural change (tab opened,
  rows scrolled) can make an object path refer to a different node.
  Stable ids keyed by control/file identity are needed.
- **Extents are window coordinates** for every `coord_type`; the app
  does not track its screen position, so screen-coordinate queries
  (magnifiers) will be wrong by the window offset.
- **No Windows UIA bridge.** The Win32 backend has no
  `IRawElementProviderSimple`/`Fragment` implementation, no control
  patterns (Invoke, SelectionItem, Text, Value, ExpandCollapse), and
  no UIA event raising. Windows runtime behavior in general is still
  untested on real Windows (compile-checked only).
- **Tree model gaps**: no description/help text, no heading levels,
  no table row/column structure, no live-region politeness, no
  value/min/max for progress and sliders, no text caret/selection
  ranges. These need fields on `A11yNode` before either bridge can
  expose them.

## Ranked gaps (2026-12-15 audit)

1. **No real-AT verification anywhere.** Orca/Accerciser not run (not
   installed in the dev VM); Windows UIA and macOS VoiceOver have no
   bridge at all (no `IRawElementProvider*` in `windows.rs`, no
   `NSAccessibility` in `macos.rs`) — on those platforms a screen
   reader sees an empty custom-drawn window.
2. **AT cannot operate anything.** Action/Text/EditableText/Value/
   Selection unimplemented and unadvertised; `GrabFocus` returns
   `false`. Needs a command channel from the server thread back into
   the app (the snapshot is one-way today), reusing keyboard paths.
3. **Tree coverage is partial.** Context menus, command palette,
   rename field, breadcrumbs, preview contents (empty group), shelf,
   operation progress, and every dialog's inner controls are absent;
   dialogs are single leaf nodes. Menu/palette keyboard handling
   exists, but AT users cannot discover them.
4. **Events are focus-only** and node ids are positional (see above);
   selection/text/children changes are invisible until polled, and a
   held object path can silently retarget after scrolling/tab changes.
5. **Keyboard traversal friction.** Tab walks *every* file row (no
   roving focus: one Tab stop for the list, arrows inside it), arrow
   keys move selection without moving `kb_focus` (focus ring and the
   AT focused node go stale), and the ring is only suppressed for
   menu/palette/nearby — it can paint under other dialogs. The ring
   itself is 2.5px accent, 4.6–7.5:1 against content/surface/selected
   in all themes (WCAG non-text minimum is 3:1).
6. **Extents are window coordinates** for every `coord_type`;
   magnifiers/screen-coordinate clients are wrong by the window offset.
7. **Model gaps**: no help text, heading levels, table structure,
   live regions (status changes are not announced), value ranges,
   caret/selection ranges; the terminal is exposed as a single-line
   entry, which misdescribes it.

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

1. **Verify with Accerciser and Orca** against the sample folder; fix
   role/state/event mismatches they reveal.
2. **Stable node ids** in the app tree (identity-keyed, not
   positional), then children/text/selection/property change events
   from snapshot diffs, including `Cache` add/remove signals.
3. **Action/Text/Value/Selection handlers**, wired to the same command
   paths keyboard input uses, so AT-driven activation cannot diverge
   from keyboard behavior. Advertise each interface only once it
   answers.
4. **Screen-coordinate extents** once the platform layer reports
   window position.
5. **UIA bridge (Windows).** Fragment provider over the same tree,
   control patterns per role, UIA events from the same diff. Requires
   a real Windows test environment, which we do not have yet.
6. **Model extensions** as the bridges demand them: descriptions,
   levels, table structure, value ranges, caret/selection, live
   regions.
7. **Localized role names** (`GetLocalizedRoleName`) once the i18n
   catalogs carry UI strings.

## Design rules

- One tree, two bridges: platform code translates, it does not invent
  structure. If AT-SPI and UIA disagree, the tree is missing a field.
- Keyboard parity: anything reachable by pointer is reachable and
  operable by keyboard, and therefore by AT action invocation.
- No silent advertising: only claim interfaces/patterns that actually
  answer correctly.
