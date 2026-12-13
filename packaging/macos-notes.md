# macOS notes

**Status: not supported yet.** Unify Explorer targets Windows and Linux —
the same look and behavior on both, for people moving between them. There is
no macOS platform backend, and no `.app` bundle or DMG packaging.

## What a macOS port would take

The architecture is layered so a port is additive (see
`docs/ARCHITECTURE.md`): `foundation`, `render`, `unify-text`, `ui`, and
`unify-core` are platform-independent Rust/std. Only `crates/platform` needs a
new backend:

- Window + event loop via Cocoa/AppKit FFI (or raw `objc_msgSend`), presenting
  the CPU framebuffer through a `CGImage`/`CALayer`.
- Clipboard via `NSPasteboard`, drag-and-drop via `NSDraggingSession`.
- Trash via `NSFileManager.trashItem`, file watching via FSEvents.
- Keychain-free settings under `~/Library/Application Support/`.

Packaging would then be a standard `.app` bundle (Info.plist, `icon.icns`
generated from `assets/icon.svg`), signed + notarized, distributed as a DMG
or via Homebrew cask.

## Why not now

The product promise is Windows↔Linux familiarity. macOS already has Finder
with a different idiom; a port is a later decision, not a launch requirement.
Nothing in the current code should block it — flag anything that does as a bug.
