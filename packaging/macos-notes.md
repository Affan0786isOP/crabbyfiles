# macOS support

**Status: backend implemented, CI-built, never run on a Mac.**
As of 2026-12-14 there is a Cocoa platform backend
(`crates/platform/src/macos.rs`) written against the Objective-C
runtime directly — no crates, no Objective-C source — plus an
`.app` bundle script. CI builds it natively on `macos-latest`
(Apple Silicon) on every push, and the v0.1.0 release ships that
binary as `crabbyfiles-macos-arm64.zip` (`.app` + install notes +
LICENSE, SHA-256 in the release `SHA256SUMS.txt`). It also
type-checks for `x86_64-apple-darwin`, but no Intel/universal
build is published yet. Nobody has launched it on macOS yet, so
treat first contact as a smoke test, not a release.

## What exists

- Window + event loop: `NSApplication`/`NSWindow`, a runtime-created
  `NSView` subclass (flipped, top-left origin), CPU framebuffer
  presented via `NSBitmapImageRep` in `drawRect:`.
- Input: mouse (incl. right/other, drag, exit), scroll wheel
  (trackpad precise deltas scaled to lines), keyboard with
  key-code mapping, Cmd as the primary shortcut modifier, text
  from `keyDown:` characters. **No IME composition yet.**
- Clipboard: `NSPasteboard` text, file URLs (Finder copy/paste),
  PNG/TIFF image paste.
- Drag-and-drop: file drops in (`NSDraggingDestination`), drag-out
  via `NSDraggingSession` (copy only, no drag image).
- Shell: `NSWorkspace` open, known folders via
  `URLsForDirectory:` (Desktop/Documents/Downloads/Pictures/Music/
  Movies/Trash), real Trash via `NSFileManager.trashItemAtURL`.
- Embedded terminal via `forkpty` (libutil), settings/data under
  `~/Library/Application Support/CrabbyFiles`.
- Packaging: `packaging/macos/make-app.sh` + `Info.plist`
  (folder document type, `crabby-share://` URL scheme, local-network
  usage description for nearby sharing), `package-zip.sh` for the
  release zip. `make-app.sh` also runs on Linux (python3 builds
  the `.icns`), so a CI binary can be repackaged from the dev VM.
  User-facing Gatekeeper/checksum steps: `INSTALL-MACOS.md`,
  shipped inside the zip.

## Known gaps

- Retina: rendering is in logical points and upscaled by AppKit;
  text will be softer than native until backing-scale rendering.
- No Finder integration (default handler, Services/context menu,
  Quick Look extension), no FSEvents file watching (polling only),
  no native menu bar beyond Quit, single window.
- Unsigned/unnotarized: Gatekeeper will warn until Developer ID
  signing + notarization (needs Roshan's Apple Developer account).
- GPU presentation (Metal/Vulkan-via-MoltenVK) not wired; CPU only.

## Build on a Mac

```sh
cargo build --release
packaging/macos/make-app.sh
open "dist/CrabbyFiles.app"
# or the release zip (prints its SHA256SUMS.txt line):
packaging/macos/package-zip.sh
```
