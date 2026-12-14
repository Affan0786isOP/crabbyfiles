# CrabbyFiles Brand Guidelines 🦀

**Product:** CrabbyFiles — one file explorer, identical on Windows, Linux & Mac.
**Web:** https://crabbyfiles.com · **Repo:** https://github.com/crabbyfiles/crabbyfiles
**Tagline:** "One file explorer. Every OS."
**One-liner:** One file explorer, identical on Windows, Linux & Mac. Pure Rust, zero dependencies.

## Logo
The mark is a friendly orange crab (a nod to Ferris) on a navy rounded plate.
- **Icon only:** `logo/crabbyfiles-icon.svg` (+ PNG 256/512/1024) — avatars, favicons, app icons.
- **Horizontal lockup:** `logo/crabbyfiles-lockup-{dark,light,transparent}.png/.svg` — headers, README, press.
  - Dark lockup on dark/navy backgrounds; light lockup on white/light backgrounds.
- **Monochrome:** `logo/crabbyfiles-mono-{white,navy,black}.png` — single-color print, watermarks, engraving.
- **Clear space:** keep padding ≥ 25% of icon width on all sides. **Minimum size:** icon 16px, lockup 120px wide.
- Don't: stretch, recolor the crab, rotate, add drop shadows/outlines, place on busy photos, or separate crab from its navy plate (except mono versions).

## Color palette
| Role | Name | Hex | RGB | Use |
|---|---|---|---|---|
| Primary | Crab Orange | `#F06423` | 240,100,35 | Logo, CTAs, accents, links on dark |
| Primary dark | Burnt Crab | `#C74818` | 199,72,24 | Hover states, legs/details, text on light |
| Brand navy | Plate Navy | `#1E3A5F` | 30,58,95 | Logo plate, headers, dark surfaces |
| Deep navy | Deep Sea | `#122238` | 18,34,56 | Page/hero backgrounds (dark theme) |
| Cream | Belly Cream | `#FFF3E0` | 255,243,224 | Secondary text on navy, warm highlights |
| Ink | Ink | `#182030` | 24,32,48 | Body text on light, eyes/smile |
| Slate | Slate | `#64748B` | 100,116,139 | Muted text, borders |
| Light bg | Paper | `#F6F4F1` | 246,244,241 | Light-theme background |
| White | White | `#FFFFFF` | 255,255,255 | Text on navy, light surfaces |

Dark theme: Deep Sea bg, Plate Navy surfaces, White/Cream text, Crab Orange accents.
Light theme: Paper/White bg, Ink text, Burnt Crab links, Plate Navy headings.
Contrast: white on Deep Sea and Ink on Paper pass WCAG AA; Crab Orange is for large text/accents, not small body text on white (use Burnt Crab).

## Typography
- **Headings/UI:** Inter (fallback: system sans — Segoe UI / SF Pro / DejaVu Sans), Bold for display, SemiBold for subheads.
- **Body:** Inter Regular 16–18px, line-height 1.5.
- **Code/mono:** JetBrains Mono / ui-monospace.
- Wordmark is always "CrabbyFiles" (one word, capital C and F). Never "Crabby Files" or "crabbyfiles" in prose (lowercase only in URLs/handles/commands).

## Voice & tone
Friendly, direct, builder-to-builder. Playful about the crab, serious about performance and honesty.
- Do: concrete numbers, honest caveats ("unsigned for now", "VM-measured"), short sentences, 🦀 sparingly (1 per post max).
- Don't: hype/superlatives without evidence, fake benchmarks, spammy hashtags (max 2), dunking on Explorer/Finder/Nautilus — compare respectfully.
- Approved claims only: pure Rust, zero dependencies above the OS, identical UI across OSes, nearby sharing, MIT licensed.

## Social assets (`social/`)
| File | Size | Use |
|---|---|---|
| avatar-800.png | 800×800 | X / Reddit / Discord / YouTube avatar |
| x-header-1500x500.png | 1500×500 | X header |
| youtube-banner-2560x1440.png | 2560×1440 | YouTube banner (text in safe area) |
| discord-server-icon-512.png | 512×512 | Discord server icon |
| github-social-preview-1280x640.png | 1280×640 | GitHub repo social preview |
| og-image-1200x630.png | 1200×630 | Website OG/Twitter card |
| producthunt-thumbnail-240.png | 240×240 | Product Hunt thumbnail |
| producthunt-gallery-1270x760.png | 1270×760 | Product Hunt gallery |

## Templates (`templates/`)
- `announcement-post-1600x900.png` — replace headline/subline per announcement.
- `release-notes-header-1600x500.png` — replace version per release.
- `feature-spotlight-1200x675.png` — swap screenshot + feature name.
Regenerate everything: `python3 generate.py` (PIL; uses repo icon + screenshots).
