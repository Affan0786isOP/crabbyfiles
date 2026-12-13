//! Wasm plugins in the app: discovery from the config directory,
//! command-palette entries, invocation with the current selection,
//! and performing the (already capability-checked) effects a plugin
//! requested. See `ui::plugin_wasm` for the sandbox and host ABI.

use crate::*;
use ui::PluginAction;

/// One command-palette row (built-in or plugin-provided).
pub(crate) struct PaletteItem {
    pub id: String,
    pub label: String,
    pub shortcut: String,
}

impl App {
    pub(crate) fn palette_items(&self) -> Vec<PaletteItem> {
        let mut items: Vec<PaletteItem> = features::COMMANDS
            .iter()
            .map(|(id, label, shortcut)| PaletteItem {
                id: id.to_string(),
                label: label.to_string(),
                shortcut: shortcut.to_string(),
            })
            .collect();
        for plugin in &self.plugins {
            let manifest = plugin.manifest();
            for command in &manifest.commands {
                items.push(PaletteItem {
                    id: format!("plugin:{}/{}", manifest.id, command.id),
                    label: format!("{}: {}", manifest.name, command.title),
                    shortcut: command.shortcut.clone().unwrap_or_default(),
                });
            }
        }
        items
    }

    /// (Re)load plugins from the config directory. Returns a status
    /// line summarizing what loaded and what failed.
    pub(crate) fn reload_plugins(&mut self) -> String {
        let dir = settings::plugins_dir();
        let report = ui::discover_plugins(&dir);
        self.plugins = report.plugins;
        self.plugin_errors = report.errors;
        let commands: usize = self
            .plugins
            .iter()
            .map(|p| p.manifest().commands.len())
            .sum();
        if self.plugins.is_empty() && self.plugin_errors.is_empty() {
            format!("No plugins in {}", dir.display())
        } else if self.plugin_errors.is_empty() {
            format!(
                "Loaded {} plugin(s), {commands} command(s)",
                self.plugins.len()
            )
        } else {
            format!(
                "Loaded {} plugin(s); {} failed: {}",
                self.plugins.len(),
                self.plugin_errors.len(),
                self.plugin_errors[0]
            )
        }
    }

    pub(crate) fn run_plugin_command(&mut self, namespaced: &str, window: &mut dyn Window) {
        let Some((plugin_id, command_id)) = namespaced.split_once('/') else {
            return;
        };
        let Some(index) = self
            .plugins
            .iter()
            .position(|p| p.manifest().id == plugin_id)
        else {
            self.tab().status = format!("Plugin not loaded: {plugin_id}");
            return;
        };
        let selection: Vec<String> = self
            .selected_entries()
            .iter()
            .map(|e| e.path.display().to_string())
            .collect();
        let current = self.tab_ref().current.display().to_string();
        let result = self.plugins[index].invoke(command_id, selection, &current);
        match result {
            Ok(run) => {
                let mut status = run.outcome.message.clone();
                for action in &run.actions {
                    match action {
                        PluginAction::Notify { .. } => {}
                        PluginAction::SetClipboard { text } => {
                            window.set_clipboard_text(text.clone());
                            status.get_or_insert_with(|| "Copied to clipboard".into());
                        }
                        PluginAction::OpenPath { path } => {
                            let path = PathBuf::from(path);
                            if path.is_dir() {
                                self.navigate(path);
                            } else {
                                #[cfg(target_os = "linux")]
                                let _ = std::process::Command::new("xdg-open").arg(&path).spawn();
                                #[cfg(windows)]
                                let _ = std::process::Command::new("cmd")
                                    .args(["/C", "start", "", &path.display().to_string()])
                                    .spawn();
                                status.get_or_insert_with(|| format!("Opening {}", path.display()));
                            }
                        }
                        PluginAction::RefreshListing => self.reload(),
                        PluginAction::ReadClipboard | PluginAction::Custom { .. } => {}
                    }
                }
                self.tab().status = status
                    .or_else(|| run.logs.last().cloned())
                    .unwrap_or_else(|| format!("{plugin_id}/{command_id} done"));
            }
            Err(e) => {
                self.tab().status = format!("Plugin {plugin_id}: {e}");
            }
        }
    }
}
