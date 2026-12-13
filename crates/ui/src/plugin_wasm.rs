//! Wasm plugin runtime: loads `.wasm` plugins with TOML manifests,
//! runs their commands in the [`crate::wasm`] sandbox, and exposes a
//! small host ABI under the import module `crabby`.
//!
//! Host ABI (all strings are UTF-8 in the plugin's exported memory;
//! status returns are `0` on success, negative on failure:
//! `-1` permission denied, `-2` invalid argument, `-3` not found /
//! I/O error):
//!
//! - `log(ptr, len)` — append to the plugin log. No capability.
//! - `notify(title_ptr, title_len, body_ptr, body_len) -> i32`
//!   requires `ui.notify`.
//! - `selected_count() -> i32`, `selected_path_len(i) -> i32`,
//!   `selected_path(i, ptr, cap) -> i32` (bytes needed) — the files
//!   the command was invoked on. No capability: the user selected
//!   them for this command.
//! - `current_dir_len() -> i32`, `current_dir(ptr, cap) -> i32`.
//! - `read_dir(ptr, len) -> i32` (entry count) requires `fs.read`;
//!   then `dir_entry_len(i) -> i32`, `dir_entry(i, ptr, cap) -> i32`
//!   (names, folders suffixed with `/`). Relative paths resolve
//!   against the current folder.
//! - `set_clipboard(ptr, len) -> i32` requires `clipboard.write`.
//! - `open_path(ptr, len) -> i32` requires `shell.open`.
//! - `refresh() -> i32` — ask the app to reload the listing.
//!
//! Capability checks run at call time against the user grant (which
//! is already intersected with the manifest's requested permissions),
//! so a plugin that imports a host function it was not granted gets
//! `-1`, not access. Imports outside `crabby` fail instantiation.
//!
//! Commands are exported as `command_<id>` with `-`/`.` in the id
//! mapped to `_`, signature `() -> ()` or `() -> i32` (nonzero is an
//! error status). An optional `init` export `() -> ()` runs once at
//! load. The plugin must export its memory as `memory` if it uses
//! string arguments.
//!
//! Discovery: `<config>/plugins/<name>/plugin.toml` (+ entry wasm),
//! or flat `<config>/plugins/<name>.toml`. Installing a plugin is the
//! consent step: by default it is granted the permissions its
//! manifest requests. A `grants.toml` in the plugins directory
//! overrides that per plugin:
//!
//! ```toml
//! [grants]
//! copy-path-plus = ["clipboard.write"]
//! ```
//!
//! With a grants file present, unlisted plugins get no capabilities.

use crate::plugin::{
    Capability, PermissionSet, PluginAction, PluginError, PluginManifest, PluginOutcome,
    PluginRuntime, Result as PluginResult,
};
use crate::wasm::{Caller, FuncType, Import, Instance, Limits, Module, ValType, Value, WasmError};
use foundation::Config;
use std::cell::RefCell;
use std::path::{Component, Path, PathBuf};
use std::rc::Rc;

pub const HOST_MODULE: &str = "crabby";
const MAX_WASM_BYTES: u64 = 16 * 1024 * 1024;
const MAX_STRING: u32 = 1024 * 1024;

const STATUS_OK: i32 = 0;
const STATUS_DENIED: i32 = -1;
const STATUS_INVALID: i32 = -2;
const STATUS_NOT_FOUND: i32 = -3;

#[derive(Default)]
struct HostState {
    granted: PermissionSet,
    selection: Vec<String>,
    current_dir: String,
    logs: Vec<String>,
    actions: Vec<PluginAction>,
    dir_entries: Vec<String>,
}

impl HostState {
    fn allows(&self, cap: Capability) -> bool {
        self.granted.allows(cap)
    }
}

/// Result of running one plugin command.
#[derive(Clone, Debug, Default)]
pub struct PluginRun {
    pub outcome: PluginOutcome,
    /// Effects for the app to perform (notify/clipboard/open/refresh),
    /// in call order. Already capability-checked.
    pub actions: Vec<PluginAction>,
    pub logs: Vec<String>,
}

pub struct WasmPlugin {
    runtime: PluginRuntime,
    instance: Instance,
    state: Rc<RefCell<HostState>>,
    source_dir: PathBuf,
}

fn i32s(n: usize) -> FuncType {
    FuncType::new(vec![ValType::I32; n], vec![ValType::I32])
}

