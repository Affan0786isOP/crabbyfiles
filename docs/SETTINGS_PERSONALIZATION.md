# Crabby Settings — Personalization

Status: **model landed, not yet wired** (2026-12-15). The code is
`crates/crabby-shell/src/settings_personalization.rs`: pure `std`, no new
dependencies, no C/frameworks/webview, compiles and tests standalone:

```sh
PATH=$HOME/.cargo/bin:$PATH TMPDIR=~/workspace/.tmp-crabby \
  rustc --edition 2021 --test -D warnings \
  crates/crabby-shell/src/settings_personalization.rs -o $TMPDIR/pers-test
$TMPDIR/pers-test   # 22 tests
```

It follows the same contract as the other `settings_*.rs` modules and
`docs/SETTINGS_CONTROL_PANEL.md`: a validated model plus semantic agent
actions with permissions and audit; applying settings is shell/platform
work. **Nothing in this module applies anything to the OS.** Rows and
status lines say "stored" / "model only" until a backend confirms.

## Known defect: theme does not reach the Settings panel (verified)

Read from the tree on 2026-12-15, still present:

- `settings.rs` persists `personalization.theme` ∈ {light, dark, glass};
  `main.rs` `theme_for()` maps it to `ui::Theme` and
  `Effect::Theme` updates `shell.theme` on change.
- But `draw_panel()` hardcodes the panel fill
  `Color::rgb(0x16, 0x2c, 0x47).with_alpha(238)` and
  `draw_settings()` hardcodes `Color::WHITE` text, white-alpha cards,
  and the orange tab fill. Neither reads `shell.theme` (its only use in
  `main.rs` is `let t = &shell.theme;` at the top of `draw()`, and the
  desktop/taskbar painting around the panel).
- Result: choosing **Light** (or Dark) rethemes shell chrome around the
  panel, but the Settings panel itself always renders dark-glass with
  white text. The Personalization theme row therefore says
  *"Applies to shell chrome; Settings panel theming pending"* — that
  wording must stay until the fix lands.

Fix path for the integrator (not done here; `main.rs` was out of scope):
paint `draw_panel`/`draw_settings` from
`settings_personalization::effective_palette(resolved, accent)` (tokens
mirror `crates/ui/src/theme.rs` light/dark/glass; glass values are the
effective composited/dialog colours), or directly from `shell.theme`
fields. Then run the QA matrix in §7 and only then change the row text.

## 1. What the model covers

