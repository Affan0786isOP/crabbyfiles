# Accessibility: status and plan

Honest status as of 2026-12-13: **Unify Explorer is not yet usable with a
screen reader.** The pieces below exist and are tested; the platform
bridges that would expose them to assistive technology do not. Nothing in
this document should be read as "accessibility is done."

## What exists

- **Accessibility tree types** (`crates/ui/src/accessibility.rs`): roles,
  names, values, states (focused/selected/checked/expanded/disabled/
  read-only), bounds, a tree builder, focusable-node queries. Pure data,
  no platform coupling.
- **Keyboard focus model** (`crates/ui/src/focus.rs`): tab order and
  focus management inside the UI engine, and the app is largely
  keyboard-operable (navigation, menus, palette, rename, tabs).
- **D-Bus wire codec** (`crates/platform/src/dbus.rs`): message framing,
  type signatures, variant/struct/array/dict values with spec alignment,
  SASL `AUTH EXTERNAL` handshake bytes. Verified against a real
  `dbus-daemon` (auth, `Hello`, `ListNames`) in addition to unit tests.
  This is shared infrastructure: portals, notifications, and trash will
  use it too, not just accessibility.
- **AT-SPI mapping + reply payloads** (`crates/ui/src/atspi.rs`): our
  roles map to `AtspiRole` wire values and names, node state maps to
  `AtspiStateType` values, and pure builder functions produce the D-Bus
  payloads for `GetRole`, `GetRoleName`, the `Name`/`ChildCount`/`Parent`
  properties, `GetChildren`, `GetChildAtIndex`, `GetState`,
  `GetAttributes`, `GetInterfaces`, and `Component.GetExtents`, with the
  signatures AT-SPI2 expects (`u`, `s`, `a(so)`, `au`, `a{ss}`, `as`,
  `(iiii)`).

## What does not exist yet

- **The app does not build an accessibility tree.** Widgets do not yet
  report themselves into `A11yNode`s; the tree types are exercised only
  by tests. This is the first gap to close, because both bridges consume
  the same tree.
- **No AT-SPI bus connection.** Nothing connects to the accessibility
  bus (address from `AT_SPI_BUS_ADDRESS` or
  `org.a11y.Bus.GetAddress` on the session bus), registers our objects,
  or answers method calls. The payload builders above are ready for that
  dispatcher, but it has not been written.
- **No accessibility events.** Focus changes, state changes, children
  added/removed, text changes, and selection changes must be emitted as
  `org.a11y.atspi.Event.*` signals; screen readers depend on these more
  than on polling.
- **No `Cache` interface** (`org.a11y.atspi.Cache.GetItems`), which
  AT-SPI clients use to fetch the whole tree efficiently, and no
  `Application` object / registry embedding
  (`org.a11y.atspi.Socket.Embed`).
- **Action/Text/EditableText/Value/Selection methods are not
  implemented.** `GetInterfaces` already advertises them by role; the
  method handlers (do-action, get-text, set-caret, …) are not written,
  so advertising must wait until they are, or be trimmed to what works.
- **No Windows UIA bridge.** The Win32 backend has no
  `IRawElementProviderSimple`/`Fragment` implementation, no control
  patterns (Invoke, SelectionItem, Text, Value, ExpandCollapse), and no
  UIA event raising. Windows runtime behavior in general is still
  untested on real Windows (compile-checked only).
- **No testing with real assistive technology** (Orca/Accerciser on
  Linux, Narrator/NVDA/UIA inspectors on Windows). Until that happens,
  role/state choices are educated guesses following GTK conventions.
- **Tree model gaps**: no description/help text, no heading levels, no
  table row/column structure, no live-region politeness, no
  value/min/max for progress and sliders, no text caret/selection ranges.
  These need fields on `A11yNode` before either bridge can expose them.

## Plan, in order

1. **Build the tree in the app.** Every widget/pane/row reports an
   `A11yNode` with stable ids across frames; diff successive trees to
   derive change events. Keep ids stable so object paths do not churn.
2. **AT-SPI bridge (Linux).** Connect to the a11y bus with the D-Bus
   codec, embed with the registry, serve `Accessible`/`Component` (and
   `Application`/`Cache`) from the payload builders, emit focus/state/
   children events from the tree diff. Verify with Accerciser and Orca
   against the sample folder; fix role/state mismatches they reveal.
3. **Action/Text/Value/Selection handlers**, wired to the same command
   paths keyboard input uses, so AT-driven activation cannot diverge
   from keyboard behavior.
4. **UIA bridge (Windows).** Fragment provider over the same tree,
   control patterns per role, UIA events from the same diff. Requires a
   real Windows test environment, which we do not have yet.
5. **Model extensions** as the bridges demand them: descriptions,
   levels, table structure, value ranges, caret/selection, live regions.
6. **Localized role names** (`GetLocalizedRoleName`) once the i18n
   catalogs carry UI strings.

## Design rules

- One tree, two bridges: platform code translates, it does not invent
  structure. If AT-SPI and UIA disagree, the tree is missing a field.
- Keyboard parity: anything reachable by pointer is reachable and
  operable by keyboard, and therefore by AT action invocation.
- No silent advertising: only claim interfaces/patterns that actually
  answer correctly.