fn arg_i32(args: &[Value], i: usize) -> i32 {
    args.get(i).and_then(|v| v.as_i32().ok()).unwrap_or(0)
}

/// Read a (ptr, len) string argument; `None` on bad bounds/UTF-8 or
/// oversize.
fn read_arg(caller: &Caller, args: &[Value], at: usize) -> Option<String> {
    let ptr = arg_i32(args, at) as u32;
    let len = arg_i32(args, at + 1) as u32;
    if len > MAX_STRING {
        return None;
    }
    caller.read_string(ptr, len).ok()
}

/// Write `text` into plugin memory at (ptr, cap); returns bytes
/// needed (which may exceed cap, in which case nothing is written
/// beyond cap and the plugin should retry with a bigger buffer).
fn write_arg(caller: &mut Caller, args: &[Value], at: usize, text: &str) -> i32 {
    let ptr = arg_i32(args, at) as u32;
    let cap = arg_i32(args, at + 1).max(0) as usize;
    let bytes = text.as_bytes();
    let n = bytes.len().min(cap);
    if caller.write(ptr, &bytes[..n]).is_err() {
        return STATUS_INVALID;
    }
    bytes.len() as i32
}

fn host_imports(state: &Rc<RefCell<HostState>>) -> Vec<Import> {
    let mut imports = Vec::new();
    let mut add =
        |name: &str,
         ty: FuncType,
         f: Box<dyn FnMut(&mut Caller, &[Value]) -> crate::wasm::Result<Vec<Value>>>| {
            imports.push(Import {
                module: HOST_MODULE.to_string(),
                name: name.to_string(),
                kind: crate::wasm::ImportKind::Func(ty, f),
            });
        };
    {
        let st = state.clone();
        add(
            "log",
            FuncType::new(vec![ValType::I32, ValType::I32], vec![]),
            Box::new(move |caller, args| {
                if let Some(msg) = read_arg(caller, args, 0) {
                    let mut s = st.borrow_mut();
                    if s.logs.len() < 1000 {
                        s.logs.push(msg);
                    }
                }
                Ok(vec![])
            }),
        );
    }
    {
        let st = state.clone();
        add(
            "notify",
            i32s(4),
            Box::new(move |caller, args| {
                let mut s = st.borrow_mut();
                if !s.allows(Capability::UiNotify) {
                    return Ok(vec![Value::I32(STATUS_DENIED)]);
                }
                let (Some(title), Some(body)) =
                    (read_arg(caller, args, 0), read_arg(caller, args, 2))
                else {
                    return Ok(vec![Value::I32(STATUS_INVALID)]);
                };
                s.actions.push(PluginAction::Notify { title, body });
                Ok(vec![Value::I32(STATUS_OK)])
            }),
        );
    }
    {
        let st = state.clone();
        add(
            "selected_count",
            FuncType::new(vec![], vec![ValType::I32]),
            Box::new(move |_caller, _args| {
                Ok(vec![Value::I32(st.borrow().selection.len() as i32)])
            }),
        );
    }
    {
        let st = state.clone();
        add(
            "selected_path_len",
            i32s(1),
            Box::new(move |_caller, args| {
                let s = st.borrow();
                let idx = arg_i32(args, 0);
                let len = usize::try_from(idx)
                    .ok()
                    .and_then(|i| s.selection.get(i))
                    .map_or(STATUS_INVALID, |p| p.len() as i32);
                Ok(vec![Value::I32(len)])
            }),
        );
    }
    {
        let st = state.clone();
        add(
            "selected_path",
            i32s(3),
            Box::new(move |caller, args| {
                let idx = arg_i32(args, 0);
                let text = {
                    let s = st.borrow();
                    usize::try_from(idx)
                        .ok()
                        .and_then(|i| s.selection.get(i).cloned())
                };
                match text {
                    Some(text) => Ok(vec![Value::I32(write_arg(caller, args, 1, &text))]),
                    None => Ok(vec![Value::I32(STATUS_INVALID)]),
                }
            }),
        );
    }
    {
        let st = state.clone();
        add(
            "current_dir_len",
            FuncType::new(vec![], vec![ValType::I32]),
            Box::new(move |_caller, _args| {
                Ok(vec![Value::I32(st.borrow().current_dir.len() as i32)])
            }),
        );
    }
    {
        let st = state.clone();
        add(
            "current_dir",
            i32s(2),
            Box::new(move |caller, args| {
                let text = st.borrow().current_dir.clone();
                Ok(vec![Value::I32(write_arg(caller, args, 0, &text))])
            }),
        );
    }
    {
        let st = state.clone();
        add(
            "read_dir",
            i32s(2),
            Box::new(move |caller, args| {
                let mut s = st.borrow_mut();
                if !s.allows(Capability::FsRead) {
                    return Ok(vec![Value::I32(STATUS_DENIED)]);
                }
                let Some(path) = read_arg(caller, args, 0) else {
                    return Ok(vec![Value::I32(STATUS_INVALID)]);
                };
                let full = if Path::new(&path).is_absolute() {
                    PathBuf::from(&path)
                } else {
                    PathBuf::from(&s.current_dir).join(&path)
                };
                match std::fs::read_dir(&full) {
                    Ok(entries) => {
                        let mut names: Vec<String> = entries
                            .flatten()
                            .map(|e| {
                                let mut name = e.file_name().to_string_lossy().into_owned();
                                if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                                    name.push('/');
                                }
                                name
                            })
                            .collect();
                        names.sort();
                        names.truncate(100_000);
                        let count = names.len() as i32;
                        s.dir_entries = names;
                        Ok(vec![Value::I32(count)])
                    }
                    Err(_) => Ok(vec![Value::I32(STATUS_NOT_FOUND)]),
                }
            }),
        );
    }
    {
        let st = state.clone();
        add(
            "dir_entry_len",
            i32s(1),
            Box::new(move |_caller, args| {
                let s = st.borrow();
                let idx = arg_i32(args, 0);
                let len = usize::try_from(idx)
                    .ok()
                    .and_then(|i| s.dir_entries.get(i))
                    .map_or(STATUS_INVALID, |p| p.len() as i32);
                Ok(vec![Value::I32(len)])
            }),
        );
    }
    {
        let st = state.clone();
        add(
            "dir_entry",
            i32s(3),
            Box::new(move |caller, args| {
                let idx = arg_i32(args, 0);
                let text = {
                    let s = st.borrow();
                    usize::try_from(idx)
                        .ok()
                        .and_then(|i| s.dir_entries.get(i).cloned())
                };
                match text {
                    Some(text) => Ok(vec![Value::I32(write_arg(caller, args, 1, &text))]),
                    None => Ok(vec![Value::I32(STATUS_INVALID)]),
                }
            }),
        );
    }
    {
        let st = state.clone();
        add(
            "set_clipboard",
            i32s(2),
            Box::new(move |caller, args| {
                let mut s = st.borrow_mut();
                if !s.allows(Capability::ClipboardWrite) {
                    return Ok(vec![Value::I32(STATUS_DENIED)]);
                }
                let Some(text) = read_arg(caller, args, 0) else {
                    return Ok(vec![Value::I32(STATUS_INVALID)]);
                };
                s.actions.push(PluginAction::SetClipboard { text });
                Ok(vec![Value::I32(STATUS_OK)])
            }),
        );
    }
    {
        let st = state.clone();
        add(
            "open_path",
            i32s(2),
            Box::new(move |caller, args| {
                let mut s = st.borrow_mut();
                if !s.allows(Capability::ShellOpen) {
                    return Ok(vec![Value::I32(STATUS_DENIED)]);
                }
                let Some(path) = read_arg(caller, args, 0) else {
                    return Ok(vec![Value::I32(STATUS_INVALID)]);
                };
                s.actions.push(PluginAction::OpenPath { path });
                Ok(vec![Value::I32(STATUS_OK)])
            }),
        );
    }
    {
        let st = state.clone();
        add(
            "refresh",
            FuncType::new(vec![], vec![ValType::I32]),
            Box::new(move |_caller, _args| {
                st.borrow_mut().actions.push(PluginAction::RefreshListing);
                Ok(vec![Value::I32(STATUS_OK)])
            }),
        );
    }
    imports
}

