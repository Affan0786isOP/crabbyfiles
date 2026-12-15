# Plugins

CrabbyFiles plugins are WebAssembly modules with a TOML manifest.
They run in our own std-only Wasm interpreter (`crates/ui/src/wasm.rs`)
— no third-party runtime — inside a capability sandbox: a plugin can
only do what its manifest requests **and** the user grants, checked
both before a command runs and again at every host call.

## Installing

Plugins live in the config directory:

- Linux: `~/.config/crabbyfiles/plugins/`
- Windows: `%APPDATA%\CrabbyFiles\plugins\`
- Portable mode: `crabbyfiles-data/plugins/` beside the executable
- Override for development: `CRABBY_PLUGINS_DIR=/path`

Each plugin is either a folder containing `plugin.toml` plus its
`.wasm` entry, or a flat `<name>.toml` manifest beside the wasm file.
Plugins load at startup; run **Reload Plugins** from the command
palette (Ctrl+Shift+P) after installing one. Plugin commands appear
in the palette as `<Plugin Name>: <Command Title>`.

Plugins are **deny-by-default**: installing one grants nothing. On
first load (startup or Reload Plugins) CrabbyFiles shows a consent
prompt listing exactly the capabilities the manifest requests;
until you allow it the plugin has no capabilities and its `init`
does not run. Your decision is persisted in `grants.toml` in the
plugins directory (an empty list records a denial and is not
re-prompted). You can also edit that file by hand to restrict a
plugin to a subset of what it requests:

```toml
[grants]
hello-plugin = ["ui.notify"]
```

`fs.read` and `shell.open` are additionally path-scoped: the
canonical target must be the current folder, inside it, or a path
you selected for the command (or inside a selected folder).
Absolute paths elsewhere, and symlinks escaping that scope, are
denied. `shell.open` also refuses executable/script files
(`.exe`, `.sh`, `.desktop`, `.ps1`, …): opening those would run
code, which is not what the consent prompt promises.

## Manifest

```toml
[plugin]
id = "hello-plugin"          # lowercase, digits, - . _
name = "Hello Plugin"
version = "0.1.0"
author = "Example"
description = "What it does"
entry = "plugin.wasm"        # relative, must stay in the plugin folder
permissions = ["ui.notify", "clipboard.write", "fs.read"]

[command.copy-selected-path]
title = "Copy Selected Path"
shortcut = "ctrl+shift+m"    # shown in the palette
requires = ["clipboard.write"]  # subset of permissions
```

Capabilities: `fs.read`, `fs.write`, `clipboard.read`,
`clipboard.write`, `network`, `ui.notify`, `ui.dialog`, `shell.open`,
`settings`. Only some have host functions today (below); declaring
the rest reserves them but grants no access yet.

## Command exports

Each manifest command `foo-bar` is exported from the wasm module as
`command_foo_bar` (`-` and `.` become `_`), with signature
`() -> ()` or `() -> i32` (nonzero return = error status, shown in
the status bar). An optional `init` export `() -> ()` runs once at
load. Export your memory as `memory` to use string arguments.

## Host ABI

Imports come from module `crabby`. Strings are UTF-8 in plugin
memory. Status returns: `0` ok, `-1` permission denied, `-2`
invalid argument, `-3` not found / I/O error. Imports from any other
module, or unknown `crabby` functions, fail to load.

| Function | Capability | Notes |
|---|---|---|
| `log(ptr, len)` | — | Append to the plugin log |
| `notify(tptr, tlen, bptr, blen) -> i32` | `ui.notify` | Status-bar notification |
| `selected_count() -> i32` | — | Files the command was invoked on |
| `selected_path_len(i) -> i32` | — | Byte length, or `-2` |
| `selected_path(i, ptr, cap) -> i32` | — | Bytes needed; writes up to `cap` |
| `current_dir_len() -> i32` | — | |
| `current_dir(ptr, cap) -> i32` | — | Bytes needed |
| `read_dir(ptr, len) -> i32` | `fs.read` | Entry count; relative = current folder |
| `dir_entry_len(i) -> i32` | — | After `read_dir` |
| `dir_entry(i, ptr, cap) -> i32` | — | Name; folders end with `/` |
| `set_clipboard(ptr, len) -> i32` | `clipboard.write` | |
| `open_path(ptr, len) -> i32` | `shell.open` | Folder navigates, file opens |
| `refresh() -> i32` | — | Reload the listing |

## Sandbox limits

- Fuel: 50M instructions per command invocation (bulk memory ops
  charge per byte); infinite loops trap instead of hanging the app.
- Memory: 64 MiB maximum; tables: 1M elements; call depth: 256.
- Wasm file: 16 MiB maximum. Entry path cannot escape the plugin
  folder.
- Supported Wasm: MVP plus sign-extension, multi-value, bulk
  memory, saturating truncation. No threads, SIMD, GC, exceptions,
  or component model. Operand types are checked at runtime, so
  ill-typed modules trap rather than being rejected at load.

## Example

`examples/hello-plugin/` is a complete plugin (copy selected path,
count folder entries) with build instructions. Any language that
targets `wasm32-unknown-unknown` works; there is no SDK dependency —
the ABI is the imports table above.
