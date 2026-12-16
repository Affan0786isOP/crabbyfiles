//! Crabby Compatibility: Proton/Wine launcher *detection* and
//! dry-run planning, a seamless-VM design subset, and failure
//! learning. Pure std, no dependencies.
//!
//! Honesty rules (same as the rest of Crabby):
//! - Detection really probes the filesystem (injectable roots, so it
//!   is testable against fixture trees) and only reports runtimes
//!   whose executable actually exists on disk.
//! - Launch and VM support produce *plans* (argv + env + warnings).
//!   Nothing in this crate executes Wine, Proton, QEMU, or a guest
//!   program. A future backend may execute a plan after explicit
//!   user confirmation; until then `execute_*` does not exist, so
//!   there is no fake success to mistake for a real launch.
//! - Failure learning is local, bounded, and explainable: it counts
//!   recorded outcomes per runtime and derives suggestions with the
//!   counts attached. No telemetry leaves the machine.

pub mod detection;
pub mod launch;
pub mod learning;
pub mod vm;

pub use detection::{
    classify_windows_binary, detect_runtimes, parse_version_key, BinaryKind, PeArch, ProbeRoots,
    RuntimeInstall, RuntimeKind, RuntimeSource,
};
pub use launch::{
    build_launch_plan, CheckStatus, LaunchPlan, LaunchRequest, PlanCheck, PlanError, RuntimeChoice,
};
pub use learning::{
    classify_failure, FailureKind, FailureRecord, FailureStore, Recommendation, Suggestion,
};
pub use vm::{
    build_vm_plan, detect_qemu, validate_vm_spec, GuestOs, HostCaps, SeamlessVmSpec, VmPlan,
    VmState,
};
