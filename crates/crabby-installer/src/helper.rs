//! Privileged installer helper core (gate 1, implemented).
//!
//! `docs/DISTRO_HELPER.md` designed the helper: a small,
//! single-purpose binary that receives only a digest-sealed
//! manifest plus the user's typed confirmation, re-validates
//! everything itself, and only then may execute. This module is
//! that validation core, plus the request protocol, the
//! progress-event stream and the audit log. The binary front
//! end is `src/bin/crabby-installer-helper.rs`.
//!
//! The helper trusts nothing from the GUI: the manifest text is
//! parsed strictly (unknown or duplicate keys refuse, even with
//! a recomputed digest), the job list must match the helper's
//! own allowlist/order/destructive-flag table, partition
//! geometry and generated-file entries are re-checked, and the
//! target disk is re-probed and identity-matched at validation
//! time (device, model, size, removable flag), with the probe
//! refusal rules re-applied.
//!
//! Honest limit: destructive execution is still refused. Gates
//! 3 (QEMU install test) and 5 (real hardware) are unmet and
//! this is a prototype build, so `--execute` enumerates those
//! gates and writes nothing. What gate 1 now has is the real
//! validation/IPC/audit/polkit surface the execution backend
//! will sit behind; the file-backed sandbox (`sandbox.rs`)
//! remains the only execution-shaped path.

use crate::manifest::{sha256_hex, verify_rendered, Refusal, MANIFEST_SCHEMA};
use crate::probe::{ProbedDisk, TargetRefusal};
use std::path::Path;

/// Request protocol schema (the envelope, not the manifest).
pub const HELPER_SCHEMA: u32 = 1;
/// One manifest per invocation, bounded (design: 1 MiB).
pub const MAX_REQUEST_BYTES: usize = 1_048_576;
/// Install-target size floor from the design's refusal rules.
pub const MIN_DISK_GIB: u32 = 16;
/// Generated config files are small; anything larger is not a
/// file the config bundle produced.
const MAX_FILE_BYTES: u64 = 1_048_576;

fn refusal(code: &'static str, message: String) -> Refusal {
    Refusal { code, message }
}

/// The helper's own job table: module, destructive flag, in
/// the only order the helper will ever run them. A manifest
/// whose jobs disagree with this table refuses, however valid
/// its digest is.
pub const JOB_TABLE: &[(&str, bool)] = &[
    ("partition", true),
    ("luks", true),
    ("mount", false),
    ("unpackfs", false),
    ("machineid", false),
    ("fstab", false),
    ("locale", false),
    ("keyboard", false),
    ("users", false),
    ("displaymanager", false),
    ("grub", true),
    ("persistence", true),
    ("umount", false),
];

