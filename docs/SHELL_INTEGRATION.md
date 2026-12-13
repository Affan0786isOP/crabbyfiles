# Shell integration

How Unify Explorer registers with the desktop shell, and how to
undo it. Everything is **per-user and opt-in**: nothing is
registered until you turn it on in **Settings → System** or run
`unify-explorer --register-shell`. Turning the toggles off (or
`--unregister-shell`) removes exactly what we added.

Headless commands:

```
unify-explorer --register-shell    # context menus + default file manager
unify-explorer --set-default       # default file manager only
unify-explorer --unregister-shell  # remove everything
unify-explorer --shell-status      # print current registration
unify-explorer <folder>            # open a folder (shell double-click)
unify-explorer --select <file>     # open parent, select the file
```

## Linux (implemented, tested)

Registration writes only under your home directory:

| Feature | What is written |
|---|---|
| App entry | `$XDG_DATA_HOME/applications/unify-explorer.desktop` (default `~/.local/share/...`) with `MimeType=inode/directory;x-scheme-handler/file;` and *New Window* / *Open Home Folder* desktop actions |
| Default file manager | `[Default Applications] inode/directory=unify-explorer.desktop` (and `x-scheme-handler/file`) in `$XDG_CONFIG_HOME/mimeapps.list` — the same file `xdg-mime default` edits. Other entries are preserved; removal only happens if the entry still points at us |
| Nautilus context menu | executable script `~/.local/share/nautilus/scripts/Open in Unify Explorer` (uses `NAUTILUS_SCRIPT_SELECTED_FILE_PATHS`) |
| Dolphin context menu | KIO service menu `~/.local/share/kio/servicemenus/unify-explorer.desktop` |
| Nemo context menu | action `~/.local/share/nemo/actions/unify-explorer.nemo_action` |

Generated files carry an `X-Unify-Generated` marker and are only
deleted on unregister if the marker is still present, so a
hand-edited or hand-installed file is never clobbered.
`update-desktop-database` is run best-effort after changes.

`packaging/linux/install.sh --context-menus` installs the same
context-menu entries statically (using `unify-explorer` from
`PATH`) without making anything the default.

Known limits: Thunar custom actions live in a shared `uca.xml`
we deliberately do not merge into; PCManFM/PCManFM-Qt have no
per-user context-menu mechanism we use yet. The default-handler
change affects apps that open folders via `xdg-open`/GIO; a
desktop environment with its own hard-coded file manager may
still prefer its own in some places.

## Windows (implemented, **not yet runtime-tested**)

The Windows code type-checks for `x86_64-pc-windows-gnu` and the
registry plan is unit-tested, but it has never run on a real
Windows machine (the dev VM has none). Treat it as beta until
verified on Windows 10/11 hardware.

All registration is per-user (`HKCU`), never `HKLM`:

- **Context menus** — `Software\Classes\Directory\shell\UnifyExplorer`,
  `Directory\Background\shell\UnifyExplorer` (`%V`),
  `Drive\shell\UnifyExplorer`, and `*\shell\UnifyExplorer`
  ("Show in Unify Explorer", `--select "%1"`), each with an
  `Icon` value and a `command` subkey.
- **Default file manager** — a `UnifyExplorer.Folder` ProgID,
  Default Programs capability registration
  (`Software\UnifyExplorer\Capabilities` +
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
  jpg/jpeg/png/gif/webp/bmp, pointing at `unify_shell.dll`
  beside the exe. **That DLL does not ship yet**: Explorer
  thumbnail/preview handlers are in-proc COM servers and cannot
  live in the main executable. `crates/platform/src/windows_com.rs`
  contains the hand-declared COM skeleton (IThumbnailProvider +
  IInitializeWithStream + class factory, `GetThumbnail` still
  `E_NOTIMPL`); shipping needs a small `cdylib` crate, real
  thumbnail rendering, and IID verification against the Windows
  SDK headers. Until then Explorer ignores the registration.
- **Known folders** — sidebar places resolve through
  `SHGetKnownFolderPath` (Profile/Desktop/Documents/Downloads/
  Pictures/Music/Videos), so folder redirection and OneDrive
  locations are honored.
- **Recycle Bin** — Delete moves items with `SHFileOperationW`
  (`FO_DELETE | FOF_ALLOWUNDO`, no confirmation UI), so items
  land in the real Recycle Bin and can be restored from there.
  They are not in Unify Explorer's own undo stack. Query/empty
  helpers (`SHQueryRecycleBinW` / `SHEmptyRecycleBinW`) exist in
  `platform::shell` but have no UI yet.
- **Open with default app** — `ShellExecuteW` instead of the old
  `cmd /C start` workaround.
- Association changes broadcast `SHCNE_ASSOCCHANGED` so Explorer
  refreshes without a restart.

The Inno Setup installer (`packaging/windows/unify-explorer.iss`)
still offers its own opt-in folder context-menu task; the
in-app Settings → System toggles cover the same ground and more,
and either can be undone independently.
