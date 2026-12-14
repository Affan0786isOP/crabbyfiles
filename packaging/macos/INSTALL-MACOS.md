# CrabbyFiles on macOS — install notes

Pre-release build. Read the honest status first:

- **Apple Silicon (arm64) only** in this zip; macOS 11 or newer.
  There is no Intel/universal build yet.
- **Not Developer ID signed and not notarized.** macOS Gatekeeper
  will warn, and may refuse a plain double-click. That is expected
  for now, not a sign the download is corrupt — but do verify the
  checksum (below) so you know you have the file we published.
- The macOS backend is **compile- and CI-verified but has not yet
  been run on a real Mac** by us. First launches are smoke tests;
  please report what breaks (macOS version + what you clicked) at
  https://github.com/crabbyfiles/crabbyfiles/issues or in Discord
  #support. Known gaps: Retina rendering is upscaled (text softer
  than native), no Metal (CPU rendering), no Finder context-menu /
  Quick Look extension, file watching polls instead of FSEvents.

## Install

1. Verify the download against `SHA256SUMS.txt` from the same
   GitHub release:

   ```sh
   shasum -a 256 crabbyfiles-macos-arm64.zip
   ```

   The hash must match the `crabbyfiles-macos-arm64.zip` line in
   `SHA256SUMS.txt`. If it does not, delete the zip and re-download
   from https://github.com/crabbyfiles/crabbyfiles/releases — do
   not run it.
2. Unzip and drag `CrabbyFiles.app` to `/Applications`.
3. First launch: **right-click (Control-click) the app → Open →
   Open** in the dialog. macOS remembers the exception after that.
   If macOS still blocks it (newer versions), go to
   System Settings → Privacy & Security, find the CrabbyFiles
   message, and choose **Open Anyway**.
4. Only if the checksum matched and the steps above still fail,
   you can clear the download quarantine flag yourself:

   ```sh
   xattr -dr com.apple.quarantine /Applications/CrabbyFiles.app
   ```

   Never do this for a file whose checksum you have not verified.

Settings/data live under `~/Library/Application Support/CrabbyFiles`.
To uninstall, delete the app; delete that folder too if you want
your settings gone. License: MIT (see `LICENSE` in this zip and
inside the app bundle).