impl WasmPlugin {
    /// Instantiate a plugin from its manifest and wasm bytes. The
    /// grant is intersected with the manifest's requested
    /// permissions. Runs the optional `init` export.
    pub fn load(
        manifest: PluginManifest,
        wasm_bytes: &[u8],
        granted: PermissionSet,
        source_dir: PathBuf,
    ) -> PluginResult<WasmPlugin> {
        let runtime = PluginRuntime::new(manifest, granted);
        let state = Rc::new(RefCell::new(HostState {
            granted: runtime.granted().clone(),
            ..HostState::default()
        }));
        let module =
            Rc::new(Module::parse(wasm_bytes).map_err(|e| PluginError::Host(e.to_string()))?);
        let mut instance = Instance::instantiate(module, host_imports(&state), Limits::default())
            .map_err(|e| PluginError::Host(e.to_string()))?;
        if instance.module().exported_func_type("init").is_some() {
            instance
                .call_export("init", &[])
                .map_err(|e| PluginError::Host(format!("init failed: {e}")))?;
        }
        Ok(WasmPlugin {
            runtime,
            instance,
            state,
            source_dir,
        })
    }

    pub fn manifest(&self) -> &PluginManifest {
        self.runtime.manifest()
    }

    pub fn granted(&self) -> &PermissionSet {
        self.runtime.granted()
    }

