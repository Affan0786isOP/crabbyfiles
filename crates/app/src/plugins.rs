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
                label: i18n::t(label),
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
            i18n::tf("plugin.none", &[("path", &dir.display().to_string())])
        } else if self.plugin_errors.is_empty() {
            i18n::tf(
                "plugin.loaded",
                &[
                    ("plugins", &i18n::fmt_int(self.plugins.len() as i64)),
                    ("commands", &i18n::fmt_int(commands as i64)),
                ],
            )
        } else {
            i18n::tf(
                "plugin.loaded_failed",
                &[
                    ("plugins", &i18n::fmt_int(self.plugins.len() as i64)),
                    ("failed", &i18n::fmt_int(self.plugin_errors.len() as i64)),
                    ("error", &self.plugin_errors[0]),
                ],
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
            self.tab().status = i18n::tf("plugin.not_loaded", &[("id", plugin_id)]);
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
                            status.get_or_insert_with(|| i18n::t("plugin.copied"));
                        }
                        PluginAction::OpenPath { path } => {
                            let path = PathBuf::from(path);
                            if path.is_dir() {
                                self.navigate(path);
                            } else {
                                let _ = platform::shell::open_path(&path);
                                status.get_or_insert_with(|| {
                                    i18n::tf(
                                        "main.opening",
                                        &[("name", &path.display().to_string())],
                                    )
                                });
                            }
                        }
                        PluginAction::RefreshListing => self.reload(),
                        PluginAction::ReadClipboard | PluginAction::Custom { .. } => {}
                    }
                }
                self.tab().status =
                    status
                        .or_else(|| run.logs.last().cloned())
                        .unwrap_or_else(|| {
                            i18n::tf(
                                "plugin.done",
                                &[("plugin", plugin_id), ("command", command_id)],
                            )
                        });
            }
            Err(e) => {
                self.tab().status = i18n::tf(
                    "plugin.error",
                    &[("id", plugin_id), ("error", &e.to_string())],
                );
            }
        }
    }
}