| Area | Model |
|---|---|
| Theme | `ThemeMode::{Light, Dark, System, Glass}` (default Glass, matching today's shell). `System` resolves via the detected OS preference, falling back to Glass when unknown — never a guess. `effective_palette()` gives opaque tokens per resolved theme. |
| Accent | 8 presets (orange/blue/green/purple keep the exact hexes already in `main.rs` `accent_color`; + teal/pink/red/yellow) or `Custom(Rgb)` from strict `#rgb`/`#rrggbb`. WCAG helpers: `Rgb::relative_luminance`, `contrast_ratio`, `best_text_on`, `contrast_rating`, `accent_contrast()` (ratio vs background/surface, label colour + ratio, non-text 3:1 and label AA 4.5:1 verdicts). Low accent contrast is a **warning**, not an error — the user's colour choice stands, the row shows the ratio. |
| Wallpaper | `WallpaperSource::{Builtin, SolidColor, Picture, Slideshow{folder}}`; builtins keep `deep-sea/sunset/forest/mono` + `dawn/midnight`. `WallpaperFit::{Fill, Fit, Stretch, Tile, Center, Span}` with pure `wallpaper_dest_rect()` geometry. Slideshow interval 30s–24h, shuffle via deterministic seeded `slide_index()` (no immediate repeats, multi-monitor consistent). Letterbox `background_color`. |
| Start menu | `StartMenuStyle::{Windows, Linux, Crabby}` (layout lineage: centred pinned grid / full-screen categorized grid / crab-first launcher), `StartIcon::{StyleDefault, Crab, Custom(path)}`, layout pinned-first/all-apps-first/compact, recent-apps and recommended-files toggles. |
| Taskbar/dock | Position bottom/top/left/right, alignment left/center, auto-hide + reveal delay (0–5000ms), thickness 32–96px, labels, combine-buttons, clock, and ordered pins (max 32) with pin/unpin/move and duplicate rejection. |
| Fonts/scaling | UI + monospace family, size in tenths of a point (8.0–24.0pt, exact config round-trip), weight, text scale 80–200%, UI scale 80–200%, `effective_size_pt()`. |
| Cursor | Theme name, size 16–96px with `snapped_size_px()` to shipped sizes (16/24/32/40/48/64/96), optional tint colour. |
| Lock screen | Background same-as-desktop/builtin/solid/picture, clock/date/notification-area toggles, blur/dim percent. (Notification *content* privacy stays a Privacy setting; this is only whether the area exists.) |
| Colour filters | None/grayscale/inverted/protanopia/deuteranopia/tritanopia/warm + intensity; `apply_to()` is the CPU reference a compositor shader must match. Vision matrices are simulation approximations, not medical claims. |
| Effects | Transparency + opacity (floored at 40% so text stays readable), blur, animations, reduce-motion. `effective_animations()` = animations ∧ ¬reduce-motion; transparency off ⇒ opaque. Conflicts are warnings. |
| Per-app overrides | Up to 64 `AppThemeOverride{app_id, theme?, accent?}`; per-field inheritance via `effective_for_app()`. |
| Import/export | Schema-versioned theme JSON (§5), hand-rolled parser, 256KiB / depth-32 caps, wholesale rejection on any problem. |
| Agent API | Semantic get/set/reset/undo with permissions + audit (§6). |
| Validation | `validate()` collects **every** hard problem (ranges, hex, paths, app ids, duplicates, caps); `warnings()` collects legal-but-unintended combos. |

### Path validation rules (wallpaper/lock picture, slideshow folder, custom Start icon)

Pure (no filesystem) and deliberately strict, because agents can set
these: absolute (`/…`, `~/…`, `C:\…`, UNC) only; no `..` component; no
URL/`data:` (an agent must not point the wallpaper at a network fetch);
image extension allowlist (png/jpg/jpeg/webp/bmp/avif/gif; icons also
svg/ico/icns); ≤1024 chars; no control characters. Existence is *not*
part of validation (removable media may be absent); `probe_path()` is
the opt-in honest existence readout (`Some(true/false)` / `None` =
could not stat).

## 2. Real readout (what is actually detected)

`detect_environment()` → `EnvironmentSnapshot`:

- OS from `cfg!`; desktop from `XDG_CURRENT_DESKTOP`/`DESKTOP_SESSION`;
  session from `XDG_SESSION_TYPE`, else `WAYLAND_DISPLAY`/`DISPLAY`.
- System light/dark preference, Linux only, in order:
  `~/.config/gtk-3.0/settings.ini`
  (`gtk-application-prefer-dark-theme`), then `~/.config/kdeglobals`
  (`ColorScheme=…Dark…`), then the `COLORFGBG` terminal hint. The
  snapshot carries `preference_source` naming which one answered, or
  why it is unknown.
- `GTK_THEME`, `XCURSOR_THEME`, `XCURSOR_SIZE` verbatim when exported.
- Windows/macOS preference is honestly `Unknown` in this model:
  registry `AppsUseLightTheme` / `NSAppearance` readout is
  platform-layer code; the integrator supplies it to
  `ThemeMode::resolve()`.

### Honest apply stubs

`wallpaper_apply_plan(os, desktop, source)` and
`cursor_apply_plan(os, cursor)` return `applied: false` always, plus
the mechanism a backend would use and the status line to show:

| OS / desktop | Wallpaper mechanism (described, not executed) |
|---|---|
| Linux GNOME-family | `gsettings set org.gnome.desktop.background picture-uri[-dark]`, or Crabby paints its own surface |
| Linux KDE/Plasma | Plasma wallpaper plugin via D-Bus `evaluateScript`, or Crabby paints |
| Linux sway/Hyprland/wlroots | wlr-layer-shell background surface owned by Crabby Shell |
| Linux other/unknown | Crabby paints its own desktop; no known desktop API detected |
| Windows | `SystemParametersInfoW(SPI_SETDESKWALLPAPER)` + `HKCU\Control Panel\Desktop` style keys |
| macOS | `NSWorkspace.setDesktopImageURL` per `NSScreen` |

Built-in gradients and solid colours are the only sources Crabby Shell
can paint itself today; picture/slideshow status lines say
"Stored only; … is not applied by this model".

## 3. Settings rows

`rows(&settings, &env)` returns 25 rows in display order (ids are the
stable contract; kinds are this module's `RowKind::{Info, Toggle,
Choice, Stepper, Swatch}` — `Swatch` is new vs `settings.rs` and needs
a renderer arm, or map it to `Info` with the detail string):

`personalization.theme` (Choice Light/Dark/System/Glass; desc reports
detected system preference + source, or the Glass fallback) ·
`personalization.accent` (Choice of 8 presets; desc carries the live
contrast ratio vs the resolved background) ·
`personalization.accent.custom` (Swatch: hex, label colour, ratio) ·
`personalization.wallpaper` (Info + apply-plan status) ·
`personalization.wallpaper.fit` · `…wallpaper.slideshow_interval_secs`
(Stepper) · `personalization.start.style` ·
`personalization.start.icon` · `personalization.taskbar.position` ·
`personalization.taskbar.alignment` · `…taskbar.auto_hide` (Toggle) ·
`…taskbar.pins` (Info, labels in order) ·
`personalization.font.family` · `…font.text_scale_pct` ·
`…font.ui_scale_pct` · `personalization.cursor` (Info + apply-plan
status) · `personalization.lock_screen.background` ·
`…lock_screen.show_notifications` · `personalization.color_filter.kind`
· `personalization.effects.transparency` · `…effects.opacity_pct` ·
`…effects.animations` · `…effects.reduce_motion` ·
`personalization.app_overrides` · `personalization.environment`
(detected desktop/session + preference source).

Every desc is honest about application ("stored", "pending", apply-plan
status). A test asserts no row claims "applied now".

## 4. Persistence keys

`to_key_values()` / `from_key_values()` map to flat
`personalization.*` keys for the `settings.toml` integrator. The three
existing keys keep their spellings and values
(`personalization.theme` = `light|dark|glass`, now also `system`;
`personalization.accent` = preset name, now also `#rrggbb`;
`personalization.wallpaper` = builtin name, now also
`solid:#rrggbb` / `picture:<path>` / `slideshow:<folder>`), so existing
config files load unchanged. New keys: `wallpaper.fit`,
`wallpaper.slideshow_interval_secs`, `wallpaper.slideshow_shuffle`,
`wallpaper.background_color`, `start.style/icon/layout/
show_recent_apps/show_recommended_files`, `taskbar.position/alignment/
auto_hide/auto_hide_delay_ms/thickness_px/show_labels/
combine_buttons/show_clock/pins` (`app_id=label;…`),
`font.family/monospace_family/size_pt_x10/weight/text_scale_pct/
ui_scale_pct`, `cursor.theme/size_px/color`,
`lock_screen.background/show_clock/show_date/show_notifications/
blur_pct/dim_pct`, `color_filter.kind/intensity_pct`,
`effects.transparency/opacity_pct/blur/animations/reduce_motion`,
`app_overrides` (`app_id:theme:accent;…`, empty field = inherit).
Unparsable values fall back to defaults (the `settings.rs` load
contract); call `validate()` after loading if you want the problems.

