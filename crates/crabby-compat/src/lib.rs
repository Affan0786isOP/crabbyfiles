//! Crabby Compatibility: Proton/Wine launcher *detection* and
//! dry-run planning, prefix/profile/association management, a
//! seamless-VM design subset with image/snapshot model, and
//! failure learning. Pure std, no dependencies.
//!
//! Honesty rules (same as the rest of Crabby):
//! - Detection and inspection really probe the filesystem
//!   (injectable roots, so it is testable against fixture trees)
//!   and only report runtimes, prefixes, and images whose files
//!   actually exist on disk, with structural checks (PE header,
//!   qcow2 header, prefix markers) instead of trusting names.
//! - Launch, VM, snapshot, and prefix create/delete support
//!   produce *plans* (argv + env + warnings). Nothing in this
//!   crate executes Wine, Proton, QEMU, or a guest program, and
//!   no recursive delete exists here. The one write outside the
//!   crate's own text stores is `association::install_association`,
//!   scoped to a caller-supplied config directory.
//! - Failure learning is local, bounded, and explainable: it counts
//!   recorded outcomes per runtime and derives suggestions with the
//!   counts attached. No telemetry leaves the machine.

pub mod association;
pub mod detection;
pub mod launch;
pub mod learning;
pub mod prefix;
pub mod profile;
mod textfmt;
pub mod vm;
pub mod vmimage;

pub use association::{
    decide_open, install_association, parse_lnk_target, AssociationTable, Handler, OpenDecision,
};
pub use detection::{
    classify_windows_binary, detect_runtimes, parse_version_key, BinaryKind, PeArch, ProbeRoots,
    RuntimeInstall, RuntimeKind, RuntimeSource,
};
pub use launch::{
    build_launch_plan, CheckStatus, DesktopSpec, LaunchPlan, LaunchRequest, PlanCheck, PlanError,
    RuntimeChoice,
};
pub use learning::{
    classify_failure, FailureKind, FailureRecord, FailureStore, Recommendation, Suggestion,
};
pub use prefix::{
    inspect_prefix, plan_create_prefix, ManagedPrefix, PrefixArch, PrefixHealth, PrefixInspection,
    PrefixKind, PrefixRegistry,
};
pub use profile::{
    apply_to_request, profile_templates, AppProfile, CompatSettings, DllMode, DllOverride,
    ProfileMatch, ProfileRuntime, ProfileStore, ResolvedProfile, WindowsVersion,
};
pub use vm::{
    build_vm_plan, detect_qemu, hypervisor_caps, preferred_hypervisor, snapshot_plan_allowed,
    validate_vm_spec, ClipboardPolicy, GuestOs, GuestWindowState, HostCaps, HostOs,
    HypervisorAvailability, HypervisorCap, HypervisorKind, SeamlessVmSpec, SnapshotPolicy, VmPlan,
    VmState,
};
pub use vmimage::{
    inspect_image, parse_qcow2_header, parse_qemu_snapshot_list, validate_backing_chain,
    ImageFormat, ImageInspection, Snapshot, SnapshotKind, VmImage, VmImageRegistry,
};
