//! Shell-extension support, stated honestly.
//!
//! Two directions get confused under "shell extensions", and the
//! distinction is the whole point of this module:
//!
//! - **Outbound**: CrabbyFiles registering *itself* with the OS
//!   shell — context-menu verbs, default-file-manager, and on
//!   Windows the thumbnail/preview COM handlers in
//!   `crabby_shell.dll`. Implemented per-user and opt-in (see
//!   `docs/SHELL_INTEGRATION.md`); the Windows handlers are
//!   compile/unit-tested but not yet proven inside real Explorer.
//! - **Inbound**: loading *third-party* native shell extensions
//!   (Windows COM DLLs: context-menu handlers, icon overlays,
//!   property sheets, copy hooks, namespace extensions; Nautilus
//!   C/Python extensions; Finder Sync appex) into CrabbyFiles.
//!   **Not done, deliberately**: in-process native code from
//!   arbitrary vendors is how Explorer crashes and how a file
//!   manager becomes a code-execution surface. The supported
//!   inbound extension path is sandboxed Wasm plugins
//!   (capability-consented, deny-by-default) plus declarative
//!   context-menu verbs the OS already provides.
//!
//! [`shell_extension_matrix`] is the single source the CLI
//! (`--shell-status`) and Settings render, so no surface can
//! claim more than this table says.

/// Operating system a matrix row describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellOs {
    Windows,
    MacOs,
    Linux,
}

impl ShellOs {
    pub fn current() -> Self {
        if cfg!(windows) {
            ShellOs::Windows
        } else if cfg!(target_os = "macos") {
            ShellOs::MacOs
        } else {
            ShellOs::Linux
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            ShellOs::Windows => "Windows",
            ShellOs::MacOs => "macOS",
            ShellOs::Linux => "Linux",
        }
    }
}

/// One extension point a shell can offer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellExtensionKind {
    /// "Open in CrabbyFiles" style verbs in the OS shell.
    ContextMenuVerb,
    /// Third-party context-menu handlers loaded into our menus.
    ContextMenuHandler,
    /// Thumbnail provider for the OS shell / for our grid.
    ThumbnailProvider,
    /// Preview handler for the OS preview pane / our preview pane.
    PreviewHandler,
    /// Icon overlay badges (sync-state checkmarks etc.).
    IconOverlay,
    /// Extra Properties dialog pages from third parties.
    PropertySheet,
    /// Copy/move interception hooks.
    CopyHook,
    /// Drag-and-drop handlers registered for file types.
    DragDropHandler,
    /// Virtual folders injected into the namespace.
    NamespaceExtension,
    /// Finder Sync / Quick Look extensions (macOS).
    FinderSync,
    /// Sandboxed Wasm plugins (our inbound extension path).
    WasmPlugin,
}

impl ShellExtensionKind {
    pub fn label(self) -> &'static str {
        match self {
            ShellExtensionKind::ContextMenuVerb => "Context-menu verbs (ours, in the OS shell)",
            ShellExtensionKind::ContextMenuHandler => "Third-party context-menu handlers",
            ShellExtensionKind::ThumbnailProvider => "Thumbnail provider",
            ShellExtensionKind::PreviewHandler => "Preview handler",
            ShellExtensionKind::IconOverlay => "Icon overlays",
            ShellExtensionKind::PropertySheet => "Property-sheet pages",
            ShellExtensionKind::CopyHook => "Copy hooks",
            ShellExtensionKind::DragDropHandler => "Drag-and-drop handlers",
            ShellExtensionKind::NamespaceExtension => "Namespace extensions",
            ShellExtensionKind::FinderSync => "Finder Sync / Quick Look",
            ShellExtensionKind::WasmPlugin => "Wasm plugins (sandboxed)",
        }
    }
}

