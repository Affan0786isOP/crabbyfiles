# Shell integration

How CrabbyFiles registers with the desktop shell, and how to
undo it. Everything is **per-user and opt-in**: nothing is
registered until you turn it on in **Settings → System** or run
`crabbyfiles --register-shell`. Turning the toggles off (or
`--unregister-shell`) removes exactly what we added.

Headless commands:

```
crabbyfiles --register-shell    # context menus + default file manager
crabbyfiles --set-default       # default file manager only
crabbyfiles --unregister-shell  # remove everything
crabbyfiles --shell-status      # print current registration
crabbyfiles <folder>            # open a folder (shell double-click)
crabbyfiles --select <file>     # open parent, select the file
crabbyfiles --new-window        # force a separate instance/window
```

## Single instance

Launching CrabbyFiles again while it is already running does
not start a second process (with a second indexer and working
set): the new launch forwards its folders/`--select` target to
the running instance, which opens them as new tabs and raises
its window, and the new process exits. A bare relaunch just
focuses the existing window.

The guard is scoped by settings location, so an installed
copy, each portable copy, and each `CRABBY_SETTINGS_FILE`
profile run independently. `--new-window` (the launcher
*New Window* action) or `CRABBY_ALLOW_MULTIPLE=1` forces a
separate instance; `--help`/`--version` and the registration
commands above always run standalone. Mechanism: named mutex
+ named pipe on Windows, `flock` lockfile + Unix socket in
the runtime dir on Linux/macOS. If the guard cannot be set
up, the app simply runs without it.

## Linux (implemented, tested)

Registration writes only under your home directory:

| Feature | What is written |
|---|---|
| App entry | `$XDG_DATA_HOME/applications/crabbyfiles.desktop` (default `~/.local/share/...`) with `MimeType=inode/directory;x-scheme-handler/file;` and *New Window* / *Open Home Folder* desktop actions |
| Default file manager | `[Default Applications] inode/directory=crabbyfiles.desktop` (and `x-scheme-handler/file`) in `$XDG_CONFIG_HOME/mimeapps.list` — the same file `xdg-mime default` edits. Other entries are preserved; removal only happens if the entry still points at us |
| Nautilus context menu | executable script `~/.local/share/nautilus/scripts/Open in CrabbyFiles` (uses `NAUTILUS_SCRIPT_SELECTED_FILE_PATHS`) |
| Dolphin context menu | KIO service menu `~/.local/share/kio/servicemenus/crabbyfiles.desktop` |
| Nemo context menu | action `~/.local/share/nemo/actions/crabbyfiles.nemo_action` |

Generated files carry an `X-CrabbyFiles-Generated` marker and are only
deleted on unregister if the marker is still present, so a
hand-edited or hand-installed file is never clobbered.
`update-desktop-database` is run best-effort after changes.

`packaging/linux/install.sh --context-menus` installs the same
context-menu entries statically (using `crabbyfiles` from
`PATH`) without making anything the default.

Known limits: Thunar custom actions live in a shared `uca.xml`
we deliberately do not merge into; PCManFM/PCManFM-Qt have no
per-user context-menu mechanism we use yet. The default-handler
change affects apps that open folders via `xdg-open`/GIO; a
desktop environment with its own hard-coded file manager may
still prefer its own in some places.

## Windows (implemented; app verified on real hardware, handlers pending)

The app itself runs on real Windows 11 hardware (views, preview,
Quick Look, context menus, GPU compositing verified), and CI
proves double-click open, single-instance forwarding, window
title, and a flat ~33 MB working set. The thumbnail/preview COM
handlers below are implemented and unit-tested off Windows but
have not yet run inside real Explorer; treat those as beta until
verified on Windows 10/11 hardware.

All registration is per-user (`HKCU`), never `HKLM`:

- **Context menus** — `Software\Classes\Directory\shell\CrabbyFiles`,
  `Directory\Background\shell\CrabbyFiles` (`%V`),
  `Drive\shell\CrabbyFiles`, and `*\shell\CrabbyFiles`
  ("Show in CrabbyFiles", `--select "%1"`), each with an
  `Icon` value and a `command` subkey.
