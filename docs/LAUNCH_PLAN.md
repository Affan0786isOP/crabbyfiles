# Launch Plan — Unify Explorer

Status: pre-launch. Nothing here ships until the pre-launch checklist's
blocking items are done. The product is real and broad; the launch risk is
not features, it's first contact on real Windows/Mac hardware.

## Positioning

**One-liner:** One file explorer, identical on Windows, Linux, and Mac —
switch operating systems, keep your muscle memory.

**Supporting claims (all demonstrable, none inflated):**

- 3.7 MB single executable, ~14 MB idle RAM, window in ~6 ms
- 100,000-file folders open without freezing (~350 ms in a weak VM)
- Parallel copy engine: 10,000 small files ~4x faster than sequential
  in our VM benchmark (rustyfiles-class approach)
- Nearby sharing between Windows/Linux/Mac with PIN/QR pairing and
  end-to-end encryption — AirDrop-style, cross-platform
- Built from scratch in Rust: own UI engine, renderer, text engine,
  TLS 1.3, archive/image/PDF codecs, WASM plugin interpreter.
  Zero dependencies above the OS.
- No telemetry, no ads, no account.

**Audience, in order:**

1. People switching Windows → Linux (or dual-booting) who want one
   familiar file manager everywhere. This is the emotional hook.
2. Power users frustrated with Explorer/Finder slowness on huge folders
   and small-file copies.
3. Rust / systems programmers who will appreciate the from-scratch
   engine and zero-dependency constraint (HN, r/rust).

**Anti-positioning (say it plainly, it builds trust):** not a pixel clone
of Explorer; not yet proven on real Windows/Mac hardware at time of
writing; some deeper dialogs English-only; unsigned builds until signing
is sorted.

## Name analysis

### Keep "Unify Explorer"?

Pros: descriptive, says the point (unify), repo/brand already exist,
searchable-ish with the qualifier "Unify".

Cons:

- **Trademark caution:** "Explorer" is Microsoft's product name (File
  Explorer, formerly Windows Explorer). Using "Explorer" descriptively
  for a file manager is common (Explorer++, XYplorer) and generally
  tolerated, but it is not risk-free, and it makes the product sound
  like a Windows clone rather than a cross-platform original. Do not
  use Microsoft logos/trade dress; avoid "Windows Explorer" phrasing in
  marketing; a rename before public launch is much cheaper than after.
- Generic: hard to own in search results, app stores, domains.
- "Unify" is used by many products (Ubiquiti UniFi is the big one —
  different spelling, same pronunciation; confusion possible).

### Alternatives to evaluate

Criteria: short, pronounceable, ownable in search, domain plausibly
available (.app/.dev/.io), no major trademark collisions, works as a
verb/noun, not tied to one OS.

| Name | Angle | Notes |
|---|---|---|
| **Unify Files** | Keep "Unify", drop "Explorer" | Lowest-risk evolution; still generic |
| **Sameplace** | "Your files, same place on every OS" | Emotional, ownable |
| **Wayfare** | Files that travel with you | Nice, check collisions |
| **Ferry** | Carries files between systems/devices | Short, friendly; nearby-share story fits |
| **Portside** | Port = harbor + portability | Distinctive |
| **Onepane** | One interface everywhere | Descriptive of dual-pane too |
| **Crosspane** | Cross-platform + panes | Technical, clear |
| **Homeroom** | Feels like home on any OS | Warm; education collisions possible |

Recommendation: shortlist 3, then check (a) trademark databases
(USPTO/EUIPO), (b) domain availability, (c) GitHub org/repo name,
(d) app-store name collisions, (e) say-it-out-loud test. Decide before
the public launch posts; renaming after HN is painful. Until then,
"Unify Explorer" remains the working name and the repo name.

## Demo video scripts

### 30-second cut (social / README hero)