    pub fn source_dir(&self) -> &Path {
        &self.source_dir
    }

    /// Export name for a command id (`command_<id>`, `-`/`.` -> `_`).
    pub fn command_export(command_id: &str) -> String {
        let sanitized: String = command_id
            .chars()
            .map(|c| if c == '-' || c == '.' { '_' } else { c })
            .collect();
        format!("command_{sanitized}")
    }

    /// Run a command in the sandbox. Capability requirements are
    /// checked before any plugin code runs; host calls re-check the
    /// grant at call time.
    pub fn invoke(
        &mut self,
        command_id: &str,
        selection: Vec<String>,
        current_dir: &str,
    ) -> PluginResult<PluginRun> {
        self.runtime.check_command(command_id, selection.clone())?;
        {
            let mut s = self.state.borrow_mut();
            s.selection = selection;
            s.current_dir = current_dir.to_string();
            s.logs.clear();
            s.actions.clear();
            s.dir_entries.clear();
        }
        let export = Self::command_export(command_id);
        let ty = self
            .instance
            .module()
            .exported_func_type(&export)
            .cloned()
            .ok_or_else(|| {
                PluginError::Host(format!(
                    "plugin {} does not export {export}",
                    self.manifest().id
                ))
            })?;
        if !ty.params.is_empty() || !(ty.results.is_empty() || ty.results == [ValType::I32]) {
            return Err(PluginError::Host(format!(
                "{export} must be () -> () or () -> i32"
            )));
        }
        let result = self.instance.call_export(&export, &[]);
        let (logs, actions) = {
            let mut s = self.state.borrow_mut();
            (std::mem::take(&mut s.logs), std::mem::take(&mut s.actions))
        };
        let values = result.map_err(|e| match e {
            WasmError::Trap(m) => PluginError::Host(format!("plugin trapped: {m}")),
            other => PluginError::Host(other.to_string()),
        })?;
        if let Some(Value::I32(status)) = values.first() {
            if *status != 0 {
                return Err(PluginError::Host(format!(
                    "command {command_id} returned status {status}"
                )));
            }
        }
        let message = actions.iter().find_map(|a| match a {
            PluginAction::Notify { title, body } => Some(if body.is_empty() {
                title.clone()
            } else {
                format!("{title}: {body}")
            }),
            _ => None,
        });
        Ok(PluginRun {
            outcome: PluginOutcome {
                message,
                clipboard_text: None,
            },
            actions,
            logs,
        })
    }
}

/// Outcome of scanning a plugins directory.
#[derive(Default)]
pub struct PluginLoadReport {
    pub plugins: Vec<WasmPlugin>,
    pub errors: Vec<String>,
}

fn load_grants(dir: &Path) -> Option<std::collections::HashMap<String, PermissionSet>> {
    let text = std::fs::read_to_string(dir.join("grants.toml")).ok()?;
    let config = Config::parse(&text).ok()?;
    let mut grants = std::collections::HashMap::new();
    if let Some(table) = config.get("grants").and_then(|v| v.as_table()) {
        for (id, value) in table {
            let mut caps = Vec::new();
            if let Some(items) = value.as_array() {
                for item in items {
                    if let Some(cap) = item.as_str().and_then(Capability::parse) {
                        caps.push(cap);
                    }
                }
            }
            grants.insert(id.clone(), PermissionSet::from_caps(caps));
        }
    }
    Some(grants)
}

