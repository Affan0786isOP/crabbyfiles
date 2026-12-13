//! Plugin API types: manifests, capability permissions, command
//! registration, and sandboxed action dispatch.
//!
//! A plugin ships a TOML manifest (parsed with foundation's [`Config`]):
//!
//! ```toml
//! [plugin]
//! id = "copy-path-plus"
//! name = "Copy Path Plus"
//! version = "1.2.0"
//! author = "Example"
//! description = "Extra copy commands"
//! entry = "plugin.wasm"
//! permissions = ["clipboard.write", "ui.notify"]
//!
//! [command.copy-as-markdown]
//! title = "Copy as Markdown Link"
//! shortcut = "ctrl+shift+m"
//! requires = ["clipboard.write"]
//! ```
//!
//! Plugins never touch the host directly. They declare capabilities up
//! front, the user grants a subset, and every action goes through
//! [`PluginRuntime::invoke`], which checks the command's required
//! capabilities against the grant before dispatching to the host.

use foundation::Config;
use std::collections::{BTreeSet, HashMap};
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginError {
    InvalidManifest(String),
    DuplicatePlugin(String),
    DuplicateCommand(String),
    UnknownPlugin(String),
    UnknownCommand(String),
    PermissionDenied {
        plugin: String,
        missing: Vec<Capability>,
    },
    Host(String),
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PluginError::InvalidManifest(m) => write!(f, "invalid plugin manifest: {m}"),
            PluginError::DuplicatePlugin(id) => write!(f, "plugin already registered: {id}"),
            PluginError::DuplicateCommand(id) => write!(f, "command already registered: {id}"),
            PluginError::UnknownPlugin(id) => write!(f, "unknown plugin: {id}"),
            PluginError::UnknownCommand(id) => write!(f, "unknown command: {id}"),
            PluginError::PermissionDenied { plugin, missing } => {
                let names: Vec<&str> = missing.iter().map(|c| c.as_str()).collect();
                write!(f, "plugin {plugin} lacks permission: {}", names.join(", "))
            }
            PluginError::Host(m) => write!(f, "plugin host error: {m}"),
        }
    }
}
impl std::error::Error for PluginError {}

pub type Result<T> = std::result::Result<T, PluginError>;

/// A capability a plugin may request. The user grants a subset at
/// install/enable time; dispatch enforces the grant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Capability {
    FsRead,
    FsWrite,
    ClipboardRead,
    ClipboardWrite,
    Network,
    UiNotify,
    UiDialog,
    ShellOpen,
    Settings,
}

impl Capability {
    pub fn as_str(&self) -> &'static str {
        match self {
            Capability::FsRead => "fs.read",
            Capability::FsWrite => "fs.write",
            Capability::ClipboardRead => "clipboard.read",
            Capability::ClipboardWrite => "clipboard.write",
            Capability::Network => "network",
            Capability::UiNotify => "ui.notify",
            Capability::UiDialog => "ui.dialog",
            Capability::ShellOpen => "shell.open",
            Capability::Settings => "settings",
        }
    }

    pub fn parse(s: &str) -> Option<Capability> {
        Some(match s {
            "fs.read" => Capability::FsRead,
            "fs.write" => Capability::FsWrite,
            "clipboard.read" => Capability::ClipboardRead,
            "clipboard.write" => Capability::ClipboardWrite,
            "network" => Capability::Network,
            "ui.notify" => Capability::UiNotify,
            "ui.dialog" => Capability::UiDialog,
            "shell.open" => Capability::ShellOpen,
            "settings" => Capability::Settings,
            _ => return None,
        })
    }

    pub fn all() -> &'static [Capability] {
        &[
            Capability::FsRead,
            Capability::FsWrite,
            Capability::ClipboardRead,
            Capability::ClipboardWrite,
            Capability::Network,
            Capability::UiNotify,
            Capability::UiDialog,
            Capability::ShellOpen,
            Capability::Settings,
        ]
    }

    /// Human-readable explanation shown in the permission prompt.
    pub fn describe(&self) -> &'static str {
        match self {
            Capability::FsRead => "Read files and folders",
            Capability::FsWrite => "Create, modify and delete files",
            Capability::ClipboardRead => "Read the clipboard",
            Capability::ClipboardWrite => "Write to the clipboard",
            Capability::Network => "Access the network",
            Capability::UiNotify => "Show notifications",
            Capability::UiDialog => "Show dialogs",
            Capability::ShellOpen => "Open files with other apps",
            Capability::Settings => "Read and write its own settings",
        }
    }
}

