# CrabbyFiles morning summary — 2026-12-16 (prep)

Prepared on isolated branch `docs/morning-summary-2026-12-16` from
`main` at `efc2c9b` (merge of
`feat/browser-webfonts-positions-floats-sw`, 2026-12-16 08:50 UTC).
This file is prep for the morning update, not a release note. Main
may have moved since; re-check the head before quoting numbers.

![Morning contact sheet: Explorer in Light/Dark/Glass, shell desktop, Settings, distro installer, and one Light shot per suite app](../screenshots/qa-contact-sheets/morning-2026-12-16-contact-sheet.png)

Contact sheet: `screenshots/qa-contact-sheets/morning-2026-12-16-contact-sheet.png`
(1920×1568, 40 labelled tiles: Explorer Light/Dark/Glass, shell
desktop, Settings Light, distro installer welcome, and the canonical
`*-light.png` for each of the 34 apps under `screenshots/apps/`).
It is a rendering overview, not functional proof — see honest gaps.

## Where things stand (verified by counting at `efc2c9b`)

- **204 commits since 2026-12-15 21:00** (79 merges) on this head.
- **49 workspace members** in `Cargo.toml` (50 crate directories;
  `crates/tls-rustls` is the quarantined, excluded prototype;
  `research/kernel` is likewise excluded research).
- **~470k lines of Rust** under `crates/` (414 `.rs` files,
  470,004 lines by `wc`-style count, tests and comments included).
- **2,199 `#[test]` attributes** under `crates/`. That is a count of
  test functions present, **not** a green run: this prep branch did
  not run `cargo test --workspace`. Do not quote a test total as
  "green" until the integrator's full run / CI on the quoted head
  is in hand.
- **419 gallery screenshots** under `screenshots/` excluding
  `qa-contact-sheets/` (423 PNGs including the 4 contact sheets).
  Every one of the 34 `screenshots/apps/*` directories has Light,
  Dark, and Glass shots by filename. Most are 1280×800 / 1280×820 /
  1280×900. Full gallery: `screenshots/README.md`.
- **72 top-level docs** in `docs/` (76 Markdown files including
  subdirectories).

Latest landed themes on this head, per `CHANGELOG.md` [Unreleased]
and the merge log: agent host GUI approval window + MCP live
hosting + suite undo tokens; browser webfonts/floats/positioning
with service workers as design only; shell login/lock greetd/PAM
subset (default-off, unwired) + Wayland layer-shell live bind;
distro installer prototype (dry-run only) + first-boot wizard;
PAKE nearby-sharing v3; MP3/Vorbis synthesis with Opus CELT still
design; kernel research prototypes (UEFI, CPU/IRQ, PCI/virtio/NVMe)
quarantined outside the shipped workspace.

## Docs status

Current and usable as-is:

- `CHANGELOG.md` [Unreleased] — detailed, honest about
  design-only/dry-run/mock limits; the best single source for
  "what landed".
- `screenshots/README.md` — 419-shot gallery, count checks out
  (excluding contact sheets).
- Recent subsystem docs (`AGENT_BUS.md`, `AGENT_MCP_HOST.md`,
  `DISTRO_INSTALLER.md`, `LOGIN_LOCK_INTEGRATION.md`,
  `SHELL_WM_CONTROL.md`, `OPUS_CELT_DESIGN.md`) state their own
  limits plainly.

Stale — fix before quoting publicly:

- `README.md:45-46`, `docs/ARCHITECTURE.md:69`,
  `docs/MARKETING.md:104`, `docs/PLAN.md:12` still say
  "620 tests green, ~120k lines, 8 workspace crates" (the v0.1.3
  snapshot). Reality at this head: 49 members, ~470k lines,
  2,199 test attributes (green total TBD by a full run).
- `README.md` Vision section still frames the suite/shell/distro
  as future phases; they now exist as crates and screenshots,
  with the limits below. The status table covers only the
  explorer, not the suite/shell/agent surface.
- `docs/AGENT_API.md` contradicts itself: the header points to
  `AGENT_BUS.md` for the MCP registry, but the "MCP adapter: not
  yet implemented" section still claims there is no MCP server.
  The bus/host docs (291 actions) supersede it; that section
  needs rewriting or deletion.
