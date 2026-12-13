# Hello Plugin (example)

A minimal CrabbyFiles plugin in Rust, compiled to WebAssembly and
run in the built-in sandbox. See `docs/PLUGINS.md` for the full ABI.

## Build

```sh
rustup target add wasm32-unknown-unknown
rustc --target wasm32-unknown-unknown -O --crate-type cdylib \
    -C panic=abort src/lib.rs -o plugin.wasm
```

## Install

Copy this folder (with the built `plugin.wasm`) into the plugins
directory:

- Linux: `~/.config/crabbyfiles/plugins/hello-plugin/`
- Windows: `%APPDATA%\CrabbyFiles\plugins\hello-plugin\`
- Portable mode: `crabbyfiles-data/plugins/hello-plugin/`

Then open the command palette (Ctrl+Shift+P), run **Reload Plugins**,
and the plugin's commands appear in the palette as
"Hello Plugin: …".
