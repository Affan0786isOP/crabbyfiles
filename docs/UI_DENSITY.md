# Crabby UI size & density

How Crabby's element sizes were chosen, and what the user can
customize. Researched 2026-12-16 against the established
desktops; Crabby defaults sit at the comfortable end because the
feedback was that buttons needed more padding.

## What the established desktops do (logical px at 100%)

| Property | Windows 11 Fluent | macOS HIG | GNOME/libadwaita | KDE Kirigami/Breeze |
|---|---|---|---|---|
| Body text | 14 | 13pt | 11pt ≈ 14.7 | 10pt ≈ 13.3 |
| Caption | 12 | 10pt | 9pt ≈ 12 | 8pt ≈ 10.7 |
| Button/control height | 32 (compact fields 24) | 28 default, 22–24 push | 34 | 32–34 |
| Button side padding | ~12 | ~12 | ~12 | ~10–12 |
| List row | 40 (compact 32) | 24–28 | sidebar 36, boxed 54 | 24–26 |
| Toolbar/header | command bar ~48 | unified ~52 | header bar 46–47 | ~40 |
| Title bar | ~32, caption btns 46 wide | menu bar 24 | top bar ~32 | panel ~44 |
| Sidebar width | NavView 320, rail 48 | 220–320 | 180–280 (25%) | drawer ~252 |
| Control icon | 16 | ~16 | 16 symbolic | 16 / 22 toolbar |
| Taskbar/dock | 48, buttons 40, icons 24 | Dock slider | — | panel ~44 |
| Spacing grid | 4 (4/8/12/16/24/32/48) | — | 6 (6/12/18/24) | 4/6/8, gridUnit 18 |
| Density options | Default / Compact | control sizes, sidebar S/M/L | fixed + text scaling | font/scale driven |
| Display scale | 100–200% in 25% steps, custom to 500% | scaled resolutions | integer + fractional 25% | 50–300%, 5% steps |
| Text-only scale | 100–225% | preferred reading size | continuous factor, Large Text 1.25× | font pt / DPI |
| Touch target | 40 min, 44 optimized | 28 default | ~34–36 in practice | 32 button min |

Sources: Microsoft Fluent typography + compact sizing + touch
targeting (learn.microsoft.com/windows/apps/design), Apple HIG
typography/accessibility (developer.apple.com/design), GNOME HIG
typography/layout (developer.gnome.org/hig) and libadwaita
metrics, KDE HIG layout/units/metrics (develop.kde.org/hig).

Convergence: body 13–15px, caption 10–12px, controls 28–34px,
rows 24–40px by touch orientation, headers 40–52px, sidebars
180–320px, 16px control icons, 24px pointer floor / 40–44px
touch targets.

## Crabby defaults (100%)

Windows-familiar layout, Crabby identity, roomier than Fluent:

- Type: caption 12, body 14, body-lg 15.5, title 18, display 30
- Controls: 36px tall, **16px button side padding**, chips 26px,
  tabs 38px, search 42px, toggle 52×30
- Rows: list 42px, Settings rows 64px (title+desc+control, like
  GNOME boxed lists at 54px but with larger text), card padding
  18px, card gap 10px
- Chrome: title bar 56px, status bar 32px, taskbar 56px,
  sidebar 232px (Settings 220px)
- Icons: 16/20/28 ladder, 44px tiles, 48px desktop icons
- Radius: 6/10/14/18 ladder; spacing on a 4px grid
- Minimum hit target 40px at default density (24px floor)

## Customizable sliders (Settings → Personalization / Display /
## Accessibility, persisted in `~/.config/crabby/settings.toml`)

| Slider | Range | Step | Applies to |
|---|---|---|---|
| Size & density preset | Compact / Default / Spacious / Large / Custom | — | all axes below |
| UI scale | 75–200% | 5% | everything (text, controls, icons, spacing, chrome) |
| Text size | 80–225% | 5% | all text (compounds with UI scale, as on Windows) |
| Padding & density | 60–160% | 5% | button/row/card padding, gaps, row heights |
| Icon size | 75–200% | 5% | desktop/taskbar/sidebar/tile icons |
| Corner radius | 0–200% | 10% | every rounded corner (0 = square) |
| Taskbar size | 75–150% | 5% | taskbar height + its buttons |
| Sidebar width | 75–150% | 5% | Settings + app sidebars |
| Display scale | 75–200% | 5% | stored for compositor/session |
| Explorer font size | 11–20px | 1px | file list text (existing) |
| Explorer density | Compact/Comfortable/Spacious | — | file rows/cells (existing, seeds padding) |

Sliders are clickable bars with −/+ steppers; changes apply live
in the shell and shared suite chrome, and persist under
`appearance.*` keys every Crabby app reads at startup
(`crabby-suite-ui::density`). Screenshot-QA env overrides:
`CRABBY_UI_SCALE`, `CRABBY_TEXT_SCALE`, `CRABBY_PADDING`,
`CRABBY_ICON_SCALE`, `CRABBY_DENSITY_PRESET`.

Safeguards: values clamp+snap on load (hand-edited files cannot
break layout), text compounding caps, row/control heights grow
with text size so glyphs never clip inside fixed rows, and hit
targets never go below 24px.