fn load_one(
    manifest_path: &Path,
    grants: &Option<std::collections::HashMap<String, PermissionSet>>,
) -> PluginResult<WasmPlugin> {
    let text = std::fs::read_to_string(manifest_path)
        .map_err(|e| PluginError::Host(format!("{}: {e}", manifest_path.display())))?;
    let manifest = PluginManifest::parse(&text)?;
    let dir = manifest_path
        .parent()
        .unwrap_or(Path::new("."))
        .to_path_buf();
    let entry = manifest
        .entry
        .clone()
        .unwrap_or_else(|| "plugin.wasm".into());
    let entry_path = Path::new(&entry);
    // The entry must stay inside the plugin directory.
    if entry_path.is_absolute()
        || entry_path.components().any(|c| {
            matches!(
                c,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
    {
        return Err(PluginError::InvalidManifest(format!(
            "entry path escapes plugin directory: {entry}"
        )));
    }
    let wasm_path = dir.join(entry_path);
    let meta = std::fs::metadata(&wasm_path)
        .map_err(|e| PluginError::Host(format!("{}: {e}", wasm_path.display())))?;
    if meta.len() > MAX_WASM_BYTES {
        return Err(PluginError::Host(format!(
            "{}: wasm file too large",
            wasm_path.display()
        )));
    }
    let bytes = std::fs::read(&wasm_path)
        .map_err(|e| PluginError::Host(format!("{}: {e}", wasm_path.display())))?;
    let granted = match grants {
        Some(grants) => grants.get(&manifest.id).cloned().unwrap_or_default(),
        None => manifest.permissions.clone(),
    };
    WasmPlugin::load(manifest, &bytes, granted, dir)
}

/// Scan a plugins directory: `<dir>/<name>/plugin.toml` subfolders
/// and flat `<dir>/<name>.toml` manifests. Missing directory is an
/// empty report, not an error.
pub fn discover_plugins(dir: &Path) -> PluginLoadReport {
    let mut report = PluginLoadReport::default();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return report;
    };
    let grants = load_grants(dir);
    let mut manifests: Vec<PathBuf> = Vec::new();
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        if path.is_dir() {
            let manifest = path.join("plugin.toml");
            if manifest.is_file() {
                manifests.push(manifest);
            }
        } else if path.extension().is_some_and(|e| e == "toml")
            && path.file_name().is_some_and(|n| n != "grants.toml")
        {
            manifests.push(path);
        }
    }
    let mut seen: Vec<String> = Vec::new();
    for manifest_path in manifests {
        match load_one(&manifest_path, &grants) {
            Ok(plugin) => {
                let id = plugin.manifest().id.clone();
                if seen.contains(&id) {
                    report
                        .errors
                        .push(format!("duplicate plugin id skipped: {id}"));
                } else {
                    seen.push(id);
                    report.plugins.push(plugin);
                }
            }
            Err(e) => report
                .errors
                .push(format!("{}: {e}", manifest_path.display())),
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wasm::testkit::*;

    fn const_i32(v: i32) -> Vec<u8> {
        let mut out = vec![0x41];
        out.extend(leb_i(v as i64));
        out
    }

    /// Hand-assembled plugin: imports the host ABI, exports
    /// command_hello / command_peek / command_escape / command_crash.
    fn test_plugin_wasm() -> Vec<u8> {
        // types: 0:(i32,i32)->() 1:(i32,i32,i32,i32)->i32 2:()->i32
        //        3:(i32,i32,i32)->i32 4:(i32,i32)->i32
        let types = section(
            1,
            &vec_of(&[
                func_type(&[I32, I32], &[]),
                func_type(&[I32, I32, I32, I32], &[I32]),
                func_type(&[], &[I32]),
                func_type(&[I32, I32, I32], &[I32]),
                func_type(&[I32, I32], &[I32]),
            ]),
        );
        let import = |name_str: &str, ty: u8| {
            let mut out = name("crabby");
            out.extend(name(name_str));
            out.extend([0, ty]);
            out
        };
        let imports = section(
            2,
            &vec_of(&[
                import("log", 0),            // 0
                import("notify", 1),         // 1
                import("selected_count", 2), // 2
                import("selected_path", 3),  // 3
                import("read_dir", 4),       // 4
                import("set_clipboard", 4),  // 5
            ]),
        );
        let funcs = section(3, &vec_of(&[vec![2], vec![2], vec![2], vec![2]]));
        let mem = section(5, &vec_of(&[vec![0, 1]]));
        let exports = section(
            7,
            &vec_of(&[
                export("memory", 2, 0),
                export("command_hello", 0, 6),
                export("command_peek", 0, 7),
                export("command_escape", 0, 8),
                export("command_crash", 0, 9),
            ]),
        );
        let mut hello = Vec::new();
        hello.extend(const_i32(0));
        hello.extend(const_i32(17));
        hello.extend([0x10, 0]); // log("hello from plugin")
        hello.extend(const_i32(32));
        hello.extend(const_i32(5));
        hello.extend(const_i32(48));
        hello.extend(const_i32(4));
        hello.extend([0x10, 1, 0x1a]); // notify("Title", "Body"); drop
        hello.extend([0x10, 2]); // selected_count
        hello.extend([0x04, 0x40]); // if
        hello.extend(const_i32(0));
        hello.extend(const_i32(200));
        hello.extend(const_i32(100));
        hello.extend([0x10, 3, 0x21, 0]); // len = selected_path(0, 200, 100)
        hello.extend(const_i32(200));
        hello.extend([0x20, 0, 0x10, 5, 0x1a]); // set_clipboard(200, len); drop
        hello.extend([0x0b]); // end if
        hello.extend(const_i32(0));
        hello.push(0x0b);
        let hello = code(&[(1, I32)], &hello);

        // peek: status = read_dir(".", 1); return status if negative
        let mut peek = Vec::new();
        peek.extend(const_i32(64));
        peek.extend(const_i32(1));
        peek.extend([0x10, 4, 0x21, 0]);
        peek.extend([0x20, 0]);
        peek.extend(const_i32(0));
        peek.extend([0x48, 0x04, 0x7f, 0x20, 0, 0x05]);
        peek.extend(const_i32(0));
        peek.extend([0x0b, 0x0b]);
        let peek = code(&[(1, I32)], &peek);

        // escape: set_clipboard("secret") without declaring the
        // command requirement; call-time check must deny it.
        let mut escape = Vec::new();
        escape.extend(const_i32(80));
        escape.extend(const_i32(6));
        escape.extend([0x10, 5, 0x21, 0]);
        escape.extend([0x20, 0]);
        escape.extend(const_i32(0));
        escape.extend([0x48, 0x04, 0x7f, 0x20, 0, 0x05]);
        escape.extend(const_i32(0));
        escape.extend([0x0b, 0x0b]);
        let escape = code(&[(1, I32)], &escape);

        let mut crash = const_i32(1_000_000);
        crash.extend([0x2d, 0, 0, 0x1a]); // i32.load8_u; drop
        crash.extend(const_i32(0));
        crash.push(0x0b);
        let crash = code(&[], &crash);

        let codes = section(10, &vec_of(&[hello, peek, escape, crash]));
        let data = |offset: i32, bytes: &[u8]| {
            let mut out = vec![0];
            out.extend(const_i32(offset));
            out.push(0x0b);
            out.extend(leb_u(bytes.len() as u64));
            out.extend_from_slice(bytes);
            out
        };
        let datas = section(
            11,
            &vec_of(&[
                data(0, b"hello from plugin"),
                data(32, b"Title"),
                data(48, b"Body"),
                data(64, b"."),
                data(80, b"secret"),
            ]),
        );
        module(&[types, imports, funcs, mem, exports, codes, datas])
    }

    const MANIFEST: &str = r#"
[plugin]
id = "test-plugin"
name = "Test Plugin"
version = "0.1.0"
entry = "plugin.wasm"
permissions = ["ui.notify", "clipboard.write", "fs.read"]

[command.hello]
title = "Hello"
requires = ["ui.notify", "clipboard.write"]

[command.peek]
title = "Peek"
requires = ["fs.read"]

[command.escape]
title = "Escape"

[command.crash]
title = "Crash"
"#;

    fn load(granted: PermissionSet) -> WasmPlugin {
        let manifest = PluginManifest::parse(MANIFEST).unwrap();
        WasmPlugin::load(manifest, &test_plugin_wasm(), granted, PathBuf::from(".")).unwrap()
    }

    #[test]
    fn command_runs_with_host_calls() {
        let mut plugin = load(PermissionSet::from_caps([
            Capability::UiNotify,
            Capability::ClipboardWrite,
            Capability::FsRead,
        ]));
        let dir = std::env::temp_dir();
        let run = plugin
            .invoke(
                "hello",
                vec!["/tmp/a.txt".to_string()],
                &dir.display().to_string(),
            )
            .unwrap();
        assert_eq!(run.logs, vec!["hello from plugin".to_string()]);
        assert_eq!(run.outcome.message.as_deref(), Some("Title: Body"));
        assert!(run.actions.contains(&PluginAction::Notify {
            title: "Title".into(),
            body: "Body".into(),
        }));
        // Selected path round-tripped through plugin memory into the
        // clipboard action.
        assert!(run.actions.contains(&PluginAction::SetClipboard {
            text: "/tmp/a.txt".into(),
        }));
        // read_dir granted: peek succeeds.
        plugin
            .invoke("peek", vec![], &dir.display().to_string())
            .unwrap();
    }

    #[test]
    fn sandbox_denies_ungranted_capabilities() {
        // Only notifications granted.
        let mut plugin = load(PermissionSet::from_caps([Capability::UiNotify]));
        // hello requires clipboard.write: blocked before running.
        let err = plugin.invoke("hello", vec![], "/tmp");
        assert!(
            matches!(err, Err(PluginError::PermissionDenied { .. })),
            "{err:?}"
        );
        // peek requires fs.read: blocked before running.
        let err = plugin.invoke("peek", vec![], "/tmp");
        assert!(
            matches!(err, Err(PluginError::PermissionDenied { .. })),
            "{err:?}"
        );
        // escape declares no requirement but calls set_clipboard:
        // the call-time check denies it (status -1 surfaces as error).
        let err = plugin.invoke("escape", vec![], "/tmp");
        assert!(
            matches!(&err, Err(PluginError::Host(m)) if m.contains("status -1")),
            "{err:?}"
        );
        // Out-of-bounds memory access traps, host survives.
        let err = plugin.invoke("crash", vec![], "/tmp");
        assert!(
            matches!(&err, Err(PluginError::Host(m)) if m.contains("trapped")),
            "{err:?}"
        );
    }

    #[test]
    fn unknown_imports_rejected() {
        // Same module but importing env.evil instead of crabby.log.
        let mut bytes = test_plugin_wasm();
        let pos = bytes.windows(6).position(|w| w == b"crabby").unwrap();
        bytes[pos..pos + 6].copy_from_slice(b"env\0\0\0");
        // Fix the name length prefix (6 -> 3) before "env".
        bytes[pos - 1] = 3;
        let manifest = PluginManifest::parse(MANIFEST).unwrap();
        let result = WasmPlugin::load(manifest, &bytes, PermissionSet::new(), PathBuf::from("."));
        assert!(result.is_err());
    }

    #[test]
    fn discovery_with_grants_file() {
        let root = std::env::temp_dir().join(format!("crabby-plugin-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let plugin_dir = root.join("test-plugin");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::fs::write(plugin_dir.join("plugin.toml"), MANIFEST).unwrap();
        std::fs::write(plugin_dir.join("plugin.wasm"), test_plugin_wasm()).unwrap();
        // A broken plugin alongside: reported, not fatal.
        let broken = root.join("broken");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("plugin.toml"), "not a manifest").unwrap();

        // No grants file: requested permissions granted.
        let report = discover_plugins(&root);
        assert_eq!(report.plugins.len(), 1);
        assert_eq!(report.errors.len(), 1);
        assert!(report.plugins[0].granted().allows(Capability::FsRead));

        // Grants file restricts to ui.notify only.
        std::fs::write(
            root.join("grants.toml"),
            "[grants]\ntest-plugin = [\"ui.notify\"]\n",
        )
        .unwrap();
        let mut report = discover_plugins(&root);
        assert_eq!(report.plugins.len(), 1);
        assert!(!report.plugins[0].granted().allows(Capability::FsRead));
        let err = report.plugins[0].invoke("peek", vec![], "/tmp");
        assert!(matches!(err, Err(PluginError::PermissionDenied { .. })));

        // Missing directory: empty, no errors.
        let report = discover_plugins(&root.join("nope"));
        assert!(report.plugins.is_empty() && report.errors.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }
}