## 5. Theme JSON (import/export)

`export_theme_json()` / `import_theme_json()`. Schema 1:

```json
{
  "schema": 1,
  "kind": "crabby-personalization-theme",
  "theme": "glass",
  "accent": "orange",
  "wallpaper": {"kind": "builtin", "name": "deep-sea", "fit": "fill",
                "slideshow_interval_secs": 1800, "slideshow_shuffle": false,
                "background_color": "#122238"},
  "start": {"style": "crabby", "layout": "pinned_first",
            "show_recent_apps": true, "show_recommended_files": false,
            "icon": {"kind": "style_default"}},
  "taskbar": {"position": "bottom", "alignment": "left", "auto_hide": false,
              "auto_hide_delay_ms": 300, "thickness_px": 48,
              "show_labels": false, "combine_buttons": true,
              "show_clock": true,
              "pins": [{"app_id": "org.example.Files", "label": "Files"}]},
  "font": {"family": "Inter", "monospace_family": "JetBrains Mono",
           "size_pt_x10": 110, "weight": "regular",
           "text_scale_pct": 100, "ui_scale_pct": 100},
  "cursor": {"theme": "default", "size_px": 24},
  "lock_screen": {"background": {"kind": "same_as_desktop"},
                  "show_clock": true, "show_date": true,
                  "show_notifications": false, "blur_pct": 40, "dim_pct": 25},
  "color_filter": {"kind": "none", "intensity_pct": 100},
  "effects": {"transparency": true, "opacity_pct": 92, "blur": true,
              "animations": true, "reduce_motion": false},
  "app_overrides": [{"app_id": "org.example.Terminal", "theme": "dark"}]
}
```