/// Support state for one extension point. Every variant carries
/// the honest qualifier a UI must show next to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellExtensionSupport {
    /// Implemented and exercised on this OS.
    Implemented(&'static str),
    /// Implemented, compile/unit-tested, awaiting real-shell proof.
    ImplementedUnproven(&'static str),
    /// Deliberately not loaded: native third-party code.
    NotLoadedNative(&'static str),
    /// The OS has no such mechanism (or we use another one).
    NotApplicable(&'static str),
    /// Planned through the sandboxed plugin path, not native code.
    ViaWasmPlugins(&'static str),
}

impl ShellExtensionSupport {
    pub fn is_supported(self) -> bool {
        matches!(
            self,
            ShellExtensionSupport::Implemented(_) | ShellExtensionSupport::ImplementedUnproven(_)
        )
    }
    pub fn describe(self) -> &'static str {
        match self {
            ShellExtensionSupport::Implemented(note)
            | ShellExtensionSupport::ImplementedUnproven(note)
            | ShellExtensionSupport::NotLoadedNative(note)
            | ShellExtensionSupport::NotApplicable(note)
            | ShellExtensionSupport::ViaWasmPlugins(note) => note,
        }
    }
    pub fn status_label(self) -> &'static str {
        match self {
            ShellExtensionSupport::Implemented(_) => "supported",
            ShellExtensionSupport::ImplementedUnproven(_) => "supported (unproven in real shell)",
            ShellExtensionSupport::NotLoadedNative(_) => "not loaded (by design)",
            ShellExtensionSupport::NotApplicable(_) => "n/a",
            ShellExtensionSupport::ViaWasmPlugins(_) => "via Wasm plugins",
        }
    }
}

/// One row of the support matrix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShellExtensionRow {
    pub kind: ShellExtensionKind,
    pub support: ShellExtensionSupport,
}

const NATIVE_REFUSAL: &str =
    "third-party native code is never loaded in-process; use a sandboxed Wasm plugin";

/// The full matrix for one OS. Order is display order.
pub fn shell_extension_matrix(os: ShellOs) -> Vec<ShellExtensionRow> {
    use ShellExtensionKind as K;
    use ShellExtensionSupport as S;
    let row = |kind, support| ShellExtensionRow { kind, support };
    match os {
        ShellOs::Windows => vec![
            row(
                K::ContextMenuVerb,
                S::Implemented("per-user HKCU verbs for folders, drives, background, and files"),
            ),
            row(K::ContextMenuHandler, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(
                K::ThumbnailProvider,
                S::ImplementedUnproven(
                    "crabby_shell.dll IThumbnailProvider for image/PDF types; not yet run inside real Explorer",
                ),
            ),
            row(
                K::PreviewHandler,
                S::ImplementedUnproven(
                    "crabby_shell.dll IPreviewHandler; not yet run inside real Explorer",
                ),
            ),
            row(K::IconOverlay, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(K::PropertySheet, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(K::CopyHook, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(K::DragDropHandler, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(K::NamespaceExtension, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(
                K::FinderSync,
                S::NotApplicable("macOS mechanism; Windows uses the COM handlers above"),
            ),
            row(
                K::WasmPlugin,
                S::Implemented("capability-consented, deny-by-default"),
            ),
        ],
        ShellOs::MacOs => vec![
            row(
                K::ContextMenuVerb,
                S::NotApplicable("no Finder context-menu registration yet; use Open With / services"),
            ),
            row(K::ContextMenuHandler, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(
                K::ThumbnailProvider,
                S::NotApplicable("no Quick Look thumbnail extension shipped yet"),
            ),
            row(
                K::PreviewHandler,
                S::Implemented("built-in preview pane handlers (core preview dispatch)"),
            ),
            row(K::IconOverlay, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(K::PropertySheet, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(K::CopyHook, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(K::DragDropHandler, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(K::NamespaceExtension, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(
                K::FinderSync,
                S::NotApplicable("no Finder Sync appex shipped yet"),
            ),
            row(
                K::WasmPlugin,
                S::Implemented("capability-consented, deny-by-default"),
            ),
        ],
        ShellOs::Linux => vec![
            row(
                K::ContextMenuVerb,
                S::Implemented("Nautilus script, Dolphin service menu, Nemo action (per-user)"),
            ),
            row(K::ContextMenuHandler, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(
                K::ThumbnailProvider,
                S::Implemented("built-in thumbnail decoding; no tumbler/D-Bus thumbnailer registration"),
            ),
            row(
                K::PreviewHandler,
                S::Implemented("built-in preview pane handlers (core preview dispatch)"),
            ),
            row(K::IconOverlay, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(K::PropertySheet, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(K::CopyHook, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(K::DragDropHandler, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(K::NamespaceExtension, S::NotLoadedNative(NATIVE_REFUSAL)),
            row(
                K::FinderSync,
                S::NotApplicable("macOS mechanism"),
            ),
            row(
                K::WasmPlugin,
                S::Implemented("capability-consented, deny-by-default"),
            ),
        ],
    }
}

/// Plain-text matrix for `--shell-status` and logs. Technical
/// English by design (CLI surface), one row per line.
pub fn format_shell_extension_matrix(os: ShellOs) -> String {
    let mut out = format!("Shell extensions on {}:\n", os.label());
    for row in shell_extension_matrix(os) {
        out.push_str(&format!(
            "  {}: {} — {}\n",
            row.kind.label(),
            row.support.status_label(),
            row.support.describe()
        ));
    }
    out
}

/// One-line summary for a Settings info card.
pub fn shell_extension_summary(os: ShellOs) -> String {
    let matrix = shell_extension_matrix(os);
    let supported = matrix.iter().filter(|r| r.support.is_supported()).count();
    format!(
        "Shell extensions: {supported} of {} points supported on {}; \
         third-party native handlers are never loaded — Wasm plugins are the extension path.",
        matrix.len(),
        os.label()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matrix_covers_every_kind_on_every_os() {
        for os in [ShellOs::Windows, ShellOs::MacOs, ShellOs::Linux] {
            let matrix = shell_extension_matrix(os);
            assert_eq!(matrix.len(), 11, "{os:?}");
            // No kind twice, none missing.
            for kind in [
                ShellExtensionKind::ContextMenuVerb,
                ShellExtensionKind::ContextMenuHandler,
                ShellExtensionKind::ThumbnailProvider,
                ShellExtensionKind::PreviewHandler,
                ShellExtensionKind::IconOverlay,
                ShellExtensionKind::PropertySheet,
                ShellExtensionKind::CopyHook,
                ShellExtensionKind::DragDropHandler,
                ShellExtensionKind::NamespaceExtension,
                ShellExtensionKind::FinderSync,
                ShellExtensionKind::WasmPlugin,
            ] {
                assert_eq!(matrix.iter().filter(|r| r.kind == kind).count(), 1);
            }
        }
    }

    #[test]
    fn native_third_party_handlers_never_claimed_supported() {
        for os in [ShellOs::Windows, ShellOs::MacOs, ShellOs::Linux] {
            for row in shell_extension_matrix(os) {
                if matches!(
                    row.kind,
                    ShellExtensionKind::ContextMenuHandler
                        | ShellExtensionKind::IconOverlay
                        | ShellExtensionKind::PropertySheet
                        | ShellExtensionKind::CopyHook
                        | ShellExtensionKind::DragDropHandler
                        | ShellExtensionKind::NamespaceExtension
                ) {
                    assert!(!row.support.is_supported(), "{os:?} {:?}", row.kind);
                    assert!(matches!(
                        row.support,
                        ShellExtensionSupport::NotLoadedNative(_)
                    ));
                }
            }
        }
    }

    #[test]
    fn windows_handlers_labeled_unproven() {
        let matrix = shell_extension_matrix(ShellOs::Windows);
        for kind in [
            ShellExtensionKind::ThumbnailProvider,
            ShellExtensionKind::PreviewHandler,
        ] {
            let row = matrix.iter().find(|r| r.kind == kind).unwrap();
            assert!(matches!(
                row.support,
                ShellExtensionSupport::ImplementedUnproven(_)
            ));
            assert!(row.support.describe().contains("not yet run"));
        }
        let text = format_shell_extension_matrix(ShellOs::Windows);
        assert!(text.contains("not loaded (by design)"));
        assert!(shell_extension_summary(ShellOs::Linux).contains("never loaded"));
    }
}
