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
    /// Designed, not shipped: the note names what gates it, and no
    /// surface may present it as available.
    Planned(&'static str),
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
            | ShellExtensionSupport::ViaWasmPlugins(note)
            | ShellExtensionSupport::Planned(note) => note,
        }
    }
    pub fn status_label(self) -> &'static str {
        match self {
            ShellExtensionSupport::Implemented(_) => "supported",
            ShellExtensionSupport::ImplementedUnproven(_) => "supported (unproven in real shell)",
            ShellExtensionSupport::NotLoadedNative(_) => "not loaded (by design)",
            ShellExtensionSupport::NotApplicable(_) => "n/a",
            ShellExtensionSupport::ViaWasmPlugins(_) => "via Wasm plugins",
            ShellExtensionSupport::Planned(_) => "planned (not shipped)",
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
                S::Planned(
                    "no Quick Look thumbnail appex shipped; needs a signed app-extension bundle in the .app, not a registry entry",
                ),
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
                S::Planned(
                    "no Finder Sync appex shipped; gated on a signed/notarized app-extension bundle, monitored-folder opt-in, and the user enabling it in System Settings",
                ),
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

/// Finder Sync / Quick Look readiness, stated honestly.
///
/// These are *outbound* macOS app extensions: a separate signed
/// `.appex` bundle inside the `.app`, launched by Finder/Quick
/// Look, never code loaded into CrabbyFiles. Nothing here is
/// shipped today; this model is the checklist a release must
/// clear before any surface may claim Finder integration, and it
/// separates the three mechanisms that get conflated:
///
/// - **Finder Sync** (`FIFinderSync`): badges, toolbar/context
///   menus, and monitored-folder notifications inside Finder.
///   Only sees folders the user grants it (`directoryURLs`); the
///   user must also enable it in System Settings > Login Items &
///   Extensions. It cannot add menus to arbitrary folders, cannot
///   replace Finder, and a sandboxed appex cannot read monitored
///   folders without security-scoped bookmarks from the host app.
/// - **Quick Look** preview/thumbnail appex: renders previews in
///   Finder/Spacebar for declared UTIs. Separate bundle, separate
///   entitlement, no menus or badges.
/// - **Services / Open With**: available today without any appex;
///   that is the honest current Finder story.
///
/// Third-party Finder Sync extensions are never loaded into
/// CrabbyFiles, exactly like Windows COM handlers: badges/menus
/// from other vendors' appex bundles belong to Finder, and our
/// inbound path stays sandboxed Wasm plugins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FinderSyncReadiness {
    /// A Finder Sync appex bundle is built and embedded.
    pub appex_embedded: bool,
    /// Host app + appex signed (Developer ID or App Store) with
    /// matching team/bundle-id prefix and app-group entitlement.
    pub signed_with_app_group: bool,
    /// Notarized (Developer ID distribution) so Gatekeeper lets
    /// Finder launch the appex.
    pub notarized: bool,
    /// Monitored folders are user-granted and handed over as
    /// security-scoped bookmarks, never assumed.
    pub monitored_folders_opt_in: bool,
    /// Quick Look preview/thumbnail appex embedded (separate
    /// bundle from Finder Sync).
    pub quick_look_appex_embedded: bool,
}

impl FinderSyncReadiness {
    /// Today's state: designed, nothing embedded or signed.
    pub fn current() -> Self {
        Self {
            appex_embedded: false,
            signed_with_app_group: false,
            notarized: false,
            monitored_folders_opt_in: false,
            quick_look_appex_embedded: false,
        }
    }

    /// Blockers before Finder Sync may be claimed, in ship order.
    pub fn blockers(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if !self.appex_embedded {
            out.push("build and embed a Finder Sync .appex bundle in the .app");
        }
        if !self.signed_with_app_group {
            out.push(
                "sign host + appex with matching team, bundle-id prefix, and app-group entitlement",
            );
        }
        if !self.notarized {
            out.push("notarize the Developer ID build so Finder may launch the appex");
        }
        if !self.monitored_folders_opt_in {
            out.push("user-granted monitored folders via security-scoped bookmarks (no silent whole-disk watching)");
        }
        out.push("user enables the extension in System Settings > Login Items & Extensions (cannot be forced)");
        out
    }

    pub fn finder_sync_shippable(&self) -> bool {
        self.appex_embedded
            && self.signed_with_app_group
            && self.notarized
            && self.monitored_folders_opt_in
    }

    /// One-line summary for Settings/CLI. Never claims support
    /// that the blockers contradict.
    pub fn summary(&self) -> String {
        if self.finder_sync_shippable() {
            "Finder Sync: appex embedded and signed; badges/menus appear only in user-granted folders after the user enables the extension.".to_string()
        } else {
            format!(
                "Finder Sync: not shipped ({} blocker(s) before it can be claimed); \
                 Finder integration today is Open With / Services, and third-party \
                 Finder Sync extensions are never loaded into CrabbyFiles.",
                self.blockers().len()
            )
        }
    }
}

/// Plain-text readiness for `--shell-status` and logs.
pub fn format_finder_sync_readiness(readiness: &FinderSyncReadiness) -> String {
    let mut out = format!("{}\n", readiness.summary());
    for blocker in readiness.blockers() {
        out.push_str(&format!("  blocker: {blocker}\n"));
    }
    out.push_str(&format!(
        "  Quick Look appex: {}\n",
        if readiness.quick_look_appex_embedded {
            "embedded"
        } else {
            "not shipped (separate bundle from Finder Sync)"
        }
    ));
    out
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

    #[test]
    fn finder_sync_planned_not_claimed() {
        let matrix = shell_extension_matrix(ShellOs::MacOs);
        let row = matrix
            .iter()
            .find(|r| r.kind == ShellExtensionKind::FinderSync)
            .unwrap();
        assert!(matches!(row.support, ShellExtensionSupport::Planned(_)));
        assert!(!row.support.is_supported());
        assert_eq!(row.support.status_label(), "planned (not shipped)");
        assert!(row.support.describe().contains("System Settings"));
        // Other OSes: Finder Sync is a macOS mechanism, n/a there.
        for os in [ShellOs::Windows, ShellOs::Linux] {
            let row = shell_extension_matrix(os)
                .into_iter()
                .find(|r| r.kind == ShellExtensionKind::FinderSync)
                .unwrap();
            assert!(matches!(
                row.support,
                ShellExtensionSupport::NotApplicable(_)
            ));
        }
        let readiness = FinderSyncReadiness::current();
        assert!(!readiness.finder_sync_shippable());
        assert!(readiness.blockers().len() >= 5);
        let text = format_finder_sync_readiness(&readiness);
        assert!(text.contains("not shipped"));
        assert!(text.contains("never loaded"));
        assert!(text.contains("Quick Look appex: not shipped"));
        // Clearing every build blocker still leaves user enablement.
        let ready = FinderSyncReadiness {
            appex_embedded: true,
            signed_with_app_group: true,
            notarized: true,
            monitored_folders_opt_in: true,
            quick_look_appex_embedded: true,
        };
        assert!(ready.finder_sync_shippable());
        assert_eq!(ready.blockers().len(), 1);
        assert!(ready.summary().contains("user-granted"));
    }
}