Variant spellings: wallpaper `kind` ∈ builtin(`name`)/solid(`color`)/
picture(`path`)/slideshow(`folder`); lock background additionally
`same_as_desktop`; start icon `kind` ∈
style_default/crab/custom(`path`); accent is a preset name or
`#rrggbb` everywhere it appears. Import rules: missing fields default,
unknown fields ignored (forward compatibility), newer `schema`
rejected, wrong types/unknown enum values/invalid model rejected
**wholesale** with every problem listed — import never half-applies.

## 6. Agent API (semantic actions, permissions, audit, undo)

`PersonalizationStore` owns settings + audit log + single-step undo;
user and agent changes should both go through it so audit/undo cover
everything.

- **Get**: `agent_get(key, …)` for the 16 `AGENT_GET_KEYS`
  (`theme`, `accent`, `wallpaper`, `wallpaper.fit`, `start.style`,
  `start.icon`, `taskbar.position/alignment/auto_hide/pins`, `font`,
  `cursor`, `lock_screen.background`, `color_filter`, `effects`,
  `app_overrides`). Requires `ReadPersonalization`; reads are audited.
- **Export**: `agent_export()` — Read only, audited as a read.
- **Set**: `apply_agent(&PersonalizationAction, …)` — 29 typed actions
  (`SetTheme`, `SetAccentPreset/Custom`, `SetWallpaperBuiltin/Solid/
  Picture/Slideshow/Fit`, `SetStartStyle/Icon`,
  `SetTaskbarPosition/Alignment/AutoHide`, `PinApp/UnpinApp/MovePin`,
  `SetFont`, `SetTextScale`, `SetUiScale`, `SetCursor`,
  `SetLockBackground`, `SetColorFilter`, `SetTransparency`,
  `SetReduceMotion`, `SetAnimations`, `SetAppOverride/
  RemoveAppOverride`, `ImportThemeJson`, `ResetSection`). No raw
  config-key, shell-command, or URL-wallpaper escape hatch.
- **Permissions**: `ReadPersonalization`, `ModifyAppearance`
  (theme/accent/filter/effects/overrides), `ModifyWallpaper`
  (wallpaper + lock background), `ModifyLayout` (Start/taskbar/pins),
  `ModifyTextAndCursor`, `ImportTheme`, `ResetPersonalization`
  (separate on purpose). `requires_confirmation()` flags import,
  reset, and anything pointing at a user file.
