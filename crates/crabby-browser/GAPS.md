# Crabby Browser -- honest gaps

What this browser is not yet, stated plainly. README.md covers
what is real today; this file is the owed list.

## Engine / JS limits
- Programmatic scrolling landed (Chunk-2, 2026-12-18):
  `window.scrollTo/scrollBy/scroll` (numeric + options),
  live `scrollX/scrollY` synced with shell scrolling,
  `element.scrollIntoView` (block start/center/end/nearest
  over layout element offsets), and
  `documentElement/body.scrollTop/scrollLeft` read/write,
  clamped by the laid-out viewport overflow (a propagated
  `hidden` axis refuses, as in browsers). Still owed: smooth
  scroll animation (behavior accepted, applied instantly),
  element scroll boxes (`el.scrollTop` on overflow elements
  reports 0), scroll events, and the Light/Dark/Glass trio
  for a scroll fixture.
- Cookies: curated Public Suffix List subset
  (`src/public_suffix.rs`, exact/wildcard/exception rules,
  private suffixes like `github.io`, US state second-level)
  drives same-site and `Domain=` rejection; CHIPS
  partitioned cookies (`Partitioned; Secure`, top-level-site
  key, persistence v2 with v1 read compat) store/send under
  the third-party block only within their partition. Still
  owed: full upstream PSL refresh (unlisted multi-label
  registries fall back to last-two-labels), partitioned
  `document.cookie` in cross-site iframes (no iframe model).
- Image submit buttons submit click coordinates
  (`name.x`/`name.y`, bare `x`/`y` unnamed, keyboard centre)
  through forms + shell wiring.
- Own HTML/CSS engine slice, not the full web platform:
  complex sites will not render like Chrome/Firefox. No
  transforms on main yet; flex/grid, `@media`/`@supports`/
  `@layer`/`@container` are subsets/approximations (see
  README).
- CSS transitions/animations core landed (Leap-20,
  `src/css_anim.rs`) and the paint-loop clock landed
  (Leap-21, `src/anim_clock.rs`): the shell ticks a retained
  runtime before each page layout at a 16ms cadence while
  anything is active (single wake at a long delay's end,
  idle pages cost no frames), sampled values drive real
  layout/paint (width/height/min/max/margin/padding/
  offsets/font-size/line-height/opacity/color/background/
  border-width/color/gap/flex-grow/z-index/visibility),
  transitions trigger on base computed-value changes with
  spec reversing and cancellation, pause freezes/resumes,
  spec changes restart, `display: none` cancels, and
  animation/transition events dispatch into the page realm
  (`--page cssanim` fixture, `CRABBY_BROWSER_ANIM_MS` pins
  a frame). The Web Animations API landed in Leap-22
  (`src/web_anim.rs` + JS facades): `element.animate`
  (array/property-indexed keyframes, offset distribution,
  composite add/accumulate, iteration-composite),
  `Animation`/`KeyframeEffect` constructors,
  `document.timeline`, `getAnimations`, play/pause/cancel/
  finish/reverse/seek/rate, `commitStyles`/`persist` with
  auto-removal, finish/cancel events and promises, sampled
  by the same clock between CSS animations and transitions
  (`--page webanim` fixture). Still owed there: CSS
  animations/transitions reflected as
  `CSSAnimation`/`CSSTransition` in `getAnimations`,
  scroll/view timelines, pseudo-element targets, pending
  play/pause tasks (`pending` is always false, `ready`
  already resolved), detached-target painting, and the
  Light/Dark/Glass trio for `--page webanim`. `transform` is not
  modeled on main yet so transform keyframes sample but do
  not move boxes; `::before`/`::after` animations are not
  clocked; percentage-vs-px interpolation is same-unit
  only (no reference box at sample time); element identity
  is the child-index path, so sibling-shifting DOM
  mutations can hand an animation to another element;
  iteration events coalesce to one per tick; a backgrounded
  page freezes and reconciles in one tick on return;
  `@keyframes` inside conditional group rules collected
  unconditionally. Light/Dark/Glass screenshot trio for
  `--page cssanim` owed (no screenshot sweep in bundle).