| Time | Visual | Caption/VO |
|---|---|---|
| 0–3s | Explorer opening a 100k folder, spinner | "File Explorer, 100,000 files…" |
| 3–6s | Ours opening same folder instantly, smooth scroll | "…ours. Same folder." |
| 6–11s | Copy 10,000 small files, progress flies; Explorer counter crawls in split-screen | "10,000 small files. Parallel copy engine." |
| 11–17s | Right-click → Share nearby → phone/PC appears → PIN match → transfer completes | "AirDrop-style sharing. Windows to Linux." |
| 17–23s | Same window on Windows, then Linux, then Mac — identical UI, tabs/panes | "One file explorer. Every OS. Same muscle memory." |
| 23–27s | Task Manager: 14 MB RAM; file size 3.7 MB | "3.7 megabytes. No telemetry." |
| 27–30s | Logo + name + URL | "Download free." |

Rules: real hardware, real files, no sped-up footage (state it in the
caption), captions burned in (most views are muted), vertical 9:16 and
horizontal 16:9 cuts.

### 2-minute cut (YouTube / Product Hunt / website)

1. **Hook (0–15s):** the 30s script's first three beats.
2. **The switch story (15–45s):** migration wizard importing bookmarks,
   path translation table (C:\Users → /home), identical shortcuts.
3. **Power features montage (45–90s):** dual pane, column/gallery
   views, Spacebar Quick Look, content search with snippets, archives
   as folders, embedded terminal, tags/Git badges, command palette.
4. **Nearby sharing deep beat (90–110s):** QR pairing, trusted device,
   encrypted transfer with progress/pause.
5. **Under the hood (110–120s):** "Own UI engine, own TLS, own codecs,
   zero dependencies — 100k lines of Rust" + download CTA.

## README hero rewrite (draft)

Replace the current top of README.md with:

```markdown
# Unify Explorer

**One file explorer, identical on Windows, Linux, and Mac.**
Switch operating systems — keep your muscle memory.

![demo](docs/demo.gif)

- **Fast where Explorer isn't:** 100,000-file folders open without
  freezing; parallel copy engine for small files; instant indexed
  search including file contents.
- **Nearby sharing, cross-platform:** AirDrop-style transfers between
  Windows, Linux, and Mac — PIN/QR pairing, end-to-end encrypted.
- **Tiny and honest:** one 3.7 MB executable, ~14 MB idle RAM,
  no telemetry, no ads, no account.
- **Built from scratch in Rust:** own UI engine, renderer, text engine,
  TLS 1.3, and codecs. Zero dependencies above the OS.

[Download](#) · [User guide](docs/USER_GUIDE.md) ·
[Performance numbers](docs/PERFORMANCE.md) · [Privacy](docs/PRIVACY.md)

> Pre-release. Linux build is verified; Windows/macOS builds are
> cross-compiled and type-checked, awaiting broad hardware testing.
> Bug reports with your OS/version are gold.
```

Keep the existing Status/Features/Screenshots sections below the hero;
update screenshots to the current polished UI (screenshot-current-*.png)
and remove stale ones. Note: PNGs currently can't be pushed through the
GitHub connector (text-only) — hero images need a manual git push from a
local clone, or host images in a release asset.

## Launch channels sequence

Do not launch everywhere the same day. Sequence builds proof and lets
early bugs get fixed before the biggest audiences.

1. **Soft launch (week 0):** GitHub repo public, release with binaries,
   README hero, issue templates live. Share with a handful of testers
   on real Windows/Mac/Linux. Fix first-contact bugs.
2. **r/rust + Hacker News "Show HN" (week 1):** angle = from-scratch
   engine, zero dependencies, numbers. HN title style:
   "Show HN: A file explorer that's identical on Windows/Linux/Mac,
   built from scratch in Rust". Be present in comments all day;
   honesty about untested platforms plays well here.
3. **r/linux + r/windows (week 1–2, staggered):** angle per audience —
   r/linux: "switching from Windows without relearning your file
   manager + nearby sharing with Windows PCs"; r/windows: "faster than
   Explorer on huge folders and small-file copies, with AirDrop-style
   sharing". Follow each sub's self-promo rules; lead with the demo
   video/GIF, not a download link.
4. **Product Hunt (week 2–3):** only once Windows build is proven and
   installer is signed (or SmartScreen story is handled). PH rewards
   polish + a maker comment with the story.
5. **Ongoing:** short demo clips (copy race, 100k folder, nearby share)
   for X/YouTube Shorts/TikTok; changelog posts per release;
   "built in public" dev log if energy allows.