/// A set of granted (or requested) capabilities.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PermissionSet {
    caps: BTreeSet<Capability>,
}

impl PermissionSet {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn from_caps(caps: impl IntoIterator<Item = Capability>) -> Self {
        PermissionSet {
            caps: caps.into_iter().collect(),
        }
    }

    pub fn grant(&mut self, cap: Capability) {
        self.caps.insert(cap);
    }

    pub fn revoke(&mut self, cap: Capability) {
        self.caps.remove(&cap);
    }

    pub fn allows(&self, cap: Capability) -> bool {
        self.caps.contains(&cap)
    }

    pub fn allows_all(&self, required: &[Capability]) -> bool {
        required.iter().all(|c| self.allows(*c))
    }

    /// Capabilities in `required` that are not granted.
    pub fn missing(&self, required: &[Capability]) -> Vec<Capability> {
        required
            .iter()
            .copied()
            .filter(|c| !self.allows(*c))
            .collect()
    }

    /// Intersection with another set (e.g. requested ∩ granted).
    pub fn intersect(&self, other: &PermissionSet) -> PermissionSet {
        PermissionSet {
            caps: self.caps.intersection(&other.caps).copied().collect(),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = Capability> + '_ {
        self.caps.iter().copied()
    }

    pub fn len(&self) -> usize {
        self.caps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.caps.is_empty()
    }
}

/// One command a plugin contributes (menu item / palette entry).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginCommand {
    pub id: String,
    pub title: String,
    pub shortcut: Option<String>,
    /// Capabilities this command needs; must be a subset of the
    /// manifest's requested permissions.
    pub requires: Vec<Capability>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: Option<String>,
    pub description: Option<String>,
    pub entry: Option<String>,
    pub permissions: PermissionSet,
    pub commands: Vec<PluginCommand>,
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id.chars().all(|c| {
            c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '.' || c == '_'
        })
        && id.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
}

