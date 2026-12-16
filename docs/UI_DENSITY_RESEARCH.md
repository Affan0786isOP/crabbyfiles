# UI density / scale / text size — research and Crabby defaults

Researched 2026-12-16 from vendor HIGs and platform docs (sources
below). Goal: customizable UI scale / density / text size with
slider ranges supported end to end (suite-ui, shell, Explorer,
Settings), and a roomier default button padding.

## What established OSes do

| | Windows 11 (WinUI/Fluent) | macOS | GNOME (libadwaita) | KDE Plasma (Kirigami/Breeze) | Ubuntu (Yaru/GNOME) |
|---|---|---|---|---|---|
| Body / caption text | Body 14/20, Caption 12/16, Body Strong 14 semibold | Body 13 (min 10), sidebar text follows icon size | Body ~11pt (~14.7px), caption smaller; relative sizes, never hard-coded | Default font ~10pt; gridUnit 18 ≈ M-width | Ubuntu font 11pt default |
| Button / control height | 32px controls; nav item 36px; command bar 40px | 28px default control target (20 min), ~12pt padding around bezeled controls | Buttons/entries min-height 34px; header bar 46px | Buttons ≥72×32px; line edits ≥80×32 | Inherits GNOME 34px |
| Button side padding | 12px (`0 12px`); 8px between buttons, 12px control↔label, 16px surface↔text | ~12pt bezeled / 24pt bezel-less spacing around controls | Label padding 12px each side (classic HIG); boxed-list rows inset 12px | smallSpacing 4 / medium 6 / large 8; ≥smallSpacing inside controls, 2× in frames | Inherits GNOME |
| Spacing scale | 4px grid: 4/8/12/16/24… | 8pt-ish rhythm, 20pt margins | 6px increments: 6/12/18; 12px dialog border | 4/6/8 + gridUnit 18 multiples | Inherits GNOME |
| List / settings row height | Explorer rows roomy by default; Settings cards ~64px with subtitle | Sidebar rows follow Small/Medium/Large icon size | Action rows min-height 50px (+2+2 padding ≈54); rich-list rows 32px min, 8×12 padding; navigation sidebar rows 36px, 0×8 padding | List icons 22px (no subtitle) / 32px (subtitle) | Inherits GNOME |
| Icon sizes | 16px inline, 32px list; Explorer Small/Medium/Large/Extra-large | Sidebar Small/Medium/Large; Finder icon slider + text-size popup | 16px symbolic, 20px medium | 16 / 22 / 32 / 48 / 64 / 128 | Dock/Finder-style sizes via GNOME |
| Density option | Explorer **Compact view** toggle (row padding only; icon/font unchanged) | Sidebar icon size S/M/L (icons + text together) | No density toggle; Large Text + display scale instead | No density toggle; global scale + font/icon scaling separately | No density toggle |
| Text-size slider | Accessibility **Text size 100–225%** slider with live preview | Accessibility preferred-reading-size slider (desktop, sidebars, supporting apps); Finder text-size popup | Accessibility **Large Text** (text-scaling-factor, 1.25×; factor itself is free-form, e.g. 1.25) | Font size / Force fonts DPI separately from global scale | **Large Text** enlarges text 1.2× |
| Display / UI scaling | Presets 100/125/150/175/200% (+ custom 100–500, not recommended) | Resolution ladder (Larger Text ↔ More Space) per display | Fractional 100/125/150/175/200% | Global scale slider, 5% steps (50–300% on Wayland) | Fractional scaling 100/125/150/175/200% |

Takeaways: (1) every OS separates *display/UI scale* (everything)
from *text size* (text only); (2) density, where it exists, is a
small preset set (Compact toggle, S/M/L), not a free slider;
(3) default controls cluster at 32–36px tall with 12–16px side
padding and 14px-ish body text; (4) settings rows are tall
(~54–64px) because they carry a subtitle; (5) sliders snap to
5% steps (KDE) and text sliders top out at 225% (Windows).

## Crabby model (implemented)

One shared model, three composable knobs plus fine-tune sliders:

- **Density preset** — Compact / Comfortable (default) / Spacious
  in Explorer; Compact / Default / Spacious / Large / Custom in
  Shell Settings (Custom = sliders diverged from a preset).
  `ui::Density` + `crabby_suite_ui::UiDensity`.
- **UI scale slider 75–200%, 5% steps** — everything scales.
  (Ubuntu/Windows preset range, KDE step, 75% floor for dense
  hi-res panels; capped at 200% so fixed layouts stay usable.)