- `docs/LAUNCH_PLAN.md` has the only broken relative links found
  in a repo-wide Markdown link check (4): it links
  `docs/demo.gif`, `docs/USER_GUIDE.md`, `docs/PERFORMANCE.md`,
  `docs/PRIVACY.md` from inside `docs/`, so they resolve to
  `docs/docs/...`.
- `docs/PLAN.md` / `docs/TRACKER.md` are Dec 13–14 history; fine
  as history, misleading if read as current status. They should
  say so at the top, or point here / to the changelog.

## Honest gaps (do not oversell)

Real-hardware / real-service proof still owed:

- Windows: large-profile indexer RAM retest, ConPTY terminal and
  Explorer preview handler on real Windows, Win/mac system-tool
  backends (cross-checked + fixture-tested only), agent host
  round-trip on real Windows.
- macOS: CI on Apple Silicon only; no real-Mac
  Retina/Gatekeeper/Finder check. Builds unsigned/unnotarized
  everywhere (SmartScreen/Gatekeeper warnings stand).
- Wayland: mock-compositor verified; layer-shell now binds live
  when advertised, but buffer presentation/input routing and
  shell-binary driving are not wired, and no real-compositor run
  is claimed.
- Nearby sharing: PAKE v3 is our own unaudited composition;
  no real two-device LAN test yet. Android companion speaks v3
  in source but has never been compiled or run on a device.
- Network/mail: SMB/WebDAV depth and mail IMAP/IDLE/XOAUTH2 are
  mock-server tested, not verified against real servers;
  provider OAuth sign-in is not wired.
- Accessibility: AT-SPI present, Orca verification and Windows
  UIA pending; no live regions yet. Translations not
  native-reviewed.

Design-only / dry-run / stub, labelled as such in tree:

- Distro installer: GUI + job plan, `execute_real` refuses;
  persistence is a design with a refusing setup tool. Not an
  installable distro yet.
- Login/lock: greetd/PAM subset is default-off and unwired;
  nothing here is a production login screen or session lock.
  Windows credential provider / macOS loginwindow are design only.
- Browser service workers: registry/lifecycle model + wiring
  plan; `navigator.serviceWorker` absent. WOFF2/`local()` faces
  fail honestly in-page.
- Opus CELT: design + framing, no PCM synthesis. Quick Settings
  mutations land in a labelled stub executor. 27 Control Panel
  applets are model-only (UI wiring pending). Several Settings
  rows are "Stored" (persisted, not enforced — e.g. privacy
  location/mic/camera prompts).
- Kernel work is quarantined research, not a bootable Crabby OS,
  and must not be described as one.
- TLS: own TLS 1.3 still in the shipped path; rustls remains the
  quarantined step-2 prototype.

Screenshot caveats visible on the contact sheet itself:

- Several tiles prove rendering of demo/fixture data, not live
  function: browser start page, Paint demo scene, sparse PDF
  page, Firewall "status unavailable", Recovery at 0%, shell
  desktop mostly empty. That is fine for QA, but the morning
  update should not present the sheet as 40 finished apps.
- Light/Dark/Glass filename coverage is complete for suite apps;
  that is not the same as every screen eyeballed at 100% in all
  three themes after the latest polish round.

## Suggested morning wording (safe to send)

> Overnight the suite/shell/agent surface kept landing on main:
> 49 workspace crates, ~470k lines of Rust, 419 gallery
> screenshots with Light/Dark/Glass coverage for all 34 suite
> apps, agent approval window + MCP live hosting, browser
> webfonts/floats, and a dry-run distro installer prototype.
> Honest limits unchanged: unsigned builds, Mac/Wayland/real-LAN
> and several Windows paths still need real-hardware proof, and
> installer/login/service-worker/CELT pieces are prototype or
> design only. Contact sheet attached.

Before sending, the integrator should: (1) confirm the current
main head and CI state, (2) run or cite the full workspace test
total for that head, and (3) decide whether to refresh the stale
README/ARCHITECTURE counts in the same update.