Never buy votes, never cross-post identical text, disclose "I built
this" everywhere.

## Pre-launch checklist

### Blocking (do not launch without)

- [ ] Windows smoke test on real Windows 10 + 11: launch, browse,
      copy/move/delete, clipboard, drag in/out, context menus,
      settings, nearby share to/from Linux, uninstall cleanly
- [ ] macOS smoke test on a real Mac (Apple Silicon): same list +
      Gatekeeper flow documented
- [ ] Wayland compositor test (GNOME + KDE) and X11 test
- [ ] Nearby share over a real LAN, two physical devices, both directions
- [ ] License decision (MIT/Apache-2.0 vs GPL vs proprietary) and
      LICENSE file in repo — currently undecided/private; public launch
      without a license means "all rights reserved" by default
- [ ] Code signing: Windows Authenticode cert (or accept SmartScreen
      warnings and document them), macOS Developer ID + notarization
- [ ] Installers: Windows (Inno Setup script exists — verify), Linux
      (.desktop/install.sh verified; consider Flatpak/AppImage),
      macOS .app bundle (script exists — verify on Mac)
- [ ] Name/trademark/domain decision (see above) + reserve domain,
      GitHub org, social handles
- [ ] Crash-free first run: migration wizard, default settings,
      no-config startup on all three OSes
- [ ] Update mechanism: manifest host + signing key configured, or
      explicitly ship without auto-update and say so

### Important (launch week)

- [ ] Website: one page — hero demo, downloads per OS, screenshots,
      privacy statement, changelog link. Static, no trackers.
- [ ] README hero + fresh screenshots + demo GIF (manual PNG push)
- [ ] GitHub issue templates (bug/feature) + CONTRIBUTING refresh
      — added alongside this plan
- [ ] Release notes + checksums (SHA-256) for every binary
- [ ] Support expectations stated: response time, where to report,
      known-issues list
- [ ] Analytics-free metrics: GitHub release download counts, stars,
      issue volume — no in-app telemetry (privacy doc already promises
      none; keep it that way)
- [ ] Press/creator kit: logo, screenshots, one-pager, demo video files

### Nice to have

- [ ] Built-in speed test (rustyfiles-style) so users verify claims
- [ ] Flatpak/AppImage, winget, Homebrew cask submissions
- [ ] Localization of deeper dialogs beyond main chrome

## Risks

- **Defender/SmartScreen false positive:** unsigned Rust binaries with
  shell integration get flagged (rustyfiles' README carries this exact
  warning). Mitigations: code signing, submit false-positive reports to
  Microsoft, reproducible builds, checksums, build-from-source docs.
- **Trademark:** "Explorer" (Microsoft), "Unify/UniFi" confusion.
  Mitigate by renaming before launch or keeping descriptive use clean.
- **First-contact bugs:** Windows/Mac/Wayland/GPU/LAN paths are
  type-checked/mock-tested only. A crashy launch thread is the biggest
  reputational risk — hence soft launch + staggered channels.
- **Support load:** three OSes × file-manager edge cases (network
  shares, permissions, weird filesystems). Templates + known-issues
  page + honest scope statements keep it survivable.
- **Comparison trap:** rustyfiles/Files/Explorer comparisons will
  happen; compete on cross-platform + sharing + size, concede polish
  gaps gracefully, ship fixes fast.
- **Security scrutiny:** own TLS/crypto/codecs invite audit questions.
  Publish the honest-limits docs; welcome reports; fix loudly.

## Metrics to watch (analytics-free)

- GitHub: stars/day, release downloads per OS, issue count + severity,
  time-to-first-response
- Conversion: downloads → (self-reported) daily use via issues/discussions
- Quality: crash reports per release, Defender false-positive reports
- Channel: which post drove downloads (referrer-free: ask in release
  notes / watch timing)
- Retention proxy: update-check manifest hits if update server exists
  (aggregate counts only, no identifiers — disclose in PRIVACY.md)

Success at 30 days: proven on all three OSes, no launch-blocking bugs
open, a few hundred real users, one channel that clearly works.
