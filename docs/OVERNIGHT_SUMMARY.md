# Overnight Summary — for Roshan, morning of 2026-12-13

Good morning. You said keep working, keep it offline. That's what happened:
**no GitHub pushes overnight**, everything is in local commits, and there's a
zip ready at `~/workspace/your_files/unify-explorer-overnight.zip`.

## The numbers

| | When you went to sleep | Now |
|---|---:|---:|
| Tests green | 224 (last pushed) | **478** (+1 ignored) |
| Lines of Rust | ~28k | **~100.4k** across 104 files, 7 crates |
| Release binary | ~888 KiB | ~3.7 MiB, still one file, zero dependencies |
| Local commits | 9 | 26 |
| Idle memory (small folder) | ~11 MiB | ~14 MiB RSS (VM) |
| 100k-file folder startup | — | ~351 ms, 36.5 MiB RSS |

QA audit just ran: full workspace tests green, Windows target
(`x86_64-pc-windows-gnu`, all targets) type-checks clean after fixing one
warning. Clippy isn't installed in the VM and wasn't downloaded (offline),
so that check is still outstanding.

## What got built overnight

**Platform & engine**
- SMB2 client with NTLMv2 (verified against the MS-NLMP worked example)
- D-Bus wire codec (verified against a real `dbus-daemon`) + AT-SPI
  accessibility runtime server; app builds a live a11y tree, Tab focus
  traversal with a visible focus ring
- Wayland fixes (event-draining race + opcode collision), data-device
  clipboard/drag, XDND drag-out to other apps, INCR large clipboard,
  primary selection
- Vulkan SDF/glyph pipeline that matches the CPU painter pixel-for-pixel
  (max diff 1 on software Vulkan); CPU renderer still ships, GPU optional
- Font fallback, variable fonts, Arabic joining, Indic reordering

**Decoders & formats — all written from spec, no libraries**
- JPEG (baseline + progressive), GIF, WebP lossless + lossy + animated,
  PDF page renderer (matches poppler on test files)
- Archives: TAR/gzip, 7z incl. LZMA/LZMA2, xz, bzip2, zstd, RAR5 stored
  entries — browsable as folders in the app, compress/extract built in
- TLS 1.3 complete: all three cipher suites, X25519 + P-256,
  HelloRetryRequest, certificate chain verification, HTTPS browsing

**Explorer features**
- Column (Miller) and gallery views, embedded PTY terminal
- Persistent search index + content search (`content:"exact phrase"`),
  saved searches/collections, global search (Ctrl+Shift+F)
- Settings window (theme/accent/density/font/language), portable mode
- Network browsing in-app: SMB/WebDAV/FTP/HTTP, saved connections
  (passwords never written to disk)
- Tags/labels/ratings UI, Git status badges, drag shelf,
  paste-clipboard-as-file, operations queue (progress/pause/conflicts/
  verified copy/undo), full Properties dialog (permissions, hashes)
- Migration wizard (imports Nautilus/Dolphin bookmarks and Windows
  `.reg` exports, translates `C:\Users\…` → `~/…`), folder compare/sync
  and auto-organize UIs, pinned sidebar
- 7 languages + RTL layout mirroring, signed auto-update mechanism,
  crash handler + session restore, no telemetry
- Sandboxed WASM plugins (our own interpreter), shell integration
  (default file manager, context menus), Android companion skeleton
- Performance pass: 100k startup 554→351 ms, scroll/key CPU roughly halved

**Nearby sharing** (your Android-style feature) is now real end to end:
mDNS discovery, receiver mode with PIN accept, Noise XXpsk0 end-to-end
encryption with persistent identity, trusted devices with key-mismatch
warnings, QR pairing codes (our own QR generator), transfer
progress/pause/resume. A Kotlin Android companion skeleton mirrors the
protocol (source only — no Android SDK here to compile it).

## Honest gaps — what is NOT done

Nothing below is hidden in the docs; `docs/PLAN.md` now carries
per-phase checkboxes with the same honesty.

1. **Never run on real Windows.** The Win32 backend, registry shell
   integration, Recycle Bin, and COM thumbnail/preview skeleton only
   type-check. This is the single biggest unknown.
2. **Never run on a real Wayland compositor or real GPU** — mock
   compositor and software Vulkan (lavapipe) only. No GPU presentation
   (swapchain) or Direct3D yet; CPU painter is the shipped path.
3. **Nearby sharing never crossed a real LAN** — UDP multicast is blocked
   in this VM, so discovery is unit-tested and transfers are
   localhost-tested. Two-device test needed.
4. **Accessibility not verified with Orca**, and no Windows UIA bridge.
5. **IME composition and HiDPI/fractional scaling** not implemented.
6. Smaller holes: OCR search, SFTP/NFS, SMB signing/Kerberos, RAR
   compressed entries (algorithm is unpublished), deeper dialogs still
   English-only, some archive/network ops still block the UI thread,
   update mechanism has no server/key configured yet.
7. **Product decisions waiting on you:** license, code signing,
   update server, final name.

## Suggested next steps, in order

1. You review this + try the Linux build; say the word and everything
   pushes to GitHub (26 local commits → snapshot push).
2. First real-Windows smoke test — ideally you run it, or we find a
   Windows VM; expect a fix-up round.
3. Two-device nearby-share test on your LAN (Windows ↔ Linux).
4. Then: IME + HiDPI, GPU presentation, Orca pass, license decision.

Everything is tracked in `docs/TRACKER.md`; architecture and honest
status in `docs/ARCHITECTURE.md`; performance in `docs/PERFORMANCE.md`.