fn valid_version(v: &str) -> bool {
    // MAJOR.MINOR.PATCH with optional -prerelease; numeric components.
    let core = v.split('-').next().unwrap_or("");
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

fn parse_capability_list(config: &Config, path: &str) -> Result<Vec<Capability>> {
    let mut caps = Vec::new();
    if let Some(items) = config.get_array(path) {
        for item in items {
            let Some(name) = item.as_str() else {
                return Err(PluginError::InvalidManifest(format!(
                    "{path} must be an array of strings"
                )));
            };
            let cap = Capability::parse(name).ok_or_else(|| {
                PluginError::InvalidManifest(format!("unknown capability: {name}"))
            })?;
            if !caps.contains(&cap) {
                caps.push(cap);
            }
        }
    }
    Ok(caps)
}

impl PluginManifest {
    pub fn parse(text: &str) -> Result<PluginManifest> {
        let config =
            Config::parse(text).map_err(|e| PluginError::InvalidManifest(e.to_string()))?;
        let required = |path: &str| -> Result<String> {
            config
                .get_string(path)
                .map(str::to_string)
                .ok_or_else(|| PluginError::InvalidManifest(format!("missing {path}")))
        };
        let id = required("plugin.id")?;
        if !valid_id(&id) {
            return Err(PluginError::InvalidManifest(format!(
                "invalid plugin id: {id}"
            )));
        }
        let version = required("plugin.version")?;
        if !valid_version(&version) {
            return Err(PluginError::InvalidManifest(format!(
                "invalid version: {version}"
            )));
        }
        let permissions =
            PermissionSet::from_caps(parse_capability_list(&config, "plugin.permissions")?);

        let mut commands = Vec::new();
        if let Some(table) = config.get("command").and_then(|v| v.as_table()) {
            // BTreeMap: commands come out sorted by id, deterministically.
            for (command_id, value) in table {
                if !valid_id(command_id) {
                    return Err(PluginError::InvalidManifest(format!(
                        "invalid command id: {command_id}"
                    )));
                }
                let Some(fields) = value.as_table() else {
                    return Err(PluginError::InvalidManifest(format!(
                        "command.{command_id} must be a table"
                    )));
                };
                let title = fields
                    .get("title")
                    .and_then(|v| v.as_str())
                    .ok_or_else(|| {
                        PluginError::InvalidManifest(format!("command.{command_id} missing title"))
                    })?
                    .to_string();
                let shortcut = fields
                    .get("shortcut")
                    .and_then(|v| v.as_str())
                    .map(str::to_string);
                let requires =
                    parse_capability_list(&config, &format!("command.{command_id}.requires"))?;
                for cap in &requires {
                    if !permissions.allows(*cap) {
                        return Err(PluginError::InvalidManifest(format!(
                            "command.{command_id} requires {} but the plugin does not request it",
                            cap.as_str()
                        )));
                    }
                }
                commands.push(PluginCommand {
                    id: command_id.clone(),
                    title,
                    shortcut,
                    requires,
                });
            }
        }

        Ok(PluginManifest {
            id,
            name: required("plugin.name")?,
            version,
            author: config.get_string("plugin.author").map(str::to_string),
            description: config.get_string("plugin.description").map(str::to_string),
            entry: config.get_string("plugin.entry").map(str::to_string),
            permissions,
            commands,
        })
    }

    pub fn command(&self, command_id: &str) -> Option<&PluginCommand> {
        self.commands.iter().find(|c| c.id == command_id)
    }
}

/// Registry of installed plugins and their commands. Command ids are
/// namespaced as `plugin-id/command-id` so plugins cannot collide.
#[derive(Default)]
pub struct CommandRegistry {
    plugins: HashMap<String, PluginManifest>,
}

impl CommandRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register(&mut self, manifest: PluginManifest) -> Result<()> {
        if self.plugins.contains_key(&manifest.id) {
            return Err(PluginError::DuplicatePlugin(manifest.id.clone()));
        }
        self.plugins.insert(manifest.id.clone(), manifest);
        Ok(())
    }

    pub fn unregister(&mut self, plugin_id: &str) -> Result<PluginManifest> {
        self.plugins
            .remove(plugin_id)
            .ok_or_else(|| PluginError::UnknownPlugin(plugin_id.to_string()))
    }

    pub fn plugin(&self, plugin_id: &str) -> Option<&PluginManifest> {
        self.plugins.get(plugin_id)
    }

    pub fn plugin_ids(&self) -> Vec<String> {
        let mut ids: Vec<String> = self.plugins.keys().cloned().collect();
        ids.sort();
        ids
    }

    /// All commands as `(namespaced_id, plugin_id, command)`, sorted.
    pub fn commands(&self) -> Vec<(String, &str, &PluginCommand)> {
        let mut out = Vec::new();
        for id in self.plugin_ids() {
            let manifest = &self.plugins[&id];
            for command in &manifest.commands {
                out.push((
                    format!("{}/{}", manifest.id, command.id),
                    manifest.id.as_str(),
                    command,
                ));
            }
        }
        out
    }

    pub fn find_command(&self, namespaced_id: &str) -> Option<(&PluginManifest, &PluginCommand)> {
        let (plugin_id, command_id) = namespaced_id.split_once('/')?;
        let manifest = self.plugins.get(plugin_id)?;
        Some((manifest, manifest.command(command_id)?))
    }
}

/// What a plugin asks the host to do. The host performs the effect;
/// the plugin only ever sees the outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PluginAction {
    Notify { title: String, body: String },
    SetClipboard { text: String },
    ReadClipboard,
    OpenPath { path: String },
    RefreshListing,
    Custom { name: String, payload: String },
}