- JavaScript is a subset interpreter (classes/modules/regex/
  async slices); many web apps will not run, heavy JS sites
  may render partially. Not Chrome/Firefox parity, and not
  claimed as such anywhere.
- Hostile-page caps are labeled subset limits, not spec
  behaviour: weighted JS parse-depth budget (about 190 nested
  blocks/assignments, 70 nested parens; parsing runs on a
  dedicated 16 MiB-stack thread), per-activation
  eval/exec nesting caps, expression-chain cap, DOM depth
  256 on appendChild with cycle rejection, cyclic
  JSON.stringify throws TypeError, regex group nesting 64 /
  matcher frames 384 (simple repeats iterative), media
  condition nesting 32, `@supports` group nesting 32
  (`not`/`and`/`or` chains iterative), media `calc()`
  factor nesting 32, selector combinator chains 64,
  32,768 CSS rules / 4,096 declarations per block, and
  250,000 HTML elements per document. Past a cap the page
  degrades or the script errors; it must not abort the
  process. Deep acyclic JS values drop iteratively; cyclic
  values still leak (no GC).
- Print paginates reader text extraction: layout/images not
  reproduced, no OS print spooler, non-Latin-1 becomes `?`.
- Service workers run (Leap-17/18/19: register/install/
  activate, Cache Storage, fetch interception, persistence,
  clear-data, live clients, postMessage with transferred
  MessageChannel ports, `statechange`/`updatefound` firing,
  background sync, navigation preload, retained killable
  realm) but dispatch is synchronous on the calling thread.
  Leap-19 lands the payload half of the worker-thread
  prerequisite (message payloads are an owned `Send` clone
  graph, `src/message_clone.rs`); the interpreter value
  model itself is still `Rc`-based, so no worker thread is
  claimed. Message delivery runs at synchronous
  drain/checkpoints (load finish, page-event dispatch,
  register/postMessage/startMessages return, worker-event
  drain), queues/tasks/ports/channels are bounded, array
  holes clone as `undefined`, and some host objects without
  a type marker clone as plain objects instead of throwing.
  No push, periodic sync or notifications (absent APIs).
  No WebRTC/media capture, no extensions, no sync account,
  no password manager.
- Site permissions (Leap-9) are a stored-decision manager
  only: camera/microphone/location/notifications/clipboard
  have no engine API yet, so no prompt ever fires and no
  decision is consulted at request time; autoplay is not
  consulted either (no media element playback). The store,
  settings page, expiry, secure-context rule and agent
  verbs are real and tested; wiring `verdict()`/`prompt_for()`
  into those APIs is owed with the APIs themselves. No
  per-site expiry editor in the shell yet (expiry is settable
  via the model/agent tightening verb and shown in rows),
  and no "ask every time" one-shot grants.

## Localization / accessibility
- Chrome i18n is partial: 170 keys en/es/fr/de/ar (print,
  start, manager empty states/search hints, settings
  descriptions, reading-list page/menu, site-permissions
  page/menu, Leap-15 editor/filter and Leap-16 drag/save
  labels wired); engine/error text, page content and long
  dynamic status strings remain English (fallback, labeled
  in the settings language row).
- Mirrored RTL chrome landed in Leap-16 for the tab strip,
  toolbar, bookmarks bar, menu, omnibox and status bar
  (Arabic also sets RTL Tab order). Still owed: internal-
  page bodies (history/bookmarks/reading/settings rows),
  find bar, dialogs and the editor do not mirror yet, and
  Arabic text shaping/bidi in the text engine is unproven.
- Screen-reader bridge owed: semantic labels/roles exist
  (SuiteA11y), but no Orca/UIA/VoiceOver proof yet.