/// Jobs every install must contain, whatever the options.
const REQUIRED_JOBS: &[&str] = &["partition", "mount", "unpackfs", "umount"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HelperRequest {
    pub typed_device: String,
    pub approved_digest: String,
    pub manifest_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedPartition {
    pub device: String,
    pub mount: String,
    pub start_mib: Option<u64>,
    pub size_mib: u64,
    pub fs: String,
    pub role: String,
    pub format: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedJob {
    pub module: String,
    pub destructive: bool,
    pub weight: u32,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedFile {
    pub path: String,
    pub mode: String,
    pub bytes: u64,
    pub sha256_hex: String,
}

/// A manifest the helper parsed itself from sealed text. Field
/// for field the `InstallManifest` shape, but established by
/// the helper's strict parser, never inherited from the GUI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedManifest {
    pub mode: String,
    pub disk_device: String,
    pub disk_model: String,
    pub disk_size_gib: u32,
    pub disk_removable: bool,
    pub disk_is_boot_medium: bool,
    pub locale: String,
    pub timezone: String,
    pub keyboard: String,
    pub username: String,
    pub hostname: String,
    pub admin: bool,
    pub autologin: bool,
    pub encrypt_root: bool,
    pub bootloader: String,
    pub destructive_jobs: usize,
    pub partitions: Vec<ParsedPartition>,
    pub jobs: Vec<ParsedJob>,
    pub files: Vec<ParsedFile>,
    pub warnings: Vec<String>,
    pub digest_hex: String,
}

/// Parse the request envelope. Strict: exact header, each key
/// once, manifest between markers, nothing after the end
/// marker. Secrets never travel in this protocol (design:
/// separate inherited fd when execution exists).
pub fn parse_request(text: &str) -> Result<HelperRequest, Vec<Refusal>> {
    let mut refusals = Vec::new();
    if text.len() > MAX_REQUEST_BYTES {
        return Err(vec![refusal(
            "request-oversized",
            format!("request exceeds {MAX_REQUEST_BYTES} bytes; refusing whole"),
        )]);
    }
    let mut lines = text.lines();
    let header = format!("crabby-installer-helper-request schema={HELPER_SCHEMA}");
    if lines.next() != Some(header.as_str()) {
        refusals.push(refusal(
            "request-schema",
            format!("first line must be exactly {header:?}"),
        ));
    }
    let mut typed_device: Option<String> = None;
    let mut approved_digest: Option<String> = None;
    let mut manifest_lines: Vec<&str> = Vec::new();
    let mut in_manifest = false;
    let mut ended = false;
    for line in lines {
        if ended {
            if !line.is_empty() {
                refusals.push(refusal(
                    "request-trailing",
                    "content after manifest_end refuses".into(),
                ));
            }
            continue;
        }
        if in_manifest {
            if line == "manifest_end" {
                ended = true;
            } else {
                manifest_lines.push(line);
            }
            continue;
        }
        match line.split_once('=') {
            Some(("typed_device", v)) if typed_device.is_none() && !v.is_empty() => {
                typed_device = Some(v.to_string());
            }
            Some(("approved_digest", v)) if approved_digest.is_none() => {
                approved_digest = Some(v.to_string());
            }
            _ if line == "manifest_begin" => in_manifest = true,
            _ => refusals.push(refusal(
                "request-unknown-line",
                format!("unknown or duplicate request line {line:?}"),
            )),
        }
    }
    if !ended {
        refusals.push(refusal(
            "request-truncated",
            "manifest_end marker missing".into(),
        ));
    }
    let (Some(typed_device), Some(approved_digest)) = (typed_device, approved_digest) else {
        refusals.push(refusal(
            "request-incomplete",
            "typed_device and approved_digest are both required".into(),
        ));
        return Err(refusals);
    };
    if !is_hex64(&approved_digest) {
        refusals.push(refusal(
            "approved-digest-malformed",
            "approved_digest must be 64 lowercase hex characters".into(),
        ));
    }
    if refusals.is_empty() {
        Ok(HelperRequest {
            typed_device,
            approved_digest,
            manifest_text: manifest_lines.join("\n") + "\n",
        })
    } else {
        Err(refusals)
    }
}

/// Render a request envelope (GUI side / tests).
pub fn render_request(req: &HelperRequest) -> String {
    format!(
        "crabby-installer-helper-request schema={HELPER_SCHEMA}\n\
         typed_device={}\n\
         approved_digest={}\n\
         manifest_begin\n\
         {}\
         manifest_end\n",
        req.typed_device, req.approved_digest, req.manifest_text
    )
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Strict inverse of `model::json_str`: only the escapes that
/// function emits (`\"`, `\\`, `\n`, `\u00xx`) are accepted.
fn unquote_json_str(s: &str) -> Option<String> {
    let inner = s.strip_prefix('"')?.strip_suffix('"')?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return None,
            '\\' => match chars.next()? {
                '"' => out.push('"'),
                '\\' => out.push('\\'),
                'n' => out.push('\n'),
                'u' => {
                    let hex: String = chars.by_ref().take(4).collect();
                    if hex.len() != 4 {
                        return None;
                    }
                    let n = u32::from_str_radix(&hex, 16).ok()?;
                    if n >= 0x20 {
                        return None; // json_str only escapes controls
                    }
                    out.push(char::from_u32(n)?);
                }
                _ => return None,
            },
            c if (c as u32) < 0x20 => return None,
            c => out.push(c),
        }
    }
    Some(out)
}

fn parse_bool(v: &str) -> Option<bool> {
    match v {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn parse_uint(v: &str) -> Option<u64> {
    if v.is_empty() || !v.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    v.parse().ok()
}

const SCALAR_KEYS: &[&str] = &[
    "schema",
    "prototype",
    "dry_run",
    "mode",
    "disk_device",
    "disk_model",
    "disk_size_gib",
    "disk_removable",
    "disk_is_boot_medium",
    "locale",
    "timezone",
    "keyboard",
    "username",
    "hostname",
    "admin",
    "autologin",
    "encrypt_root",
    "bootloader",
    "destructive_jobs",
];

/// Parse and structurally validate sealed manifest text.
/// Digest verification is necessary but not sufficient: every
/// field is re-established here, so a manifest with a
/// recomputed digest over hostile content still refuses.
pub fn parse_manifest(text: &str) -> Result<ParsedManifest, Vec<Refusal>> {
    let mut refusals = Vec::new();
    if text.len() > MAX_REQUEST_BYTES {
        return Err(vec![refusal(
            "manifest-oversized",
            format!("manifest exceeds {MAX_REQUEST_BYTES} bytes; refusing whole"),
        )]);
    }
    if !verify_rendered(text) {
        return Err(vec![refusal(
            "manifest-digest",
            "manifest digest does not seal its body (edited, truncated or unsigned)".into(),
        )]);
    }
    let digest_hex = text
        .lines()
        .last()
        .and_then(|l| l.strip_prefix("digest_sha256="))
        .unwrap_or_default()
        .to_string();

    let mut scalars: Vec<(&str, &str)> = Vec::new();
    let mut partition_lines: Vec<&str> = Vec::new();
    let mut job_lines: Vec<&str> = Vec::new();
    let mut file_lines: Vec<&str> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    for line in text.lines() {
        let Some((key, value)) = line.split_once('=') else {
            refusals.push(refusal(
                "manifest-malformed-line",
                format!("manifest line without key=value: {line:?}"),
            ));
            continue;
        };
        match key {
            "digest_sha256" => {}
            "partition" => partition_lines.push(value),
            "job" => job_lines.push(value),
            "file" => file_lines.push(value),
            "warning" => match unquote_json_str(value) {
                Some(w) => warnings.push(w),
                None => refusals.push(refusal(
                    "manifest-malformed-warning",
                    "warning value is not a strict JSON string".into(),
                )),
            },
            k if SCALAR_KEYS.contains(&k) => {
                if scalars.iter().any(|(seen, _)| *seen == k) {
                    refusals.push(refusal(
                        "manifest-duplicate-key",
                        format!("scalar key {k} appears twice"),
                    ));
                } else {
                    scalars.push((k, value));
                }
            }
            k => refusals.push(refusal(
                "manifest-unknown-key",
                format!(
                    "unknown manifest key {k:?}; the schema is the helper's whole input language"
                ),
            )),
        }
    }
    let get = |k: &str| scalars.iter().find(|(seen, _)| *seen == k).map(|(_, v)| *v);
    for k in SCALAR_KEYS {
        if get(k).is_none() {
            refusals.push(refusal(
                "manifest-missing-key",
                format!("required manifest key {k} is missing"),
            ));
        }
    }
    if !refusals.is_empty() {
        return Err(refusals);
    }
    // All scalars present exactly once from here.
    macro_rules! bad {
        ($code:expr, $msg:expr $(,)?) => {
            refusals.push(refusal($code, $msg))
        };
    }
    if get("schema").and_then(parse_uint) != Some(u64::from(MANIFEST_SCHEMA)) {
        bad!(
            "manifest-schema",
            format!("manifest schema must be {MANIFEST_SCHEMA}"),
        );
    }
    if get("prototype") != Some("true") || get("dry_run") != Some("true") {
        bad!(
            "manifest-not-prototype",
            "manifest must declare prototype=true and dry_run=true in this build".into(),
        );
    }
    let mode = get("mode").unwrap_or_default().to_string();
    if !["erase-disk", "alongside", "manual"].contains(&mode.as_str()) {
        bad!("manifest-mode", format!("unknown partition mode {mode:?}"));
    }
    let text_field = |k: &str, refusals: &mut Vec<Refusal>| -> String {
        match get(k).and_then(unquote_json_str) {
            Some(v) if !v.is_empty() => v,
            _ => {
                refusals.push(refusal(
                    "manifest-malformed-field",
                    format!("{k} must be a non-empty JSON string"),
                ));
                String::new()
            }
        }
    };
    let bool_field = |k: &str, refusals: &mut Vec<Refusal>| -> bool {
        match get(k).and_then(parse_bool) {
            Some(v) => v,
            None => {
                refusals.push(refusal(
                    "manifest-malformed-field",
                    format!("{k} must be true or false"),
                ));
                false
            }
        }
    };
    let disk_device = text_field("disk_device", &mut refusals);
    if !disk_device.starts_with("/dev/") || disk_device[5..].contains('/') {
        bad!(
            "manifest-target",
            format!("disk_device {disk_device:?} is not a plain /dev node"),
        );
    }
    let disk_model = text_field("disk_model", &mut refusals);
    let disk_size_gib = match get("disk_size_gib").and_then(parse_uint) {
        Some(n) if n > 0 && n <= u64::from(u32::MAX) => n as u32,
        _ => {
            bad!(
                "manifest-malformed-field",
                "disk_size_gib must be a positive integer".into(),
            );
            0
        }
    };
    let manifest = ParsedManifest {
        mode,
        disk_device,
        disk_model,
        disk_size_gib,
        disk_removable: bool_field("disk_removable", &mut refusals),
        disk_is_boot_medium: bool_field("disk_is_boot_medium", &mut refusals),
        locale: text_field("locale", &mut refusals),
        timezone: text_field("timezone", &mut refusals),
        keyboard: text_field("keyboard", &mut refusals),
        username: text_field("username", &mut refusals),
        hostname: text_field("hostname", &mut refusals),
        admin: bool_field("admin", &mut refusals),
        autologin: bool_field("autologin", &mut refusals),
        encrypt_root: bool_field("encrypt_root", &mut refusals),
        bootloader: text_field("bootloader", &mut refusals),
        destructive_jobs: match get("destructive_jobs").and_then(parse_uint) {
            Some(n) => n as usize,
            None => {
                bad!(
                    "manifest-malformed-field",
                    "destructive_jobs must be a non-negative integer".into(),
                );
                0
            }
        },
        partitions: parse_partitions(&partition_lines, &mut refusals),
        jobs: parse_jobs(&job_lines, &mut refusals),
        files: parse_files(&file_lines, &mut refusals),
        warnings,
        digest_hex,
    };
    validate_structure(&manifest, &mut refusals);
    if refusals.is_empty() {
        Ok(manifest)
    } else {
        Err(refusals)
    }
}

fn parse_partitions(lines: &[&str], refusals: &mut Vec<Refusal>) -> Vec<ParsedPartition> {
    let mut out = Vec::new();
    for line in lines {
        // <device> mount=<m> start_mib=<n|existing> size_mib=<n>
        // fs=<fs> role=<r> format=<bool> uuid=placeholder:<id>
        let tokens: Vec<&str> = line.split(' ').collect();
        let field = |name: &str| {
            tokens
                .iter()
                .find_map(|t| t.strip_prefix(name).and_then(|r| r.strip_prefix('=')))
        };
        let parsed = (|| {
            if tokens.len() != 8 {
                return None;
            }
            let start_mib = match field("start_mib")? {
                "existing" => None,
                v => Some(parse_uint(v)?),
            };
            // Placeholder UUIDs must stay labelled placeholders;
            // real UUIDs are read back after formatting, never
            // trusted from the manifest.
            let uuid = field("uuid")?;
            if !uuid.starts_with("placeholder:") || uuid.len() == "placeholder:".len() {
                return None;
            }
            Some(ParsedPartition {
                device: tokens[0].to_string(),
                mount: field("mount")?.to_string(),
                start_mib,
                size_mib: parse_uint(field("size_mib")?)?,
                fs: field("fs")?.to_string(),
                role: field("role")?.to_string(),
                format: parse_bool(field("format")?)?,
            })
        })();
        match parsed {
            Some(p) if p.size_mib > 0 && !p.device.is_empty() && !p.mount.is_empty() => out.push(p),
            _ => refusals.push(refusal(
                "manifest-malformed-partition",
                format!("partition line does not match the sealed grammar: {line:?}"),
            )),
        }
    }
    out
}

fn parse_jobs(lines: &[&str], refusals: &mut Vec<Refusal>) -> Vec<ParsedJob> {
    let mut out = Vec::new();
    for line in lines {
        // <module> destructive=<bool> weight=<n> title=<json>
        let parsed = (|| {
            let (module, rest) = line.split_once(' ')?;
            let rest = rest.strip_prefix("destructive=")?;
            let (destructive, rest) = rest.split_once(' ')?;
            let rest = rest.strip_prefix("weight=")?;
            let (weight, title) = rest.split_once(' ')?;
            let title = title.strip_prefix("title=")?;
            Some(ParsedJob {
                module: module.to_string(),
                destructive: parse_bool(destructive)?,
                weight: parse_uint(weight)? as u32,
                title: unquote_json_str(title)?,
            })
        })();
        match parsed {
            Some(j) => out.push(j),
            None => refusals.push(refusal(
                "manifest-malformed-job",
                format!("job line does not match the sealed grammar: {line:?}"),
            )),
        }
    }
    out
}

fn parse_files(lines: &[&str], refusals: &mut Vec<Refusal>) -> Vec<ParsedFile> {
    let mut out = Vec::new();
    for line in lines {
        // <json path> mode=<octal> bytes=<n> sha256=<hex>
        let parsed = (|| {
            let (path_json, rest) = line.rsplit_once(" mode=")?;
            let (mode, rest) = rest.split_once(" bytes=")?;
            let (bytes, sha) = rest.split_once(" sha256=")?;
            Some(ParsedFile {
                path: unquote_json_str(path_json)?,
                mode: mode.to_string(),
                bytes: parse_uint(bytes)?,
                sha256_hex: sha.to_string(),
            })
        })();
        match parsed {
            Some(f) => out.push(f),
            None => refusals.push(refusal(
                "manifest-malformed-file",
                format!("file line does not match the sealed grammar: {line:?}"),
            )),
        }
    }
    out
}

/// Structural rules re-run helper-side: job allowlist/order/
/// flags, partition geometry, generated-file containment.
fn validate_structure(m: &ParsedManifest, refusals: &mut Vec<Refusal>) {
    // Jobs: known modules, helper's destructive flags, table
    // order, required core, sealed destructive count.
    let mut last_rank: Option<usize> = None;
    for job in &m.jobs {
        match JOB_TABLE.iter().position(|(name, _)| *name == job.module) {
            None => refusals.push(refusal(
                "job-not-allowlisted",
                format!("job module {:?} is not in the helper allowlist", job.module),
            )),
            Some(rank) => {
                if JOB_TABLE[rank].1 != job.destructive {
                    refusals.push(refusal(
                        "job-destructive-flag",
                        format!(
                            "job {} declares destructive={} but the helper table says {}",
                            job.module, job.destructive, JOB_TABLE[rank].1
                        ),
                    ));
                }
                if last_rank.is_some_and(|last| rank <= last) {
                    refusals.push(refusal(
                        "job-order",
                        format!("job {} is out of allowlist order or duplicated", job.module),
                    ));
                }
                last_rank = Some(rank);
            }
        }
    }
    for required in REQUIRED_JOBS {
        if !m.jobs.iter().any(|j| j.module == *required) {
            refusals.push(refusal(
                "job-missing",
                format!("required job {required} is absent from the plan"),
            ));
        }
    }
    let destructive = m.jobs.iter().filter(|j| j.destructive).count();
    if destructive != m.destructive_jobs {
        refusals.push(refusal(
            "destructive-count",
            format!(
                "manifest seals destructive_jobs={} but lists {destructive} destructive jobs",
                m.destructive_jobs
            ),
        ));
    }
    if m.encrypt_root && !m.jobs.iter().any(|j| j.module == "luks") {
        refusals.push(refusal(
            "plan-inconsistent",
            "encrypt_root is set but no luks job is planned".into(),
        ));
    }

    // Partitions: geometry inside the sealed disk size, no
    // overlaps, no duplicate mounts, root present.
    let disk_mib = u64::from(m.disk_size_gib) * 1024;
    let mut mounts: Vec<&str> = Vec::new();
    let mut spans: Vec<(u64, u64, &str)> = Vec::new();
    for p in &m.partitions {
        if mounts.contains(&p.mount.as_str()) {
            refusals.push(refusal(
                "partition-duplicate-mount",
                format!("mount {} appears twice in the layout", p.mount),
            ));
        }
        mounts.push(&p.mount);
        if let Some(start) = p.start_mib {
            let end = start.saturating_add(p.size_mib);
            if end > disk_mib {
                refusals.push(refusal(
                    "partition-geometry",
                    format!(
                        "partition {} ends at {end} MiB, beyond the {} GiB disk",
                        p.device, m.disk_size_gib
                    ),
                ));
            }
            for (s, e, other) in &spans {
                if start < *e && *s < end {
                    refusals.push(refusal(
                        "partition-overlap",
                        format!("partitions {} and {other} overlap", p.device),
                    ));
                }
            }
            spans.push((start, end, &p.device));
        }
    }
    if !mounts.contains(&"/") {
        refusals.push(refusal(
            "partition-no-root",
            "layout has no root (/) partition".into(),
        ));
    }

    // Files: contained relative paths under the target root,
    // sane modes, sealed hashes, bounded sizes, no duplicates.
    let mut seen: Vec<&str> = Vec::new();
    for f in &m.files {
        if seen.contains(&f.path.as_str()) {
            refusals.push(refusal(
                "file-duplicate",
                format!("generated file {:?} appears twice", f.path),
            ));
        }
        seen.push(&f.path);
        let bare = f
            .path
            .strip_suffix(" (append)")
            .or_else(|| f.path.strip_suffix(" (symlink)"))
            .unwrap_or(&f.path);
        let contained = !bare.is_empty()
            && !bare.starts_with('/')
            && !bare.contains('\\')
            && bare
                .split('/')
                .all(|c| !c.is_empty() && c != "." && c != "..");
        if !contained {
            refusals.push(refusal(
                "file-path-escape",
                format!(
                    "generated file path {:?} escapes the target mount root",
                    f.path
                ),
            ));
        }
        if f.mode.len() != 4 || !f.mode.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
            refusals.push(refusal(
                "file-mode",
                format!(
                    "generated file {:?} has non-octal mode {:?}",
                    f.path, f.mode
                ),
            ));
        }
        if !is_hex64(&f.sha256_hex) {
            refusals.push(refusal(
                "file-hash",
                format!("generated file {:?} has a malformed sha256", f.path),
            ));
        }
        if f.bytes > MAX_FILE_BYTES {
            refusals.push(refusal(
                "file-oversized",
                format!(
                    "generated file {:?} seals {} bytes, over the {MAX_FILE_BYTES} cap",
                    f.path, f.bytes
                ),
            ));
        }
    }
}

/// Envelope binding only: typed confirmation, approved
/// digest, boot-medium and size-floor manifest facts. The
/// sandbox executor uses this (its image is not the probed
/// disk); real execution additionally requires the probe
/// identity check in `validate_request`.
pub fn validate_binding(req: &HelperRequest, manifest: &ParsedManifest) -> Vec<Refusal> {
    let mut refusals = Vec::new();
    if req.typed_device != manifest.disk_device {
        refusals.push(refusal(
            "typed-confirmation-mismatch",
            format!(
                "typed confirmation {:?} does not match target {} exactly",
                req.typed_device, manifest.disk_device
            ),
        ));
    }
    if req.approved_digest != manifest.digest_hex {
        refusals.push(refusal(
            "digest-mismatch",
            "approved digest does not match the sealed manifest; review the plan again".into(),
        ));
    }
    if manifest.disk_is_boot_medium {
        refusals.push(refusal(
            "boot-medium",
            format!("{} is marked as the live boot medium", manifest.disk_device),
        ));
    }
    if manifest.disk_size_gib < MIN_DISK_GIB {
        refusals.push(refusal(
            "disk-too-small",
            format!(
                "target is {} GiB, below the {MIN_DISK_GIB} GiB floor",
                manifest.disk_size_gib
            ),
        ));
    }
    refusals
}

/// Full helper validation: envelope binding (typed device +
/// approved digest) and target re-probe identity/refusals.
/// `probed` is the helper's own probe result, never GUI data.
pub fn validate_request(
    req: &HelperRequest,
    manifest: &ParsedManifest,
    probed: &[ProbedDisk],
) -> Vec<Refusal> {
    let mut refusals = validate_binding(req, manifest);
    match probed
        .iter()
        .find(|d| d.disk.device == manifest.disk_device)
    {
        None => refusals.push(refusal(
            "target-unprobed",
            format!(
                "{} was not found by the helper's own probe; identity cannot be established",
                manifest.disk_device
            ),
        )),
        Some(found) => {
            let d = &found.disk;
            if d.model != manifest.disk_model
                || d.size_gib != manifest.disk_size_gib
                || d.removable != manifest.disk_removable
            {
                refusals.push(refusal(
                    "target-identity-mismatch",
                    format!(
                        "probed target (model {:?}, {} GiB, removable {}) does not match the \
                         sealed plan (model {:?}, {} GiB, removable {}); the disk may have \
                         been swapped since approval",
                        d.model,
                        d.size_gib,
                        d.removable,
                        manifest.disk_model,
                        manifest.disk_size_gib,
                        manifest.disk_removable
                    ),
                ));
            }
            for r in &found.refusals {
                let code = match r {
                    TargetRefusal::BootMedium => "boot-medium",
                    TargetRefusal::HostsRunningRoot => "hosts-running-root",
                    TargetRefusal::HasMountedPartitions(_) => "target-mounted",
                    TargetRefusal::VirtualDevice => "virtual-device",
                    TargetRefusal::UnknownSize => "unknown-size",
                };
                refusals.push(refusal(code, r.describe()));
            }
        }
    }
    refusals
}

/// Gates that still refuse destructive execution after a plan
/// validates. Enumerated, never silent.
pub fn execution_gate_refusals() -> Vec<Refusal> {
    vec![
        refusal(
            "qemu-gate",
            "QEMU install-to-virtual-disk test has not passed (gate 3)".into(),
        ),
        refusal(
            "hardware-gate",
            "real-hardware install test has not passed (gate 5)".into(),
        ),
        refusal(
            "prototype-build",
            "this is a prototype build: destructive execution is refused in code".into(),
        ),
    ]
}

/// One structured progress event line. The GUI renders; it
/// cannot steer. Codes are stable and machine-readable.
pub fn event_line(kind: &str, fields: &[(&str, &str)]) -> String {
    let mut out = format!("event={kind}");
    for (k, v) in fields {
        // Values are helper-generated (codes, digests, device
        // nodes); refuse anything that could forge a field.
        let clean: String = v
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "/._:-".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        out.push_str(&format!(" {k}={clean}"));
    }
    out.push('\n');
    out
}

/// Audit record for one helper invocation. Secrets are never
/// part of a request, so never part of the log.
pub fn audit_line(
    timestamp: &str,
    helper_uid: Option<u32>,
    peer: Option<&PeerCred>,
    manifest: Option<&ParsedManifest>,
    verdict: &str,
    refusals: &[Refusal],
) -> String {
    let digest = manifest.map(|m| m.digest_hex.as_str()).unwrap_or("-");
    let device = manifest.map(|m| m.disk_device.as_str()).unwrap_or("-");
    let codes: Vec<&str> = refusals.iter().map(|r| r.code).collect();
    format!(
        "ts={} helper_uid={} peer_uid={} peer_pid={} digest_sha256={} target={} verdict={} refusals={}\n",
        timestamp,
        helper_uid
            .map(|u| u.to_string())
            .unwrap_or_else(|| "-".into()),
        peer.map(|p| p.uid.to_string())
            .unwrap_or_else(|| "-".into()),
        peer.and_then(|p| p.pid)
            .map(|p| p.to_string())
            .unwrap_or_else(|| "-".into()),
        digest,
        device,
        verdict,
        if codes.is_empty() {
            "-".to_string()
        } else {
            codes.join(",")
        }
    )
}

/// Append one audit line. The log is append-only evidence:
/// symlinked parent components or a symlinked/non-regular log
/// file refuse instead of redirecting the record.
pub fn append_audit_log(path: &Path, line: &str) -> Result<(), String> {
    use std::io::Write;
    refuse_symlinked_dir_components(path)?;
    let mut opts = std::fs::OpenOptions::new();
    opts.append(true).create(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        const O_NOFOLLOW: i32 = 0o400000;
        opts.custom_flags(O_NOFOLLOW).mode(0o600);
    }
    let mut file = opts
        .open(path)
        .map_err(|e| format!("audit log {}: {e}", path.display()))?;
    if !file
        .metadata()
        .map_err(|e| format!("audit log {}: {e}", path.display()))?
        .is_file()
    {
        return Err(format!(
            "audit log {} is not a regular file",
            path.display()
        ));
    }
    file.write_all(line.as_bytes())
        .map_err(|e| format!("audit log {}: {e}", path.display()))
}

/// Every existing parent component of `path` must be a plain
/// directory, not a symlink (macOS canonical /tmp, /var, /etc
/// links exempt, as elsewhere in this crate's guards).
pub fn refuse_symlinked_dir_components(path: &Path) -> Result<(), String> {
    let mut current = std::path::PathBuf::new();
    let components: Vec<_> = path.components().collect();
    for (i, component) in components.iter().enumerate() {
        current.push(component.as_os_str());
        if i + 1 == components.len() {
            break; // the file itself is checked by the open
        }
        if let Ok(md) = std::fs::symlink_metadata(&current) {
            if md.file_type().is_symlink() {
                let canonical_macos = cfg!(target_os = "macos")
                    && matches!(current.to_str(), Some("/tmp" | "/var" | "/etc"));
                if !canonical_macos {
                    return Err(format!(
                        "refusing symlinked directory component {}",
                        current.display()
                    ));
                }
            } else if !md.is_dir() {
                return Err(format!(
                    "path component {} is not a directory",
                    current.display()
                ));
            }
        }
    }
    Ok(())
}

/// Kernel-reported credentials of the process on the other
/// end of the helper's Unix socket (SO_PEERCRED). The kernel
/// fills these in at connect time; the peer cannot forge
/// them, unlike anything inside the request text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerCred {
    pub pid: Option<i32>,
    pub uid: u32,
    pub gid: u32,
}

/// Who may talk to the helper over its socket. Under polkit
/// the helper runs as root and the GUI peer is the desktop
/// user polkit authorised: that uid reaches the helper as
/// `PKEXEC_UID` in its own environment (set by pkexec, not
/// forgeable by the peer) or an explicit `--allow-uid` from
/// the launcher; when an allow-uid is known the peer must
/// match it exactly. With neither, only root or the helper's
/// own uid may connect (same-user development, tests, and a
/// root-run live-session GUI). A peer outside the policy is
/// refused before its request is read.
pub fn peer_policy_refusal(
    peer: &PeerCred,
    helper_uid: Option<u32>,
    allow_uid: Option<u32>,
) -> Option<Refusal> {
    let allowed = match allow_uid {
        Some(uid) => peer.uid == uid,
        None => peer.uid == 0 || Some(peer.uid) == helper_uid,
    };
    if allowed {
        None
    } else {
        Some(refusal(
            "peer-not-allowed",
            format!(
                "socket peer uid {} is not the authorised user; refusing before reading the request",
                peer.uid
            ),
        ))
    }
}

/// Secrets (the LUKS passphrase today) never travel in the
/// manifest, the request envelope, events, or the audit log.
/// They arrive on a separate inherited file descriptor the
/// GUI creates for this one invocation (`--secret-fd`), are
/// held only in memory, and are overwritten on drop.
pub const MAX_SECRET_BYTES: usize = 4096;

#[derive(PartialEq, Eq)]
pub struct Secret(Vec<u8>);

impl Secret {
    /// Validate raw secret bytes: non-empty, bounded, one
    /// line (a single trailing newline is stripped), no NUL.
    /// The bytes themselves are never echoed in errors.
    pub fn from_bytes(mut bytes: Vec<u8>) -> Result<Secret, String> {
        if bytes.last() == Some(&b'\n') {
            bytes.pop();
            if bytes.last() == Some(&b'\r') {
                bytes.pop();
            }
        }
        if bytes.is_empty() {
            return Err("secret is empty".into());
        }
        if bytes.len() > MAX_SECRET_BYTES {
            return Err(format!("secret exceeds {MAX_SECRET_BYTES} bytes"));
        }
        if bytes.contains(&0) || bytes.contains(&b'\n') || bytes.contains(&b'\r') {
            return Err("secret must be a single line without NUL bytes".into());
        }
        Ok(Secret(bytes))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Raw bytes for the one legitimate consumer: the GUI
    /// client writing them to the helper's inherited secret
    /// pipe. Crate-internal so no other surface can read a
    /// secret back out.
    pub(crate) fn expose(&self) -> &[u8] {
        &self.0
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Secret(<{} bytes, redacted>)", self.0.len())
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        for b in &mut self.0 {
            *b = 0;
        }
        std::hint::black_box(&self.0);
    }
}

/// Whether the plan needs a secret at execution time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SecretRequirement {
    None,
    LuksPassphrase,
}

pub fn secret_requirement(manifest: &ParsedManifest) -> SecretRequirement {
    if manifest.encrypt_root || manifest.jobs.iter().any(|j| j.module == "luks") {
        SecretRequirement::LuksPassphrase
    } else {
        SecretRequirement::None
    }
}

/// Presence rules, checked once the manifest is parsed: an
/// execution that needs a secret refuses without one
/// (`secret-missing`, fail closed before any gate opens),
/// and a secret supplied for a plan that does not need one
/// refuses too (`secret-unexpected`) — the helper never
/// accepts secret material it has no use for. Validation
/// without a secret is allowed (the caller is told one will
/// be required); validation with one checks its shape only.
pub fn secret_presence_refusal(
    manifest: &ParsedManifest,
    supplied: bool,
    executing: bool,
) -> Option<Refusal> {
    match (secret_requirement(manifest), supplied, executing) {
        (SecretRequirement::LuksPassphrase, false, true) => Some(refusal(
            "secret-missing",
            "plan encrypts the root filesystem but no secret was supplied on --secret-fd".into(),
        )),
        (SecretRequirement::None, true, _) => Some(refusal(
            "secret-unexpected",
            "a secret was supplied but this plan does not encrypt the root filesystem".into(),
        )),
        _ => None,
    }
}

/// Digest of a manifest body, for callers sealing test
/// fixtures the same way `build_manifest` does.
pub fn seal_body(body: &str) -> String {
    format!("{body}digest_sha256={}\n", sha256_hex(body.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manifest::build_manifest;
    use crate::model::{Disk, InstallerState};

    fn ready() -> InstallerState {
        let mut s = InstallerState::demo();
        s.erase_acknowledged = true;
        s
    }

    fn sealed() -> (String, String, String) {
        let m = build_manifest(&ready()).unwrap();
        (m.render_text(), m.digest_hex.clone(), m.disk_device.clone())
    }

    fn probed_matching() -> Vec<ProbedDisk> {
        let m = build_manifest(&ready()).unwrap();
        vec![ProbedDisk {
            disk: Disk {
                device: m.disk_device.clone(),
                model: m.disk_model.clone(),
                size_gib: m.disk_size_gib,
                removable: m.disk_removable,
                is_boot_medium: false,
                refusal: None,
                partitions: Vec::new(),
            },
            refusals: Vec::new(),
        }]
    }

    fn request(text: &str, digest: &str, device: &str) -> HelperRequest {
        HelperRequest {
            typed_device: device.to_string(),
            approved_digest: digest.to_string(),
            manifest_text: text.to_string(),
        }
    }

    fn reseal(text: &str, from: &str, to: &str) -> String {
        let body = text.split("digest_sha256=").next().unwrap();
        seal_body(&body.replace(from, to))
    }

    #[test]
    fn sealed_manifest_parses_and_validates_against_matching_probe() {
        let (text, digest, device) = sealed();
        let parsed = parse_manifest(&text).unwrap();
        assert_eq!(parsed.digest_hex, digest);
        assert_eq!(parsed.disk_device, device);
        assert!(!parsed.jobs.is_empty() && !parsed.files.is_empty());
        let req = request(&text, &digest, &device);
        assert!(validate_request(&req, &parsed, &probed_matching()).is_empty());
        // Envelope round-trips.
        assert_eq!(parse_request(&render_request(&req)).unwrap(), req);
    }

    #[test]
    fn tampered_or_resealed_hostile_manifests_refuse() {
        let (text, _, _) = sealed();
        // Plain tamper: digest no longer seals.
        let tampered = text.replace("erase-disk", "alongside");
        assert_eq!(
            parse_manifest(&tampered).unwrap_err()[0].code,
            "manifest-digest"
        );
        // Resealed with an unknown key: parser still refuses.
        let body = text.split("digest_sha256=").next().unwrap();
        let hostile = seal_body(&format!("{body}evil=\"x\"\n"));
        assert!(parse_manifest(&hostile)
            .unwrap_err()
            .iter()
            .any(|r| r.code == "manifest-unknown-key"));
        // Resealed duplicate scalar refuses.
        let dup = seal_body(&format!("{body}mode=\"manual\"\n"));
        assert!(parse_manifest(&dup)
            .unwrap_err()
            .iter()
            .any(|r| r.code == "manifest-duplicate-key"));
        // Resealed destructive-flag flip refuses against the table.
        let flipped = reseal(
            &text,
            "partition destructive=true",
            "partition destructive=false",
        );
        assert!(parse_manifest(&flipped)
            .unwrap_err()
            .iter()
            .any(|r| r.code == "job-destructive-flag"));
        // Resealed unknown job module refuses.
        let unknown = reseal(&text, "job=mount ", "job=shell ");
        assert!(parse_manifest(&unknown)
            .unwrap_err()
            .iter()
            .any(|r| r.code == "job-not-allowlisted"));
        // Resealed file-path escape refuses.
        let escape = reseal(&text, "\"etc/fstab\"", "\"../etc/fstab\"");
        assert!(parse_manifest(&escape)
            .unwrap_err()
            .iter()
            .any(|r| r.code == "file-path-escape"));
    }

    #[test]
    fn binding_and_probe_refusals_enumerate() {
        let (text, digest, device) = sealed();
        let parsed = parse_manifest(&text).unwrap();
        // Typed mismatch + approved mismatch + unprobed.
        let req = request(&text, &"0".repeat(64), "/dev/sdz");
        let codes: Vec<&str> = validate_request(&req, &parsed, &[])
            .iter()
            .map(|r| r.code)
            .collect();
        assert!(codes.contains(&"typed-confirmation-mismatch"), "{codes:?}");
        assert!(codes.contains(&"digest-mismatch"), "{codes:?}");
        assert!(codes.contains(&"target-unprobed"), "{codes:?}");
        // Identity mismatch: disk swapped since approval.
        let mut probed = probed_matching();
        probed[0].disk.size_gib += 1;
        let req = request(&text, &digest, &device);
        assert!(validate_request(&req, &parsed, &probed)
            .iter()
            .any(|r| r.code == "target-identity-mismatch"));
        // Probe refusals map through with stable codes.
        let mut probed = probed_matching();
        probed[0].refusals = vec![
            TargetRefusal::BootMedium,
            TargetRefusal::HasMountedPartitions(vec!["nvme0n1p2".into()]),
        ];
        let codes: Vec<&str> = validate_request(&req, &parsed, &probed)
            .iter()
            .map(|r| r.code)
            .collect();
        assert!(codes.contains(&"boot-medium"), "{codes:?}");
        assert!(codes.contains(&"target-mounted"), "{codes:?}");
    }

    #[test]
    fn request_envelope_is_strict_and_bounded() {
        let (text, digest, device) = sealed();
        let req = request(&text, &digest, &device);
        let good = render_request(&req);
        assert!(parse_request(&good).is_ok());
        assert!(parse_request(&good.replace("schema=1", "schema=2")).is_err());
        assert!(parse_request(&format!("{good}extra=1\n")).is_err());
        assert!(parse_request(&good.replace("manifest_end\n", "")).is_err());
        let dup = good.replace(
            "approved_digest=",
            &format!("typed_device={device}\napproved_digest="),
        );
        assert!(parse_request(&dup).is_err());
        assert!(parse_request(&"x".repeat(MAX_REQUEST_BYTES + 1)).is_err());
    }

    #[test]
    fn audit_log_appends_and_refuses_symlink_redirect() {
        let dir = std::env::temp_dir().join(format!("crabby-helper-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let log = dir.join("helper.log");
        append_audit_log(&log, "one\n").unwrap();
        append_audit_log(&log, "two\n").unwrap();
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "one\ntwo\n");
        #[cfg(unix)]
        {
            let victim = dir.join("victim.log");
            std::fs::write(&victim, "keep\n").unwrap();
            let link = dir.join("link.log");
            std::os::unix::fs::symlink(&victim, &link).unwrap();
            assert!(append_audit_log(&link, "evil\n").is_err());
            assert_eq!(std::fs::read_to_string(&victim).unwrap(), "keep\n");
            let real_dir = dir.join("real");
            std::fs::create_dir_all(&real_dir).unwrap();
            let dir_link = dir.join("dirlink");
            std::os::unix::fs::symlink(&real_dir, &dir_link).unwrap();
            assert!(append_audit_log(&dir_link.join("helper.log"), "evil\n").is_err());
            assert!(!real_dir.join("helper.log").exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn events_and_audit_never_carry_secrets_or_forged_fields() {
        let line = event_line("refused", &[("code", "boot-medium"), ("x", "a b=c\nd")]);
        assert_eq!(line, "event=refused code=boot-medium x=a_b_c_d\n");
        let peer = PeerCred {
            pid: Some(4242),
            uid: 1000,
            gid: 1000,
        };
        let audit = audit_line(
            "123",
            Some(0),
            Some(&peer),
            None,
            "refused",
            &execution_gate_refusals(),
        );
        assert!(audit.contains("peer_uid=1000 peer_pid=4242"));
        assert!(audit.contains("verdict=refused"));
        assert!(audit.contains("qemu-gate,hardware-gate,prototype-build"));
    }

    #[test]
    fn peer_policy_matrix() {
        let peer = |uid| PeerCred {
            pid: Some(1),
            uid,
            gid: uid,
        };
        // Polkit shape: helper root, authorised desktop user.
        assert!(peer_policy_refusal(&peer(1000), Some(0), Some(1000)).is_none());
        // Explicit allow-uid is exact: even root must match it.
        assert!(peer_policy_refusal(&peer(0), Some(0), Some(1000)).is_some());
        let r = peer_policy_refusal(&peer(1001), Some(0), Some(1000)).unwrap();
        assert_eq!(r.code, "peer-not-allowed");
        // No allow-uid: root or the helper's own uid only.
        assert!(peer_policy_refusal(&peer(0), Some(0), None).is_none());
        assert!(peer_policy_refusal(&peer(1000), Some(1000), None).is_none());
        assert!(peer_policy_refusal(&peer(1000), Some(0), None).is_some());
        assert!(peer_policy_refusal(&peer(1000), None, None).is_some());
    }

    #[test]
    fn secret_shape_and_presence_rules() {
        assert_eq!(Secret::from_bytes(b"hunter2\n".to_vec()).unwrap().len(), 7);
        assert_eq!(
            Secret::from_bytes(b"hunter2\r\n".to_vec()).unwrap().len(),
            7
        );
        assert!(Secret::from_bytes(Vec::new()).is_err());
        assert!(Secret::from_bytes(b"\n".to_vec()).is_err());
        assert!(Secret::from_bytes(vec![b'x'; MAX_SECRET_BYTES + 1]).is_err());
        assert!(Secret::from_bytes(b"two\nlines".to_vec()).is_err());
        assert!(Secret::from_bytes(b"nul\0byte".to_vec()).is_err());
        let secret = Secret::from_bytes(b"hunter2".to_vec()).unwrap();
        assert!(!format!("{secret:?}").contains("hunter2"));

        let (text, _, _) = sealed();
        let mut manifest = parse_manifest(&text).unwrap();
        manifest.encrypt_root = false;
        manifest.jobs.retain(|j| j.module != "luks");
        assert_eq!(secret_requirement(&manifest), SecretRequirement::None);
        assert!(secret_presence_refusal(&manifest, false, true).is_none());
        let r = secret_presence_refusal(&manifest, true, false).unwrap();
        assert_eq!(r.code, "secret-unexpected");

        manifest.encrypt_root = true;
        assert_eq!(
            secret_requirement(&manifest),
            SecretRequirement::LuksPassphrase
        );
        // Validation may proceed without the secret; execution may not.
        assert!(secret_presence_refusal(&manifest, false, false).is_none());
        let r = secret_presence_refusal(&manifest, false, true).unwrap();
        assert_eq!(r.code, "secret-missing");
        assert!(secret_presence_refusal(&manifest, true, true).is_none());
    }
}