- **Text size slider 80–225%, 5% steps** — text only, composing
  with UI scale. (Windows range, extended below 100% like
  GNOME's factor.)
- Shell fine-tune sliders: padding 60–160%, icon size 75–200%,
  corner radius 0–200%, taskbar 75–150%, sidebar 75–150%.
- Row/control heights are floored by the effective font size
  (≥1.9× font single-line, ≥3.2× settings rows), so large text
  grows its container instead of clipping — the GNOME large-text
  test, as unit tests.

### Default geometry change (Comfortable, 100%/100%)

| Token | Before | Now | Reference |
|---|---|---|---|
| Suite button label side padding | 5px clip | **16px** | WinUI 12, GNOME 12, surface inset 16 |
| `ui` widget button padding / height | 12px / 36px | **16px / 36px** | — |
| Chip side padding / height | 9px / 22px | **12px / 24px** | GNOME/KDE small controls |
| Tab padding / height | 15px / 34px | **16px / 36px** | WinUI nav item 36 |
| Explorer list row | 36px | **40px** | Win11 roomy rows |
| Settings row | 56px | **64px** (grows with text) | GNOME ~54, Win11 cards ~64 |
| Control height | 32px (Explorer settings) | **36px** token | Win 32 / GNOME 34 / touch 44 |
| Title bar (suite) | 54px | 56px, scales | GNOME header 46 + subtitle |
| Body text | 14px | 14px | WinUI Body |

Compact = 12px padding, 32px controls/rows (Windows Compact /
KDE minimums). Spacious = 20px padding, 42px controls, 46px
rows (approaching the 44px touch target).

### Where it is wired

- `crates/ui/src/density.rs` — canonical `Density`,
  `UiScaleSettings` (snap/clamp, slider frac helpers, metrics).
- `ui::Theme::with_density` — spacing/row/control/padding/icon/
  font tokens; Explorer theme derives from it.
- `crabby-suite-ui::density` — `UiDensity` slider superset,
  process-global current + `Metrics`, shared-file loader
  (`appearance.*` keys, legacy `display.scale_pct` /
  `accessibility.text_scale_pct` fallbacks, `CRABBY_UI_*` env
  overrides for QA). Suite chrome (buttons, chips, tabs, pills,
  search, title/status bars, window chrome) reads it live.
- Explorer Settings → Appearance: density segments, font-size
  stepper, **UI scale** and **Text size** sliders; persisted to
  the shared settings file and mirrored to shell keys.
- Shell Settings: Display scale slider, Accessibility text-size
  slider, Personalization density preset + UI/padding/icon/
  radius/taskbar/sidebar sliders; shell layout (taskbar,
  desktop icons, Settings rows/sidebar/controls) rescales live.
- Screenshot QA: `screenshots/density/` (Light/Dark/Glass ×
  Compact/Default/Spacious/Large, shell desktop + Settings),
  regenerated by `tools/render-density-screenshots.sh`.

## Sources

- Microsoft, Content layout and spacing (WinUI): 8epx between
  buttons, 12epx control↔label, 16epx surface↔text; type ramp
  Body 14/Caption 12. https://learn.microsoft.com/nb-no/windows/apps/design/style/spacing
- WinUI control geometry (32px button, `0 12px` padding, 36px
  nav item): https://rickylabs.github.io/netscript/design-system/themes/fluent/
- Windows text-size slider 100–225%, display scale presets and
  custom 100–500: https://i5apps.com/how-to-change-font-size-on-computer-screen-in-windows-11-easily/
  and https://vgsources.com/how-to-change-the-font-size-in-windows-11/
- Windows 11 Explorer Compact view (padding only):
  https://howto.mediadoma.com/how-to-enable-compact-view-in-windows-11-file-explorer
- Apple HIG sizes (macOS 28px control, Body 13/10, 12/24pt
  padding): https://appto.store/glossary/human-interface-guidelines
- Apple Support, make text/items bigger on Mac (reading-size
  slider, sidebar icon size S/M/L, Finder text/icon size):
  https://support.apple.com/en-sg/guide/mac-help/mchld786f2cd/14.0/mac/14.0
- GNOME HIG typography + accessibility (large text test):
  https://developer.gnome.org/hig/guidelines/typography.html
  https://developer.gnome.org/hig/guidelines/accessibility.html
- GNOME classic layout spacing (6px increments, 12px button
  label padding): https://wiki.gnome.org/Design(2f)HIG(2f)Planning(2f)Layout.html
- libadwaita metrics (34px buttons, 46px header, ~54px rows,
  36px sidebar rows): https://pub.dev/documentation/adwaitter/latest/adwaitter/AdwMetrics-class.html
  and https://git.launchpad.net/ubuntu/+source/libadwaita-1/tree/src/stylesheet/widgets/_lists.scss?h=applied/1.2.1-2&id=e881395d82384cb801137832acc611278179f630
- KDE Kirigami units (gridUnit 18, spacing 4/6/8, icons
  16/22/32/48/64/128): https://sonicde.org/docs/developer/plasma/widget/plasma-qml-api
  and layout guidance https://sonicde.org/docs/developer/hig/layout-and-navigation
- KDE minimum control sizes (buttons 72×32):
  https://aresluna.org/ui-style-guides/KDE/KDE Human Interface Guidelines (2021)/layout/metrics.html
- KDE global scale 5% steps, font DPI separate:
  https://kdos.dev/kfs/16-wiki-displays-and-scaling.html
- Ubuntu fractional scaling 100–200% + Large Text 1.2×:
  https://androidexperto.com/how-to-fix-small-icons-on-a-4k-display-in-ubuntu/
  and https://geekrewind.com/how-to-enable-or-disable-fractional-scaling-in-ubuntu-linux/
