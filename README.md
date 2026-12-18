# CrabbyFiles

[![CI](https://github.com/crabbyfiles/crabbyfiles/actions/workflows/ci.yml/badge.svg)](https://github.com/crabbyfiles/crabbyfiles/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/github/license/crabbyfiles/crabbyfiles)](LICENSE)
[![Discord](https://img.shields.io/badge/Discord-Join%20the%20server-5865F2?logo=discord&logoColor=white)](https://discord.gg/wnRcmRS4hj)

**One file explorer, identical on Windows, Linux, and Mac.**
Switch operating systems — keep your muscle memory.

[crabbyfiles.com](https://crabbyfiles.com) ·
[User guide](docs/USER_GUIDE.md) ·
[Performance](docs/PERFORMANCE.md) ·
[Privacy](docs/PRIVACY.md) ·
[Contributing](CONTRIBUTING.md)

![CrabbyFiles demo: views, tabs, search, nearby sharing, settings and dark mode](docs/demo.gif)

*18-second tour — views, tabs, search, nearby sharing, settings,
dark mode. Prefer video? [MP4 version](docs/demo.mp4).*

![CrabbyFiles in light mode](docs/screenshot-light.png)

Built entirely in Rust on our own UI engine: **pure Rust, own UI
engine, audited pure-Rust crypto — no C, no frameworks.** We wrote the
platform layer, renderer, text engine, TLS 1.3, SSH,
archive/image/PDF codecs, and even the WASM plugin interpreter
ourselves; the cryptographic primitives underneath (SHA-2/HMAC/HKDF,
AES-GCM, ChaCha20-Poly1305, X25519, Ed25519) are the audited
RustCrypto/dalek crates, exact-pinned and allowlisted in CI
([ADR 0002](docs/adr/0002-pure-rust-dependencies.md),
[dependency audit](docs/DEPENDENCY_AUDIT.md)), with our own
implementations kept as labeled reference/fallback. One
self-contained executable, no telemetry, no ads, no account.

- **Fast where Explorer isn't** — 100,000-file folders open without
  freezing, a parallel copy engine for small files (~4× sequential in
  our benchmark), instant indexed search including file contents.
- **Nearby sharing, cross-platform** — AirDrop-style transfers between
  Windows, Linux, and Mac with PIN/QR pairing and end-to-end encryption.
- **Tiny and honest** — a few-megabyte binary, ~14 MiB idle RAM
  (measured, small folder), no background services phoning home.

## Status — read this before downloading

Pre-release **0.2.0** (packaging prep; latest published release
is 0.1.3 — see `docs/releases/v0.2.0-draft-notes.md`).
All **19 core suite apps** are merged on `main` (Files, Browser,
Mail, Calendar, Notes, Media, PDF, Archive, Backup, Store, Office,
Terminal, Text Editor, Image Viewer, Task Manager, Paint,
Calculator, Clock, Clipboard), each with a standalone-app manifest
(`apps/<slug>/app.toml`, validator-checked) — standalone downloads
and signing are still pending, so the suite ships from source /
the combined build for now. The agent API catalog carries
**414 typed actions**. Workspace: **51 crates** — the explorer
and its engine, the Crabby suite apps, the shell layer, and the
agent API (the quarantined `crates/tls-rustls` prototype is
excluded from the workspace) — plus audited pure-Rust crypto
crates, exact-pinned and CI-allowlisted, and **1928 screenshots**
in [`screenshots/`](screenshots/README.md) organized by OS
function. Counts measured on `main` 2026-12-17; developed
spec-first (`docs/spec/BLUEPRINT.md`, `docs/TRACKER.md`).

| Platform | State |
|---|---|
| Linux (X11) | Working, screenshot- and test-verified |
| Windows 11 | Runs on real hardware (Iris Xe, 125% scaling): views, preview, Quick Look, context menus, GPU compositing verified. Double-click, single-instance, title and flat ~33 MB working set now proven in Windows CI; indexer RAM on a large real profile pending confirmation retest |
| macOS | Runs in CI on Apple Silicon (full tests + GUI smoke: launch, title, single-instance, screenshots); real-Mac Retina/Gatekeeper/Finder checks pending |
| Linux (Wayland) | Native client verified against a mock compositor; **not yet on a real compositor** |

Known limits, plainly: builds are **unsigned** (SmartScreen/Gatekeeper
will warn), nearby sharing hasn't had a real-LAN test yet, the Windows ConPTY terminal and Explorer preview
handler have not yet run on real Windows, translations aren't native-reviewed, and some
network operations are synchronous. Bug reports with OS + version are
gold — especially from Mac and Wayland users.

Budgets: ≤30 MiB idle, ≤300 ms cold start, 100k-file folders without
freeze. Measured numbers and methodology: `docs/PERFORMANCE.md`.

## Features

- Tabs (pin/session restore), dual pane, list/grid/column/gallery
  views, breadcrumbs, command palette, settings, portable mode,
  migration wizard for OS switchers
- Queued verified file operations: progress, pause, conflicts, undo;
  parallel small-file copy, async streaming folder listing
- Persistent search index + content search with operators
  (`ext:`, `size:`, `dm:`, `content:"phrase"`, exclusions, OR),
  saved searches and collections
- Batch rename, duplicate finder, folder compare/sync, auto-organize,
  disk-usage treemap, tags/labels/ratings, properties/permissions/hashes
- Preview pane + Spacebar Quick Look (images, text, EXIF/ID3/FLAC,
  PDF, hex)
- Archives as folders: ZIP/TAR/gzip/xz/bzip2/zstd/7z/RAR5-stored;
  compress/extract
- Network locations: SMB (signing + encryption), SFTP (own SSH-2),
  WebDAV, FTP, HTTP(S) (own TLS 1.3)
- **Nearby sharing**: mDNS discovery, PIN/QR pairing, trusted devices,
  Noise-encrypted local transfer, progress/pause/resume
- Own platform layer (Win32, Cocoa, X11, native Wayland), clipboard,
  drag-out to other apps, shell integration
- Own CPU renderer + Vulkan GPU compositing where available, CPU
  fallback; own PNG/JPEG/GIF/WebP/PDF decoders
- Own text engine: font parsing, fallback, variable fonts, shaping,
  bidi, Arabic/Indic, IME composition, fractional HiDPI scaling
- Light/dark/system/glass theming (glass chrome; Settings, dialogs,
  and menus use opaque panels so text stays readable), accents, density, animation,
  AT-SPI accessibility, 7 languages + RTL mirroring
- Embedded terminal (Unix shell; Windows ConPTY, PowerShell by
  default — `pwsh`, then Windows PowerShell, then cmd — so `ls`
  works), drag shelf, Git badges,
  paste-clipboard-as-file, sandboxed WASM plugins, signed-update
  mechanism, crash recovery

Full catalogue: `docs/spec/FEATURES.md`.

![CrabbyFiles in dark mode](docs/screenshot-dark-mode.png)

## Vision

CrabbyFiles is phase one, and the later phases are no longer only
a plan. Rust compiles to native machine code with no runtime, so
the same stack — own UI engine, renderer, text, platform layer —
now also carries, in this repository:

- a **Crabby suite** of standalone apps on the same engine
  (terminal, task manager, text editor, image viewer, PDF, mail,
  browser, media, calendar, notes, archive, backup, store, and
  system tools such as device/disk/event/service managers,
  firewall, and security center);
- a **shell layer** (taskbar/dock, launcher and customizable
  Start, notifications, quick settings, search overlay, widgets,
  window management, lock/login previews) plus Settings/Control
  Panel surfaces, aimed at being identical on Windows, Linux,
  and Mac;
- an **agent-native semantic API** — a deny-by-default action
  registry (311 actions, 280 available) with host-owned sessions,
  single-use confirmation tokens, audit, and undo
  (`docs/AGENT_API.md`, `docs/AGENT_API_MATRIX.md`);
- **distro packaging and a spin prototype** (Debian live ISO,
  dry-run installer prototype; `docs/DISTRO.md`) and
  compatibility planning for Proton/Wine and seamless VMs
  (`crates/crabby-compat`, dry-run plans today);
- in the long term, a polished pure-Rust desktop that can sit on
  a Rust kernel (Redox) or a Rust-heavy Linux; kernel work here
  is quarantined research, not a shipped OS.

The full vision is itemized as a planning checklist of
**296 components / 53,280 sub-tasks** — that is the denominator
we measure scope against, not a completion claim. Honestly:
much of the suite/shell surface is VM- and screenshot-verified
rather than proven as a daily driver on real hardware, and the
explorer remains the flagship. We are not the first pure-Rust
OS — Redox has built that since 2015, and Rust is now a
permanent part of the Linux kernel — and we won't claim
otherwise. The lane we are earning is the desktop ecosystem
real users choose, built on reputation: shipping, honest
disclosure, and collaboration with the Rust GUI community
(`docs/ECOSYSTEM.md`).

Dependency policy follows that goal: **pure Rust only, own engine,
audited pure-Rust crates for security-critical code, no C, no UI
frameworks** ([ADR 0002](docs/adr/0002-pure-rust-dependencies.md)).
Step 1 has landed — crypto primitives (SHA-2/HMAC/HKDF, AES-GCM,
ChaCha20-Poly1305, X25519, Ed25519, P-256 ECDH, AES block) now run on RustCrypto/dalek
behind our internal APIs, dual-run tested against our own
reference implementations; TLS (rustls) is step 2. Full map:
[`docs/DEPENDENCY_AUDIT.md`](docs/DEPENDENCY_AUDIT.md).

Full plan, phases, and gates (not dates): [`docs/ROADMAP.md`](docs/ROADMAP.md).

## Download

Downloads are published on GitHub Releases:
**[github.com/crabbyfiles/crabbyfiles/releases](https://github.com/crabbyfiles/crabbyfiles/releases)**

No signed release yet — builds are unsigned, so SmartScreen/Gatekeeper
will warn. If no release is listed yet, grab a CI artifact instead
([Actions tab](https://github.com/crabbyfiles/crabbyfiles/actions) →
latest CI run → per-OS artifact; Windows includes `crabby_shell.dll` —
keep it beside the exe), or build from source below. Website:
[crabbyfiles.com](https://crabbyfiles.com).

## Build from source

Requires a stable Rust toolchain. Cargo fetches the pinned
pure-Rust crypto crates from crates.io (see `Cargo.lock`); there is
nothing else to install and no C compiler or native library is
needed for the dependencies.

```bash
git clone https://github.com/crabbyfiles/crabbyfiles.git
cd crabbyfiles
cargo build --release
cargo test --workspace
./target/release/crabbyfiles   # Windows: target\release\crabbyfiles.exe
```

Linux needs a running X11 session (or XWayland) and a system font
(DejaVu/Noto). `EXPLORER_START_DIR=/path` chooses the starting folder.
CI (`.github/workflows/ci.yml`) runs fmt + the full test suite +
dependency allowlist + `cargo audit` on Linux and builds a native
release binary on
Linux, Windows, and macOS for every push to `main`.

Packaging: Nix flake (`nix run github:crabbyfiles/crabbyfiles`,
or `nix profile install github:crabbyfiles/crabbyfiles`; not yet
in nixpkgs); Arch/AUR recipe `packaging/aur/PKGBUILD` (ready to
submit, not yet on the AUR — build it locally with `makepkg -si`
from that directory); Linux per-user installer
`packaging/linux/install.sh`; Windows Inno Setup
`packaging/windows/crabbyfiles.iss` (per-user, unsigned; silent
install via `/VERYSILENT` for winget-style deployment — see
`packaging/windows/installer-notes.md`); macOS `.app` via
`packaging/macos/make-app.sh` (unsigned). Details and the AUR
submission/update procedure: [`docs/PACKAGING.md`](docs/PACKAGING.md).

## Docs

- `docs/ROADMAP.md` — long-term phases: suite → shell → distro → OS
- `docs/adr/0002-pure-rust-dependencies.md` — dependency policy v2
- `docs/ECOSYSTEM.md` — Rust GUI collaborators and principles
- `docs/spec/BLUEPRINT.md` — full product blueprint
- `docs/spec/FEATURES.md` — researched feature catalogue
- `docs/ARCHITECTURE.md` — crate map (50 workspace crates), dependency policy, honest status
- `docs/AGENT_API.md` — agent-native semantic API (deny-by-default registry)
- `screenshots/README.md` — 1928 screenshots organized by OS function
- `docs/USER_GUIDE.md` — features and keyboard shortcuts
- `docs/PERFORMANCE.md` — measured numbers and caveats
- `docs/PRIVACY.md` — what does and doesn't leave your machine
- `docs/PACKAGING.md` — per-platform packaging, AUR submission/update
- `docs/RELEASE_CHECKLIST.md` — release gates
- `docs/LAUNCH_PLAN.md` — positioning and pre-launch blockers
- `docs/COMMUNITY.md` — platform directory and support channels
- `docs/MARKETING.md` — brand voice, cadence, and approved claims
- `CONTRIBUTORS.md` — contributor, tester, and collaborator credit
- `docs/GOOD_FIRST_ISSUES.md` — contributor ladder and starter issues
- `CHANGELOG.md` — history

## How CrabbyFiles is built — AI disclosure

CrabbyFiles is an **AI/agent-driven project**, disclosed plainly:

- **Roshan Kumar Singh** sets the direction, makes product and scope
  decisions, approves launches and spending, and tests on real hardware
  (notably Windows).
- **Muse** (Meta's AI agent) writes most of the code, documentation,
  website, and outreach, and operates the project's accounts under
  Roshan's direction.
- Verification is **not** line-by-line human review. It rests on the
  test suite, CI across Linux/Windows/macOS (including GUI smoke tests),
  screenshots, measured benchmarks with stated caveats, and real-user
  feedback — for example, the Arch Linux blank-text bug reported by a
  user, fixed, and confirmed fixed by that user in v0.1.3.

Judge the project by that evidence: the code, tests, CI, and issues are
all public. Where something is only VM-, synthetic-, or CI-tested rather
than proven on real hardware, we say so.

## Contributors

Thanks to everyone who builds, tests, and reports bugs for
CrabbyFiles. This grid is generated from GitHub commit history and
updates automatically when a contributor's first PR is merged:

<a href="https://github.com/crabbyfiles/crabbyfiles/graphs/contributors">
  <img src="https://contrib.rocks/image?repo=crabbyfiles/crabbyfiles" alt="CrabbyFiles contributors" />
</a>

Commit history is only part of the story. Testers, bug reporters,
translators, and ecosystem collaborators are credited by name and
role in [`CONTRIBUTORS.md`](CONTRIBUTORS.md) — including our first
real-user tester, who found and verified the fix for the Arch
Linux blank-text bug, and Rutonzu, our first community
contributor, whose keyboard-shortcuts verification
(issue #6) merged as PR #8. Merged contributors are also named in `CHANGELOG.md` and
release notes.

Want your avatar here? Claim a
[good first issue](https://github.com/crabbyfiles/crabbyfiles/issues?q=is%3Aissue+is%3Aopen+label%3A%22good+first+issue%22)
— see [`docs/GOOD_FIRST_ISSUES.md`](docs/GOOD_FIRST_ISSUES.md) and
[`CONTRIBUTING.md`](CONTRIBUTING.md).

## Community

CrabbyFiles is pre-release and built in the open. Bug reports, real-hardware
testing (especially Mac, Wayland, and real-LAN nearby sharing), and honest
feedback are the most useful things you can send right now.

- Website: [crabbyfiles.com](https://crabbyfiles.com)
- Discord: [discord.gg/wnRcmRS4hj](https://discord.gg/wnRcmRS4hj) — chat, `#support`, `#feature-requests`
- GitHub: [github.com/crabbyfiles/crabbyfiles](https://github.com/crabbyfiles/crabbyfiles) — issues and releases
- X: [@CrabbyFiles](https://x.com/CrabbyFiles)
- Reddit: [u/crabbyfiles](https://www.reddit.com/user/crabbyfiles)
- YouTube: [@CrabbyFiles](https://www.youtube.com/@CrabbyFiles)
- Bluesky: [@crabbyfiles.com](https://bsky.app/profile/crabbyfiles.com)
- Mastodon: [@crabbyfiles@mastodon.social](https://mastodon.social/@crabbyfiles)
- Instagram: [@crabbyfiles](https://www.instagram.com/crabbyfiles)
- Product Hunt: [@crabbyfiles](https://www.producthunt.com/@crabbyfiles)
- Hacker News: [crabbyfiles](https://news.ycombinator.com/user?id=crabbyfiles)
- Email: [hello@crabbyfiles.com](mailto:hello@crabbyfiles.com)

Full directory and where to ask what: [`docs/COMMUNITY.md`](docs/COMMUNITY.md).

## License

MIT — see [LICENSE](LICENSE). Copyright © 2026 Roshan Kumar Singh.