- **Default file manager** — a `CrabbyFiles.Folder` ProgID,
  Default Programs capability registration
  (`Software\CrabbyFiles\Capabilities` +
  `Software\RegisteredApplications`), and a per-user override of
  the `Directory\shell\open\command` / `Drive\shell\open\command`
  verbs. Windows protects the *default app* `UserChoice` hash
  against programmatic changes; the per-user verb override is
  the mechanism alternative file managers use, and deleting the
  keys restores Windows Explorer exactly. If the app is ever
  broken, `--unregister-shell` (or deleting those two `command`
  keys) is the escape hatch.
- **Thumbnail + preview handlers** — CLSID registration and
  `SystemFileAssociations\<ext>\ShellEx\...` entries for
  jpg/jpeg/png/gif/webp/bmp/pdf, pointing at `crabby_shell.dll`
  beside the exe. The DLL **ships** (installer and portable zip
  both include it; keep it beside `crabbyfiles.exe`): Explorer
  handlers are in-proc COM servers and cannot live in the main
  executable, so `crates/shell-dll` (`crabby-shell-dll` cdylib)
  re-exports `DllGetClassObject` / `DllCanUnloadNow` /
  `DllRegisterServer` / `DllUnregisterServer` from
  `crates/platform/src/windows_com.rs` and wires in the
  `render` image decoder. `GetThumbnail` is implemented: it
  reads the `IStream` Explorer hands over (32 MiB cap), decodes
  PNG/JPEG/GIF/WebP/BMP (and PDF first page) with our own
  codecs, scales to fit the requested size, and returns a 32bpp
  top-down `HBITMAP` (premultiplied BGRA, `WTSAT_ARGB`);
  undecodable files return `E_FAIL` so Explorer falls back to
  its own handler. The **preview handler is implemented**:
  `IPreviewHandler` + `IInitializeWithStream` +
  `IInitializeWithFile` + `IObjectWithSite` + `IOleWindow` +
  `IPreviewHandlerVisuals`, decoding with the same codecs
  (32 MiB cap, decode size clamped to the pane) and painting
  aspect-fitted into a child window of the preview pane,
  composited over the host background color; undecodable files
  return `E_FAIL` from `DoPreview` for Explorer's own fallback.
  If
  `crabby_shell.dll` is missing beside the exe, the Settings
  thumbnail toggle is hidden (already-registered handlers can
  still be turned off) and Explorer ignores the registration.
  Registration can also be done directly, per-user, with
  `regsvr32 crabby_shell.dll` / `regsvr32 /u crabby_shell.dll`.
  Caveats: the handlers have still never run inside real
  Explorer on Windows — IIDs
  should be verified against the SDK headers
  (`thumbcache.h`, `shobjidl_core.h`) on a Windows box, and
  because release builds use `panic=abort`, a decoder panic on
  a malformed image would take Explorer down with it (the
  decoders are `Result`-based and size-capped, but the DLL is
  in-proc by design).
- **Known folders** — sidebar places resolve through
  `SHGetKnownFolderPath` (Profile/Desktop/Documents/Downloads/
  Pictures/Music/Videos), so folder redirection and OneDrive
  locations are honored.
- **Recycle Bin** — Delete moves items with `SHFileOperationW`
  (`FO_DELETE | FOF_ALLOWUNDO`, no confirmation UI), so items
  land in the real Recycle Bin and can be restored from there.
  They are not in CrabbyFiles's own undo stack. Query/empty
  helpers (`SHQueryRecycleBinW` / `SHEmptyRecycleBinW`) exist in
  `platform::shell` but have no UI yet.
- **Open with default app** — `ShellExecuteW` instead of the old
  `cmd /C start` workaround.
- Association changes broadcast `SHCNE_ASSOCCHANGED` so Explorer
  refreshes without a restart.

The Inno Setup installer (`packaging/windows/crabbyfiles.iss`)
still offers its own opt-in folder context-menu task; the
in-app Settings → System toggles cover the same ground and more,
and either can be undone independently.