## Platform / release
- Not yet released as a standalone download; suite member
  only. No http/https default-handler claim; manifest
  associations are proposed, unregistered. Desktop file
  declares HTML MIME types but `Exec=` passes no file/URL
  argument yet (`%u` owed with the handler decision).
- Agent catalog wiring owed for Leap-2 facade verbs
  (`health`, `activate_tab`, `toggle_pin_tab`,
  `restore_closed_tab`), Leap-5 reading-list verbs
  (`list_reading_list`, `save_reading_item`,
  `set_reading_item_read`, `remove_reading_item`,
  `clear_read_reading_items`) and Leap-6 verbs
  (`update_reading_item`, `export_reading_list`,
  `import_reading_list`, `forget_history_host`) and the
  Leap-7 `suggestions` read verb and the Leap-8 tab-group
  verbs (`list_tab_groups`, `create_tab_group`,
  `rename_tab_group`, `set_tab_group_color`,
  `toggle_tab_group_collapsed`, `add_tab_to_group`,
  `remove_tab_from_group`, `ungroup_tabs`,
  `group_tabs_by_site`, `close_tab_group`) and the Leap-9
  site-permission verbs (`list_site_permissions`,
  `site_permission`, `set_site_permission`,
  `reset_site_permission`; `set_default_permission` is
  never-delegable by design) in
  `crates/crabby-agent` (shared lane); facade methods +
  gating/audit are in and tested.
- Tab groups render in the strip (Leap-8: chips, color bars,
  collapse/expand, menu group/group-by-site; `--page
  tabgroups` seed for screenshot QA, Light/Dark/Glass trio
  owed). Rename/recolor editor UI landed in Leap-15 (chip
  edit zone + menu Edit tab group, modal name/color editor
  over `src/editor.rs`; `--page group-edit` seed, trio
  owed). Drag-to-group and narrow-window chip/tab shrinking
  landed in Leap-16 (`src/strip.rs` planner + drag machine,
  ghost/ring/insertion bar, Ctrl+Shift+arrow keyboard move;
  `--page tabdrag` and `--page tabgroups-narrow --width 760`
  seeds, gallery trio owed). Still owed: dragging a whole
  group by its chip, tab tear-off into a new window, and
  multi-select drag.
- Suggestions dropdown renders in the GUI address bar
  (Leap-7: merged bookmark/reading/history rows, badges,
  search fallback, keyboard cycle, Esc dismissal, ghost-text
  host completion; `--page omnibox` seed for screenshot QA,
  Light/Dark/Glass trio owed). Reading-list shell wiring
  landed in Leap-15: per-item title/tags/note editor (same
  modal; `--page reading-edit` seed, trio owed), sort cycle
  + unread-only + tag filter chips over
  `search_filtered_sorted`, and Netscape HTML import (file
  picker, capped read, merge) / export (atomic save to
  Downloads). Save-for-later metadata landed in Leap-16:
  site/length/article tags and an excerpt note derived from
  the loaded page's reader paragraphs (site tag only when
  unloaded; user-edited tags/notes survive re-saves;
  `--page reading-meta` seed, trio owed). Still owed:
  favicon/thumbnail capture and offline page snapshots.
- Download resume is a verified model, not yet a streaming
  fetch: validators (ETag/Last-Modified), Range/If-Range
  resume planning, 206-vs-200 verdicts, bounded retry and
  size/SHA-256 verification before save are in and tested,
  and completed downloads record their SHA-256; but the
  fetch itself is still whole-body synchronous, so a retry
  re-fetches rather than appending a ranged body, and the
  GUI pause button only flips model state. Agent catalog
  wiring owed for `retry_download` (shared lane).
- Live host wiring owed: agent facade is a library over
  in-process models; the running GUI does not yet serve the
  agent bus live (host opt-in), and tab open/navigate record
  the address without fetching (GUI renders).
- Real Windows/macOS proof owed (CI/headless only so far):
  native window behavior, downloads to real profile folders,
  print/PDF on real systems, high-DPI.
- No code signing yet (suite-wide; unsigned artifacts).