impl PluginAction {
    /// Capability the host must check before performing this action.
    pub fn required_capability(&self) -> Option<Capability> {
        match self {
            PluginAction::Notify { .. } => Some(Capability::UiNotify),
            PluginAction::SetClipboard { .. } => Some(Capability::ClipboardWrite),
            PluginAction::ReadClipboard => Some(Capability::ClipboardRead),
            PluginAction::OpenPath { .. } => Some(Capability::ShellOpen),
            PluginAction::RefreshListing | PluginAction::Custom { .. } => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PluginOutcome {
    pub message: Option<String>,
    pub clipboard_text: Option<String>,
}

/// Context handed to the host for one dispatch.
#[derive(Clone, Debug)]
pub struct ActionContext {
    pub plugin_id: String,
    pub command_id: String,
    /// Selected paths the command was invoked on.
    pub selection: Vec<String>,
    pub granted: PermissionSet,
}

impl ActionContext {
    pub fn require(&self, cap: Capability) -> Result<()> {
        if self.granted.allows(cap) {
            Ok(())
        } else {
            Err(PluginError::PermissionDenied {
                plugin: self.plugin_id.clone(),
                missing: vec![cap],
            })
        }
    }
}

/// The host side of the sandbox: the app implements this to perform
/// plugin actions. Implementations should re-check
/// `action.required_capability()` via `ctx.require(...)`.
pub trait PluginHost {
    fn dispatch(&mut self, ctx: &ActionContext, action: PluginAction) -> Result<PluginOutcome>;
}

/// A loaded plugin with its user-granted permissions. This is the
/// sandbox boundary: nothing runs unless the grant covers it.
pub struct PluginRuntime {
    manifest: PluginManifest,
    granted: PermissionSet,
}

impl PluginRuntime {
    /// `granted` is intersected with what the manifest requested, so a
    /// plugin can never receive a capability it did not declare.
    pub fn new(manifest: PluginManifest, granted: PermissionSet) -> Self {
        let granted = granted.intersect(&manifest.permissions);
        PluginRuntime { manifest, granted }
    }

    pub fn manifest(&self) -> &PluginManifest {
        &self.manifest
    }

    pub fn granted(&self) -> &PermissionSet {
        &self.granted
    }

    pub fn set_granted(&mut self, granted: PermissionSet) {
        self.granted = granted.intersect(&self.manifest.permissions);
    }

    /// Verify a command exists and the grant covers its requirements,
    /// returning the dispatch context. Runtimes that execute plugin
    /// code themselves (Wasm) call this before running anything.
    pub fn check_command(&self, command_id: &str, selection: Vec<String>) -> Result<ActionContext> {
        let command = self
            .manifest
            .command(command_id)
            .ok_or_else(|| PluginError::UnknownCommand(command_id.to_string()))?;
        let missing = self.granted.missing(&command.requires);
        if !missing.is_empty() {
            return Err(PluginError::PermissionDenied {
                plugin: self.manifest.id.clone(),
                missing,
            });
        }
        Ok(ActionContext {
            plugin_id: self.manifest.id.clone(),
            command_id: command_id.to_string(),
            selection,
            granted: self.granted.clone(),
        })
    }

    /// Invoke a command: verify it exists and the grant covers its
    /// requirements, then dispatch the resulting action to the host.
    /// `make_action` stands in for executing the plugin's entry point;
    /// a real runtime (Wasm/native) plugs in there.
    pub fn invoke(
        &self,
        command_id: &str,
        selection: Vec<String>,
        host: &mut dyn PluginHost,
        make_action: impl FnOnce(&ActionContext) -> Result<PluginAction>,
    ) -> Result<PluginOutcome> {
        let command = self
            .manifest
            .command(command_id)
            .ok_or_else(|| PluginError::UnknownCommand(command_id.to_string()))?;
        let missing = self.granted.missing(&command.requires);
        if !missing.is_empty() {
            return Err(PluginError::PermissionDenied {
                plugin: self.manifest.id.clone(),
                missing,
            });
        }
        let ctx = ActionContext {
            plugin_id: self.manifest.id.clone(),
            command_id: command_id.to_string(),
            selection,
            granted: self.granted.clone(),
        };
        let action = make_action(&ctx)?;
        if let Some(cap) = action.required_capability() {
            ctx.require(cap)?;
        }
        host.dispatch(&ctx, action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MANIFEST: &str = r#"
[plugin]
id = "copy-path-plus"
name = "Copy Path Plus"
version = "1.2.0"
author = "Example"
permissions = ["clipboard.write", "ui.notify"]

[command.copy-as-markdown]
title = "Copy as Markdown Link"
shortcut = "ctrl+shift+m"
requires = ["clipboard.write"]

[command.hello]
title = "Say Hello"
requires = ["ui.notify"]
"#;

    #[test]
    fn manifest_parse() {
        let m = PluginManifest::parse(MANIFEST).unwrap();
        assert_eq!(m.id, "copy-path-plus");
        assert_eq!(m.version, "1.2.0");
        assert!(m.permissions.allows(Capability::ClipboardWrite));
        assert_eq!(m.commands.len(), 2);
        let cmd = m.command("copy-as-markdown").unwrap();
        assert_eq!(cmd.shortcut.as_deref(), Some("ctrl+shift+m"));
        assert_eq!(cmd.requires, vec![Capability::ClipboardWrite]);
    }

    #[test]
    fn manifest_rejects_bad_input() {
        // Missing name.
        assert!(PluginManifest::parse("[plugin]\nid=\"x\"\nversion=\"1.0.0\"\n").is_err());
        // Bad id / version.
        assert!(
            PluginManifest::parse("[plugin]\nid=\"Bad Id!\"\nname=\"X\"\nversion=\"1.0.0\"\n")
                .is_err()
        );
        assert!(
            PluginManifest::parse("[plugin]\nid=\"x\"\nname=\"X\"\nversion=\"1.0\"\n").is_err()
        );
        // Unknown capability.
        assert!(PluginManifest::parse(
            "[plugin]\nid=\"x\"\nname=\"X\"\nversion=\"1.0.0\"\npermissions=[\"root\"]\n"
        )
        .is_err());
        // Command requires a capability the plugin never requested.
        assert!(PluginManifest::parse(
            "[plugin]\nid=\"x\"\nname=\"X\"\nversion=\"1.0.0\"\n[command.c]\ntitle=\"C\"\nrequires=[\"network\"]\n"
        )
        .is_err());
    }

    #[test]
    fn capability_round_trip() {
        for cap in Capability::all() {
            assert_eq!(Capability::parse(cap.as_str()), Some(*cap));
            assert!(!cap.describe().is_empty());
        }
        assert_eq!(Capability::parse("everything"), None);
    }

    #[test]
    fn registry_namespaces_commands() {
        let mut reg = CommandRegistry::new();
        reg.register(PluginManifest::parse(MANIFEST).unwrap())
            .unwrap();
        assert!(matches!(
            reg.register(PluginManifest::parse(MANIFEST).unwrap()),
            Err(PluginError::DuplicatePlugin(_))
        ));
        let ids: Vec<String> = reg.commands().into_iter().map(|(id, _, _)| id).collect();
        assert_eq!(
            ids,
            vec!["copy-path-plus/copy-as-markdown", "copy-path-plus/hello"]
        );
        let (manifest, command) = reg.find_command("copy-path-plus/hello").unwrap();
        assert_eq!(manifest.id, "copy-path-plus");
        assert_eq!(command.title, "Say Hello");
        assert!(reg.find_command("copy-path-plus/nope").is_none());
        reg.unregister("copy-path-plus").unwrap();
        assert!(reg.commands().is_empty());
    }

    struct RecordingHost {
        actions: Vec<PluginAction>,
    }
    impl PluginHost for RecordingHost {
        fn dispatch(
            &mut self,
            _ctx: &ActionContext,
            action: PluginAction,
        ) -> Result<PluginOutcome> {
            self.actions.push(action);
            Ok(PluginOutcome {
                message: Some("done".into()),
                clipboard_text: None,
            })
        }
    }

    #[test]
    fn dispatch_enforces_grant() {
        let manifest = PluginManifest::parse(MANIFEST).unwrap();
        // User granted only notifications, not clipboard.
        let runtime = PluginRuntime::new(
            manifest,
            PermissionSet::from_caps([Capability::UiNotify, Capability::Network]),
        );
        // Network was never requested, so it is stripped from the grant.
        assert!(!runtime.granted().allows(Capability::Network));

        let mut host = RecordingHost { actions: vec![] };
        let denied = runtime.invoke("copy-as-markdown", vec![], &mut host, |_| {
            Ok(PluginAction::SetClipboard { text: "x".into() })
        });
        assert!(matches!(denied, Err(PluginError::PermissionDenied { .. })));
        assert!(host.actions.is_empty());

        let ok = runtime
            .invoke("hello", vec!["/tmp/a.txt".into()], &mut host, |ctx| {
                assert_eq!(ctx.selection, vec!["/tmp/a.txt".to_string()]);
                Ok(PluginAction::Notify {
                    title: "Hi".into(),
                    body: "there".into(),
                })
            })
            .unwrap();
        assert_eq!(ok.message.as_deref(), Some("done"));
        assert_eq!(host.actions.len(), 1);

        assert!(matches!(
            runtime.invoke("nope", vec![], &mut host, |_| Ok(
                PluginAction::RefreshListing
            )),
            Err(PluginError::UnknownCommand(_))
        ));
    }

    #[test]
    fn action_capability_check_catches_escalation() {
        // Command itself needs nothing, but the action it produces does.
        let manifest = PluginManifest::parse(
            "[plugin]\nid=\"x\"\nname=\"X\"\nversion=\"0.1.0\"\npermissions=[\"clipboard.read\"]\n[command.c]\ntitle=\"C\"\n",
        )
        .unwrap();
        let runtime = PluginRuntime::new(manifest, PermissionSet::new());
        let mut host = RecordingHost { actions: vec![] };
        let result = runtime.invoke("c", vec![], &mut host, |_| Ok(PluginAction::ReadClipboard));
        assert!(matches!(result, Err(PluginError::PermissionDenied { .. })));
        assert!(host.actions.is_empty());
    }
}