- **Atomicity/audit**: permission check → mutate a copy → validate →
  commit. Denials and validation failures change nothing and are
  audited as `Rejected`; commits audit as `ModelOnly` ("backend must
  apply and confirm") until a backend exists. Imported JSON contents
  are never copied into the log.
- **Reset**: `ResetSection{section}` over
  theme_and_accent / wallpaper / start_and_taskbar / font_and_cursor /
  lock_screen / color_and_effects / app_overrides / all.
- **Undo**: `undo_last()` restores the state before the last committed
  change. Single-step, no redo, second undo = `NothingToUndo`, and it
  requires the same permission the original change required (a
  read-only agent cannot revert the user's change).

## 7. Screenshot QA matrix (Light / Dark / Glass)

Run after the §0 panel-theming fix; before it, the Light/Dark panel
cells are **expected-fail** (that is the defect). Capture each cell at
the same window size; check text contrast, selected-pill visibility,
focus ring, and that no row text overlaps its control.

| Surface | Light | Dark | Glass | Also check |
|---|---|---|---|---|
| Settings → Personalization (all 25 rows, scrolled) | ☐ | ☐ | ☐ | accent ratio in row desc matches swatch row; low-contrast accent (yellow on Light) shows the warning text |
| Settings sidebar + panel chrome | ☐ | ☐ | ☐ | panel fill/text actually change per theme (defect cell) |
| Desktop (wallpaper + clock widget) | ☐ | ☐ | ☐ | each builtin wallpaper; solid colour; picture fit Fill/Fit/Center |
| Taskbar/dock (bottom + left, left + center alignment) | ☐ | ☐ | ☐ | pins in order, labels on/off, auto-hide reveal |
| Start/launcher (Windows / Linux / Crabby styles) | ☐ | ☐ | ☐ | crab icon in every style; custom icon; pinned-first vs all-apps-first |
| Lock screen | ☐ | ☐ | ☐ | same-as-desktop vs picture; blur/dim; notifications area on/off |
| Cursor (24px / 48px, tinted) | ☐ | ☐ | ☐ | size snaps to shipped sizes; visible on wallpaper and panel |
| Colour filters (grayscale, deuteranopia, warm) | ☐ | ☐ | ☐ | matches `apply_to()` reference colours; intensity 50% |
| Transparency off / opacity 40% / blur off | ☐ | ☐ | ☐ | text readable over busiest wallpaper at 40% |
| Text scale 130% + UI scale 125% | ☐ | ☐ | ☐ | no clipped row labels/descriptions |
| System theme with GTK dark / KDE light / no preference | — | ☐ | ☐ (fallback) | row desc names the preference source; unknown ⇒ Glass |
| Per-app override (one app Dark, shell Light) | ☐ | ☐ | — | only the overridden app changes |

Existing reference shots in `docs/` (`screenshot-light.png`,
`screenshot-dark.png`, `screenshot-glass-settings.png`,
`screenshot-current-settings.png`) predate this module; re-shoot rather
than trusting them for the cells above.

## 8. Wiring (integrator checklist — not done here)

1. `crates/crabby-shell/src/lib.rs`: add
   `pub mod settings_personalization;` (alphabetically after
   `settings_notifications`, before `settings_privacy_security`).
2. `settings.rs`: either embed `PersonalizationSettings` in `Settings`
   (preferred) or keep the three legacy fields as a view of it.
   Persist via `to_key_values()`/`from_key_values()` through
   `foundation::Config`; the legacy theme/accent/wallpaper spellings
   are compatible (§4). Note `THEMES` gains `"system"`, `ACCENTS`
   gains teal/pink/red/yellow + custom hex, `WALLPAPERS` gains
   dawn/midnight + solid/picture/slideshow spellings.
3. `main.rs`: fix the §0 defect (paint panel/settings from the
   resolved palette), render `rows()` for the Personalization
   category (25 rows need scrolling/paging — today's layout assumes
   ≤5), add a `Swatch` renderer arm or map it to `Info`, and route
   interactions through `PersonalizationStore` so audit/undo cover
   user changes too. Map row interactions to `PersonalizationAction`s
   rather than mutating fields directly.
4. Backends, in honesty order: shell-painted builtin/solid wallpaper
   (already partly there), taskbar position/alignment/auto-hide/pins
   layout, Start styles/icons, transparency/opacity/blur in the
   painter, reduce-motion in animations, colour-filter shader
   matching `apply_to()`, font family/size in the text engine, then
   OS wallpaper/cursor application per the §2 plans (each flips its
   status line only on backend confirmation). Windows/macOS system
   preference readout feeds `ThemeMode::resolve()`.
5. Agent surface: expose get/set/reset/undo with the §6 permissions
   wherever the other settings modules' agent actions are exposed;
   surface `requires_confirmation()` in the approval UI.

## 9. Gaps / deliberately out of scope

- No backend applies anything yet (wallpaper picture/slideshow, cursor,
  fonts, filters, layout are model + honest status lines).
- Settings panel theming defect (§0) is documented, not fixed —
  `main.rs` was out of scope for this module.
- No per-monitor wallpaper, no wallpaper scheduling beyond slideshow
  interval, no dynamic (time-of-day) wallpaper pairs.
- Font *availability* is not probed (no fontconfig enumeration in pure
  std); a missing family is a text-engine fallback concern.
- Cursor theme existence is not probed; name shape only.
- Undo is single-step with no redo, by design.
- Colour-filter matrices are simulation approximations; no claim of
  correction efficacy.
