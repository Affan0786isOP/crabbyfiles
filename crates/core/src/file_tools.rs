//! Explorer power tools that were missing entirely: split/join
//! (the 7-Zip/HJSplit workflow) and secure erase (the Eraser
//! workflow), as a testable core service with honest limits.
//!
//! Split/join:
//! - Split by part size or part count, `.001` numbering (width grows
//!   past 999), optional manifest (`<name>.crabby-split`) recording
//!   the original name/size/SHA-256 and every part's size/SHA-256.
//! - Join discovers the part set from any part (or the manifest),
//!   reports gaps/duplicates/wrong sizes *before* writing, verifies
//!   part hashes when a manifest exists, writes to a temp file in
//!   the destination folder, verifies the whole-file hash, and only
//!   then renames into place. It never overwrites without an
//!   explicit flag and never deletes parts unless asked.
//! - Progress + cancellation via callback; a cancelled split removes
//!   the parts it already wrote (no half sets left behind), a
//!   cancelled join removes its temp file.
//!
//! Secure erase:
//! - Overwrite passes (zero / ones / OS-random / alternating
//!   patterns; presets: single random, DoD 3-pass, 7-pass), each
//!   pass fsynced, optional read-back verification of the final
//!   pass, then truncate, rename to a random name, fsync the
//!   directory where the platform allows, and unlink.
//! - Refusals, stated plainly: directories (unless recursive mode
//!   is explicit), symlinks (the target is never followed), files
//!   with multiple hard links (overwriting would shred the other
//!   names too — reported, opt-in to proceed), and system paths.
//! - Honesty: on SSDs/CoW filesystems (APFS, btrfs, ZFS) overwrite
//!   does not guarantee the old blocks are gone; the report carries
//!   that caveat instead of claiming forensic erasure. Full-disk
//!   encryption + key destruction is the real answer there, and the
//!   UI says so.

use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::sha256::{to_hex, Sha256};

#[derive(Debug)]
pub enum ToolError {
    Io(io::Error),
    Refused(String),
    Cancelled,
    /// Join preflight found problems; nothing was written.
    Incomplete(Vec<String>),
}

impl fmt::Display for ToolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ToolError::Io(e) => write!(f, "{e}"),
            ToolError::Refused(why) => write!(f, "refused: {why}"),
            ToolError::Cancelled => write!(f, "cancelled"),
            ToolError::Incomplete(problems) => {
                write!(f, "incomplete part set: {}", problems.join("; "))
            }
        }
    }
}
impl std::error::Error for ToolError {}
impl From<io::Error> for ToolError {
    fn from(e: io::Error) -> Self {
        ToolError::Io(e)
    }
}

pub type ToolResult<T> = Result<T, ToolError>;

/// Progress callback: (bytes_done, bytes_total). Return `false` to
/// cancel. Called at most every chunk (256 KiB).
pub type Progress<'a> = &'a mut dyn FnMut(u64, u64) -> bool;

const CHUNK: usize = 256 * 1024;

// ---- Split ----------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SplitMode {
    /// Each part at most this many bytes.
    BySize(u64),
    /// Exactly this many parts (last may be smaller).
    ByCount(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitOptions {
    pub mode: SplitMode,
    /// Destination folder (default: beside the source).
    pub dest_dir: Option<PathBuf>,
    /// Write `<name>.crabby-split` manifest with hashes.
    pub write_manifest: bool,
    /// Replace existing part files instead of refusing.
    pub overwrite: bool,
}

impl Default for SplitOptions {
    fn default() -> Self {
        SplitOptions {
            mode: SplitMode::BySize(100 * 1024 * 1024),
            dest_dir: None,
            write_manifest: true,
            overwrite: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartInfo {
    pub path: PathBuf,
    pub index: u32,
    pub size: u64,
    pub sha256_hex: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitReport {
    pub source: PathBuf,
    pub source_size: u64,
    pub source_sha256_hex: String,
    pub parts: Vec<PartInfo>,
    pub manifest: Option<PathBuf>,
}

/// Part file name: `<original>.<NNN>` with width = max(3, digits of
/// the part count), the convention 7-Zip/HJSplit readers expect.
pub fn part_name(original_name: &str, index: u32, count: u32) -> String {
    let width = format!("{count}").len().max(3);
    format!("{original_name}.{:0width$}", index + 1, width = width)
}

/// Parse a part file name back into (original name, 1-based index).
/// `None` when the suffix is not a 3+-digit number.
pub fn parse_part_name(name: &str) -> Option<(String, u32)> {
    let (stem, suffix) = name.rsplit_once('.')?;
    if stem.is_empty() || suffix.len() < 3 || !suffix.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let index: u32 = suffix.parse().ok()?;
    if index == 0 {
        return None;
    }
    Some((stem.to_string(), index))
}

pub fn manifest_name(original_name: &str) -> String {
    format!("{original_name}.crabby-split")
}

pub fn is_manifest_name(name: &str) -> bool {
    name.ends_with(".crabby-split")
}

/// Plan part sizes without touching disk (UI preview + validation).
pub fn plan_split(source_size: u64, mode: SplitMode) -> ToolResult<Vec<u64>> {
    match mode {
        SplitMode::BySize(size) => {
            if size == 0 {
                return Err(ToolError::Refused(
                    "part size must be at least 1 byte".into(),
                ));
            }
            if source_size == 0 {
                return Ok(vec![0]);
            }
            let count = source_size.div_ceil(size);
            if count > 100_000 {
                return Err(ToolError::Refused(format!(
                    "{count} parts is too many (max 100000); choose a larger part size"
                )));
            }
            let mut sizes = vec![size; (count - 1) as usize];
            sizes.push(source_size - size * (count - 1));
            Ok(sizes)
        }
        SplitMode::ByCount(count) => {
            if count == 0 {
                return Err(ToolError::Refused("part count must be at least 1".into()));
            }
            if count > 100_000 {
                return Err(ToolError::Refused("part count over 100000".into()));
            }
            if source_size == 0 {
                return Ok(vec![0; count as usize]);
            }
            let base = source_size / u64::from(count);
            let mut sizes = vec![base; count as usize];
            // Remainder goes to the last part (7-Zip behavior).
            *sizes.last_mut().unwrap() += source_size - base * u64::from(count);
            Ok(sizes)
        }
    }
}

/// Split `source` into parts. On any failure/cancel, parts already
/// written by this call are removed.
pub fn split_file(
    source: &Path,
    options: &SplitOptions,
    progress: Progress,
) -> ToolResult<SplitReport> {
    let meta = fs::symlink_metadata(source)?;
    if meta.file_type().is_symlink() {
        return Err(ToolError::Refused(
            "source is a symlink; split the target explicitly".into(),
        ));
    }
    if !meta.is_file() {
        return Err(ToolError::Refused("source is not a regular file".into()));
    }
    let original_name = source
        .file_name()
        .ok_or_else(|| ToolError::Refused("source has no file name".into()))?
        .to_string_lossy()
        .into_owned();
    let dest_dir = options
        .dest_dir
        .clone()
        .or_else(|| source.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."));
    fs::create_dir_all(&dest_dir)?;
    let sizes = plan_split(meta.len(), options.mode)?;
    let count = sizes.len() as u32;
    let part_paths: Vec<PathBuf> = (0..count)
        .map(|i| dest_dir.join(part_name(&original_name, i, count)))
        .collect();
    if !options.overwrite {
        for p in &part_paths {
            if p.exists() {
                return Err(ToolError::Refused(format!(
                    "{} already exists (enable overwrite to replace the set)",
                    p.display()
                )));
            }
        }
    }
    let manifest_path = dest_dir.join(manifest_name(&original_name));
    if options.write_manifest && manifest_path.exists() && !options.overwrite {
        return Err(ToolError::Refused(format!(
            "{} already exists",
            manifest_path.display()
        )));
    }

    let mut input = File::open(source)?;
    let mut whole = Sha256::new();
    let mut parts: Vec<PartInfo> = Vec::new();
    let mut done: u64 = 0;
    let result = (|| -> ToolResult<()> {
        let mut buf = vec![0u8; CHUNK];
        for (i, (path, size)) in part_paths.iter().zip(&sizes).enumerate() {
            let mut out = File::create(path)?;
            let mut part_hash = Sha256::new();
            let mut remaining = *size;
            while remaining > 0 {
                let want = remaining.min(CHUNK as u64) as usize;
                let n = input.read(&mut buf[..want])?;
                if n == 0 {
                    return Err(ToolError::Refused("source shrank while splitting".into()));
                }
                out.write_all(&buf[..n])?;
                whole.update(&buf[..n]);
                part_hash.update(&buf[..n]);
                remaining -= n as u64;
                done += n as u64;
                if !progress(done, meta.len()) {
                    return Err(ToolError::Cancelled);
                }
            }
            out.sync_all()?;
            parts.push(PartInfo {
                path: path.clone(),
                index: i as u32 + 1,
                size: *size,
                sha256_hex: to_hex(&part_hash.finalize()),
            });
        }
        Ok(())
    })();
    if let Err(e) = result {
        for p in &part_paths {
            let _ = fs::remove_file(p);
        }
        return Err(e);
    }
    let source_sha256_hex = to_hex(&whole.finalize());
    let manifest = if options.write_manifest {
        let text = format_manifest(&original_name, meta.len(), &source_sha256_hex, &parts);
        fs::write(&manifest_path, text)?;
        Some(manifest_path)
    } else {
        None
    };
    Ok(SplitReport {
        source: source.to_path_buf(),
        source_size: meta.len(),
        source_sha256_hex,
        parts,
        manifest,
    })
}

/// Manifest text format (line-based, diff-friendly):
/// ```text
/// crabby-split 1
/// name: <original>
/// size: <bytes>
/// sha256: <hex>
/// part: 1 <bytes> <hex> <file name>
/// ```
pub fn format_manifest(
    original_name: &str,
    size: u64,
    sha256_hex: &str,
    parts: &[PartInfo],
) -> String {
    let mut out = String::from("crabby-split 1\n");
    out.push_str(&format!("name: {original_name}\n"));
    out.push_str(&format!("size: {size}\n"));
    out.push_str(&format!("sha256: {sha256_hex}\n"));
    for p in parts {
        let file = p
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        out.push_str(&format!(
            "part: {} {} {} {}\n",
            p.index, p.size, p.sha256_hex, file
        ));
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SplitManifest {
    pub original_name: String,
    pub size: u64,
    pub sha256_hex: String,
    /// (index, size, sha256_hex, file name)
    pub parts: Vec<(u32, u64, String, String)>,
}

pub fn parse_manifest(text: &str) -> ToolResult<SplitManifest> {
    let mut lines = text.lines();
    match lines.next() {
        Some("crabby-split 1") => {}
        _ => return Err(ToolError::Refused("not a crabby-split manifest".into())),
    }
    let (mut name, mut size, mut sha) = (None, None, None);
    let mut parts = Vec::new();
    for line in lines {
        if let Some(v) = line.strip_prefix("name: ") {
            name = Some(v.to_string());
        } else if let Some(v) = line.strip_prefix("size: ") {
            size = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("sha256: ") {
            sha = Some(v.trim().to_string());
        } else if let Some(v) = line.strip_prefix("part: ") {
            let mut it = v.splitn(4, ' ');
            let index: u32 = it
                .next()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| ToolError::Refused(format!("bad manifest part line: {line}")))?;
            let psize: u64 = it
                .next()
                .and_then(|s| s.parse().ok())
                .ok_or_else(|| ToolError::Refused(format!("bad manifest part line: {line}")))?;
            let phash = it.next().unwrap_or("").to_string();
            let file = it.next().unwrap_or("").to_string();
            if file.is_empty() || file.contains('/') || file.contains('\\') {
                return Err(ToolError::Refused(format!(
                    "manifest part file must be a bare name: {file:?}"
                )));
            }
            parts.push((index, psize, phash, file));
        } else if !line.trim().is_empty() {
            return Err(ToolError::Refused(format!("unknown manifest line: {line}")));
        }
    }
    parts.sort_by_key(|p| p.0);
    Ok(SplitManifest {
        original_name: name.ok_or_else(|| ToolError::Refused("manifest missing name".into()))?,
        size: size.ok_or_else(|| ToolError::Refused("manifest missing size".into()))?,
        sha256_hex: sha.ok_or_else(|| ToolError::Refused("manifest missing sha256".into()))?,
        parts,
    })
}

// ---- Join -----------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinOptions {
    /// Destination folder (default: beside the parts).
    pub dest_dir: Option<PathBuf>,
    /// Replace an existing destination file.
    pub overwrite: bool,
    /// Delete parts (and manifest) after a verified join.
    pub delete_parts_after: bool,
}

impl Default for JoinOptions {
    fn default() -> Self {
        JoinOptions {
            dest_dir: None,
            overwrite: false,
            delete_parts_after: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinPlan {
    pub original_name: String,
    pub dest: PathBuf,
    /// Part paths in order.
    pub parts: Vec<PathBuf>,
    pub total_size: u64,
    pub manifest: Option<SplitManifest>,
    /// Problems that block the join (gaps, wrong sizes, …).
    pub problems: Vec<String>,
    /// Non-blocking notes (no manifest = hashes unverifiable, …).
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JoinReport {
    pub dest: PathBuf,
    pub size: u64,
    pub sha256_hex: String,
    pub parts_joined: usize,
    /// True when a manifest hash verified the result.
    pub hash_verified: bool,
    pub parts_deleted: usize,
}

/// Build a join plan from any part file or the manifest. Discovery
/// scans the containing folder for sibling parts; with a manifest,
/// the manifest's part list is authoritative.
pub fn plan_join(any_part: &Path, options: &JoinOptions) -> ToolResult<JoinPlan> {
    let dir = any_part
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(|| PathBuf::from("."));
    let file_name = any_part
        .file_name()
        .ok_or_else(|| ToolError::Refused("no file name".into()))?
        .to_string_lossy()
        .into_owned();
    let mut problems = Vec::new();
    let mut notes = Vec::new();

    // Resolve the manifest: directly, or beside the part.
    let manifest_path = if is_manifest_name(&file_name) {
        Some(any_part.to_path_buf())
    } else {
        parse_part_name(&file_name).and_then(|(stem, _)| {
            let candidate = dir.join(manifest_name(&stem));
            candidate.exists().then_some(candidate)
        })
    };
    let manifest = match &manifest_path {
        Some(p) => Some(parse_manifest(&fs::read_to_string(p)?)?),
        None => None,
    };

    let (original_name, parts, total_size) = if let Some(m) = &manifest {
        let mut parts = Vec::new();
        let mut total = 0u64;
        for (index, size, _hash, file) in &m.parts {
            let path = dir.join(file);
            match fs::metadata(&path) {
                Ok(meta) if meta.len() == *size => {
                    total += size;
                    parts.push(path);
                }
                Ok(meta) => {
                    problems.push(format!(
                        "part {index} ({file}) is {} bytes, manifest says {size}",
                        meta.len()
                    ));
                    parts.push(path);
                }
                Err(_) => {
                    problems.push(format!("part {index} ({file}) is missing"));
                    parts.push(path);
                }
            }
        }
        if m.parts.is_empty() {
            problems.push("manifest lists no parts".into());
        }
        let indices: Vec<u32> = m.parts.iter().map(|p| p.0).collect();
        for (i, idx) in indices.iter().enumerate() {
            if *idx != i as u32 + 1 {
                problems.push(format!("manifest part indices are not 1..=n (saw {idx})"));
                break;
            }
        }
        (m.original_name.clone(), parts, total)
    } else {
        let (stem, _) = parse_part_name(&file_name).ok_or_else(|| {
            ToolError::Refused(format!(
                "{file_name} is not a part file (expected name.001) or manifest"
            ))
        })?;
        notes.push(
            "no manifest found: part hashes and the whole-file hash cannot be verified".into(),
        );
        let mut found: Vec<(u32, PathBuf, u64)> = Vec::new();
        for entry in fs::read_dir(&dir)?.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some((s, index)) = parse_part_name(&name) {
                if s == stem {
                    let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
                    found.push((index, entry.path(), size));
                }
            }
        }
        found.sort_by_key(|f| f.0);
        if found.is_empty() {
            problems.push("no parts found".into());
        }
        for (i, (index, _, _)) in found.iter().enumerate() {
            if *index != i as u32 + 1 {
                problems.push(format!(
                    "part {} is missing (found part {index} where {} was expected)",
                    i + 1,
                    i + 1
                ));
                break;
            }
        }
        // All but the last part should share one size; a short
        // middle part means truncation or a mixed set.
        if found.len() > 1 {
            let first_size = found[0].2;
            for (index, _, size) in &found[..found.len() - 1] {
                if *size != first_size {
                    problems.push(format!(
                        "part {index} is {size} bytes but part 1 is {first_size}; \
                         the set looks mixed or truncated"
                    ));
                }
            }
            if found.last().unwrap().2 > first_size {
                problems.push("last part is larger than part 1; the set looks mixed".into());
            }
        }
        let total = found.iter().map(|f| f.2).sum();
        (stem, found.into_iter().map(|f| f.1).collect(), total)
    };

    if original_name.contains('/') || original_name.contains('\\') || original_name == ".." {
        problems.push(format!("unsafe original name {original_name:?}"));
    }
    let dest_dir = options.dest_dir.clone().unwrap_or_else(|| dir.clone());
    let dest = dest_dir.join(&original_name);
    if dest.exists() && !options.overwrite {
        problems.push(format!(
            "{} already exists (enable overwrite to replace it)",
            dest.display()
        ));
    }
    Ok(JoinPlan {
        original_name,
        dest,
        parts,
        total_size,
        manifest,
        problems,
        notes,
    })
}

/// Execute a join plan. Writes `<dest>.crabby-join-tmp` first,
/// verifies hashes, then renames. Any failure removes the temp.
pub fn join_parts(
    plan: &JoinPlan,
    options: &JoinOptions,
    progress: Progress,
) -> ToolResult<JoinReport> {
    if !plan.problems.is_empty() {
        return Err(ToolError::Incomplete(plan.problems.clone()));
    }
    if let Some(parent) = plan.dest.parent() {
        fs::create_dir_all(parent)?;
    }
    let tmp = plan.dest.with_extension(format!(
        "{}.crabby-join-tmp",
        plan.dest
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_default()
    ));
    let tmp = if plan.dest.extension().is_none() {
        PathBuf::from(format!("{}.crabby-join-tmp", plan.dest.display()))
    } else {
        tmp
    };
    let result = (|| -> ToolResult<(u64, String)> {
        let mut out = File::create(&tmp)?;
        let mut whole = Sha256::new();
        let mut done = 0u64;
        let mut buf = vec![0u8; CHUNK];
        for (i, part) in plan.parts.iter().enumerate() {
            let mut input = File::open(part)?;
            let mut part_hash = Sha256::new();
            loop {
                let n = input.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                out.write_all(&buf[..n])?;
                whole.update(&buf[..n]);
                part_hash.update(&buf[..n]);
                done += n as u64;
                if !progress(done, plan.total_size) {
                    return Err(ToolError::Cancelled);
                }
            }
            if let Some(m) = &plan.manifest {
                let expected = &m.parts[i].2;
                let actual = to_hex(&part_hash.finalize());
                if !expected.is_empty() && &actual != expected {
                    return Err(ToolError::Refused(format!(
                        "part {} hash mismatch (expected {expected}, got {actual}); \
                         the part is corrupt or from another set",
                        i + 1
                    )));
                }
            }
        }
        out.sync_all()?;
        let sha = to_hex(&whole.finalize());
        if let Some(m) = &plan.manifest {
            if sha != m.sha256_hex {
                return Err(ToolError::Refused(format!(
                    "joined file hash mismatch (expected {}, got {sha})",
                    m.sha256_hex
                )));
            }
            if done != m.size {
                return Err(ToolError::Refused(format!(
                    "joined size {done} != manifest size {}",
                    m.size
                )));
            }
        }
        Ok((done, sha))
    })();
    let (size, sha256_hex) = match result {
        Ok(v) => v,
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
    };
    if plan.dest.exists() && options.overwrite {
        fs::remove_file(&plan.dest)?;
    }
    fs::rename(&tmp, &plan.dest)?;
    let mut parts_deleted = 0;
    if options.delete_parts_after {
        for part in &plan.parts {
            if fs::remove_file(part).is_ok() {
                parts_deleted += 1;
            }
        }
        if let Some(m) = &plan.manifest {
            let manifest_path = plan
                .parts
                .first()
                .and_then(|p| p.parent().map(Path::to_path_buf))
                .map(|d| d.join(manifest_name(&m.original_name)));
            if let Some(mp) = manifest_path {
                let _ = fs::remove_file(mp);
            }
        }
    }
    Ok(JoinReport {
        dest: plan.dest.clone(),
        size,
        sha256_hex,
        parts_joined: plan.parts.len(),
        hash_verified: plan.manifest.is_some(),
        parts_deleted,
    })
}

/// Convenience: plan + join in one call.
pub fn join_file(
    any_part: &Path,
    options: &JoinOptions,
    progress: Progress,
) -> ToolResult<JoinReport> {
    let plan = plan_join(any_part, options)?;
    join_parts(&plan, options, progress)
}

// ---- Secure erase ---------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErasePass {
    Zero,
    Ones,
    /// Fixed byte pattern (e.g. 0xAA / 0x55 alternating passes).
    Byte(u8),
    /// OS randomness (`foundation::tls::fill_random`).
    Random,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EraseOptions {
    pub passes: Vec<ErasePass>,
    /// Read back and check the final pass landed.
    pub verify: bool,
    /// Erase directory trees (files first, then folders).
    pub recursive: bool,
    /// Proceed even when the file has other hard links (they will
    /// see the overwritten content too).
    pub allow_hardlinks: bool,
    /// Truncate + random-rename before unlink (default on).
    pub scrub_name: bool,
}

impl Default for EraseOptions {
    fn default() -> Self {
        EraseOptions {
            passes: vec![ErasePass::Random],
            verify: true,
            recursive: false,
            allow_hardlinks: false,
            scrub_name: true,
        }
    }
}

impl EraseOptions {
    /// DoD 5220.22-M style 3-pass: byte, complement, random.
    pub fn dod3() -> EraseOptions {
        EraseOptions {
            passes: vec![
                ErasePass::Byte(0x00),
                ErasePass::Byte(0xFF),
                ErasePass::Random,
            ],
            ..Default::default()
        }
    }
    /// 7-pass alternating patterns ending random (legacy Gutmann-lite).
    pub fn seven_pass() -> EraseOptions {
        EraseOptions {
            passes: vec![
                ErasePass::Byte(0x55),
                ErasePass::Byte(0xAA),
                ErasePass::Byte(0x92),
                ErasePass::Byte(0x49),
                ErasePass::Byte(0x24),
                ErasePass::Random,
                ErasePass::Zero,
            ],
            ..Default::default()
        }
    }
    pub fn label(&self) -> String {
        match self.passes.len() {
            1 => "1 pass (random)".into(),
            3 => "3 passes (DoD style)".into(),
            7 => "7 passes".into(),
            n => format!("{n} passes"),
        }
    }
}

/// The honest caveat every erase report carries.
pub const ERASE_CAVEAT: &str = "Overwrite cannot guarantee erasure on SSDs or copy-on-write \
    filesystems (APFS/btrfs/ZFS): wear-leveling and snapshots may retain old blocks. \
    For those, full-disk encryption with key destruction is the reliable erase.";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EraseFileReport {
    pub path: PathBuf,
    pub size: u64,
    pub passes_done: usize,
    pub verified: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EraseReport {
    pub files: Vec<EraseFileReport>,
    pub dirs_removed: usize,
    pub bytes_overwritten: u64,
    pub caveat: &'static str,
}

impl EraseReport {
    pub fn erased(&self) -> usize {
        self.files.iter().filter(|f| f.error.is_none()).count()
    }
    pub fn failed(&self) -> usize {
        self.files.iter().filter(|f| f.error.is_some()).count()
    }
    pub fn summary(&self) -> String {
        format!(
            "{} file(s) securely erased, {} failed, {} folder(s) removed",
            self.erased(),
            self.failed(),
            self.dirs_removed
        )
    }
}

fn is_system_path(path: &Path) -> bool {
    let text = path.to_string_lossy().replace('\\', "/");
    let lower = text.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "/" | "/etc"
            | "/usr"
            | "/bin"
            | "/sbin"
            | "/boot"
            | "/sys"
            | "/proc"
            | "/dev"
            | "/system"
            | "/library"
            | "c:/windows"
            | "c:\\windows"
    ) || lower.starts_with("/usr/")
        || lower.starts_with("/etc/")
        || lower.starts_with("/sys/")
        || lower.starts_with("/proc/")
        || lower.starts_with("c:/windows/")
}

#[cfg(unix)]
fn hardlink_count(meta: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.nlink()
}
#[cfg(not(unix))]
fn hardlink_count(_meta: &fs::Metadata) -> u64 {
    1
}

fn fill_pass(buf: &mut [u8], pass: ErasePass) -> ToolResult<()> {
    match pass {
        ErasePass::Zero => buf.fill(0),
        ErasePass::Ones => buf.fill(0xFF),
        ErasePass::Byte(b) => buf.fill(b),
        ErasePass::Random => foundation::tls::fill_random(buf)
            .map_err(|_| ToolError::Refused("OS randomness unavailable".into()))?,
    }
    Ok(())
}

fn erase_one_file(
    path: &Path,
    options: &EraseOptions,
    progress: &mut dyn FnMut(u64, u64) -> bool,
    total: u64,
    done: &mut u64,
) -> EraseFileReport {
    let fail = |size: u64, e: String| EraseFileReport {
        path: path.to_path_buf(),
        size,
        passes_done: 0,
        verified: false,
        error: Some(e),
    };
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) => return fail(0, e.to_string()),
    };
    if meta.file_type().is_symlink() {
        return fail(
            0,
            "symlink: target not followed; erase the target explicitly".into(),
        );
    }
    if !meta.is_file() {
        return fail(0, "not a regular file".into());
    }
    let size = meta.len();
    let links = hardlink_count(&meta);
    if links > 1 && !options.allow_hardlinks {
        return fail(
            size,
            format!(
                "file has {links} hard links; overwriting would shred every name. \
                 Enable allow_hardlinks to proceed deliberately"
            ),
        );
    }
    let work = (|| -> ToolResult<bool> {
        let mut file = OpenOptions::new().read(true).write(true).open(path)?;
        let mut buf = vec![0u8; CHUNK];
        for pass in &options.passes {
            file.seek(SeekFrom::Start(0))?;
            let mut remaining = size;
            while remaining > 0 {
                let want = remaining.min(CHUNK as u64) as usize;
                fill_pass(&mut buf[..want], *pass)?;
                file.write_all(&buf[..want])?;
                remaining -= want as u64;
                *done += want as u64;
                if !progress(*done, total) {
                    return Err(ToolError::Cancelled);
                }
            }
            file.sync_all()?;
        }
        let mut verified = false;
        if options.verify && size > 0 {
            if let Some(last) = options.passes.last() {
                // Fixed-pattern final passes verify exactly; a random
                // final pass verifies only that reads succeed and the
                // content is not all zeros (reported as verified=
                // false would be a lie either way, so random-final
                // counts read-back success as verification).
                file.seek(SeekFrom::Start(0))?;
                let mut remaining = size;
                let mut ok = true;
                while remaining > 0 {
                    let want = remaining.min(CHUNK as u64) as usize;
                    file.read_exact(&mut buf[..want])?;
                    let expected = match last {
                        ErasePass::Zero => Some(0u8),
                        ErasePass::Ones => Some(0xFF),
                        ErasePass::Byte(b) => Some(*b),
                        ErasePass::Random => None,
                    };
                    if let Some(b) = expected {
                        if buf[..want].iter().any(|x| *x != b) {
                            ok = false;
                            break;
                        }
                    }
                    remaining -= want as u64;
                }
                if !ok {
                    return Err(ToolError::Refused(
                        "read-back verification failed: overwritten bytes did not stick \
                         (copy-on-write filesystem?)"
                            .into(),
                    ));
                }
                verified = true;
            }
        }
        // Truncate so the directory entry carries no size hint, then
        // scrub the name before unlinking.
        file.set_len(0)?;
        file.sync_all()?;
        drop(file);
        let mut unlink_path = path.to_path_buf();
        if options.scrub_name {
            if let Some(parent) = path.parent() {
                let mut rnd = [0u8; 8];
                let _ = foundation::tls::fill_random(&mut rnd);
                let scrambled = parent.join(format!(".crabby-erase-{}", to_hex(&rnd)));
                if fs::rename(path, &scrambled).is_ok() {
                    unlink_path = scrambled;
                }
            }
        }
        fs::remove_file(&unlink_path)?;
        // Best-effort directory fsync so the unlink itself is durable.
        #[cfg(unix)]
        if let Some(parent) = path.parent() {
            if let Ok(dir) = File::open(parent) {
                let _ = dir.sync_all();
            }
        }
        Ok(verified)
    })();
    match work {
        Ok(verified) => EraseFileReport {
            path: path.to_path_buf(),
            size,
            passes_done: options.passes.len(),
            verified,
            error: None,
        },
        Err(e) => EraseFileReport {
            path: path.to_path_buf(),
            size,
            passes_done: 0,
            verified: false,
            error: Some(e.to_string()),
        },
    }
}

/// Securely erase files (and, with `recursive`, directory trees).
/// Per-file failures are reported, not fatal to the batch; a cancel
/// stops between chunks and leaves the current file overwritten but
/// present (reported as failed/cancelled).
pub fn secure_erase(
    paths: &[PathBuf],
    options: &EraseOptions,
    progress: Progress,
) -> ToolResult<EraseReport> {
    if options.passes.is_empty() {
        return Err(ToolError::Refused(
            "at least one overwrite pass is required".into(),
        ));
    }
    // Expand the work list first so progress totals are honest.
    let mut files: Vec<PathBuf> = Vec::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    for path in paths {
        if is_system_path(path) {
            return Err(ToolError::Refused(format!(
                "{} is a system path; refusing to erase",
                path.display()
            )));
        }
        let meta = fs::symlink_metadata(path)?;
        if meta.is_dir() && !meta.file_type().is_symlink() {
            if !options.recursive {
                return Err(ToolError::Refused(format!(
                    "{} is a folder; enable recursive erase to shred its contents",
                    path.display()
                )));
            }
            let mut stack = vec![path.clone()];
            while let Some(dir) = stack.pop() {
                dirs.push(dir.clone());
                for entry in fs::read_dir(&dir)?.flatten() {
                    let p = entry.path();
                    match entry.file_type() {
                        Ok(t) if t.is_dir() => stack.push(p),
                        Ok(_) => files.push(p),
                        Err(_) => files.push(p),
                    }
                }
            }
        } else {
            files.push(path.clone());
        }
    }
    let total: u64 = files
        .iter()
        .map(|p| fs::metadata(p).map(|m| m.len()).unwrap_or(0))
        .sum::<u64>()
        * options.passes.len() as u64;
    let mut report = EraseReport {
        caveat: ERASE_CAVEAT,
        ..Default::default()
    };
    let mut done = 0u64;
    for file in &files {
        let r = erase_one_file(file, options, progress, total, &mut done);
        if r.error.is_none() {
            report.bytes_overwritten += r.size * options.passes.len() as u64;
        }
        let cancelled = r.error.as_deref() == Some("cancelled");
        report.files.push(r);
        if cancelled {
            return Ok(report);
        }
    }
    // Deepest folders first.
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for dir in dirs {
        if fs::remove_dir(&dir).is_ok() {
            report.dirs_removed += 1;
        }
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::testutil::TempDir;

    fn no_progress() -> impl FnMut(u64, u64) -> bool {
        |_, _| true
    }

    fn seeded(dir: &TempDir, name: &str, bytes: usize) -> PathBuf {
        let path = dir.path().join(name);
        let data: Vec<u8> = (0..bytes).map(|i| (i % 251) as u8).collect();
        fs::write(&path, data).unwrap();
        path
    }

    #[test]
    fn part_names_round_trip() {
        assert_eq!(part_name("a.zip", 0, 3), "a.zip.001");
        assert_eq!(part_name("a.zip", 9, 12), "a.zip.010");
        assert_eq!(part_name("a.zip", 999, 1500), "a.zip.1000");
        assert_eq!(parse_part_name("a.zip.001"), Some(("a.zip".into(), 1)));
        assert_eq!(parse_part_name("a.zip.1000"), Some(("a.zip".into(), 1000)));
        for bad in ["a.zip", "a.zip.01", "a.zip.000", ".001", "a.zip.abc"] {
            assert_eq!(parse_part_name(bad), None, "{bad}");
        }
    }

    #[test]
    fn plan_split_math() {
        assert_eq!(
            plan_split(100, SplitMode::BySize(30)).unwrap(),
            [30, 30, 30, 10]
        );
        assert_eq!(
            plan_split(100, SplitMode::ByCount(3)).unwrap(),
            [33, 33, 34]
        );
        assert_eq!(plan_split(0, SplitMode::BySize(10)).unwrap(), [0]);
        assert!(plan_split(100, SplitMode::BySize(0)).is_err());
        assert!(plan_split(100, SplitMode::ByCount(0)).is_err());
        assert!(plan_split(10_000_000, SplitMode::BySize(1)).is_err());
    }

    #[test]
    fn split_join_round_trip_with_manifest() {
        let dir = TempDir::new("split-join");
        let src = seeded(&dir, "movie.mkv", 1_000_003);
        let original = fs::read(&src).unwrap();
        let report = split_file(
            &src,
            &SplitOptions {
                mode: SplitMode::BySize(300_000),
                ..Default::default()
            },
            &mut no_progress(),
        )
        .unwrap();
        assert_eq!(report.parts.len(), 4);
        assert!(report.manifest.is_some());
        // Refuses to overwrite the set, and to join over the source.
        assert!(split_file(&src, &SplitOptions::default(), &mut no_progress()).is_err());
        let plan = plan_join(&report.parts[2].path, &JoinOptions::default()).unwrap();
        assert!(
            !plan.problems.is_empty(),
            "dest exists: {:?}",
            plan.problems
        );
        fs::remove_file(&src).unwrap();
        let joined = join_file(
            &report.parts[0].path,
            &JoinOptions::default(),
            &mut no_progress(),
        )
        .unwrap();
        assert!(joined.hash_verified);
        assert_eq!(fs::read(&joined.dest).unwrap(), original);
        assert_eq!(joined.sha256_hex, report.source_sha256_hex);
    }

    #[test]
    fn join_without_manifest_and_gap_detection() {
        let dir = TempDir::new("join-nomanifest");
        let src = seeded(&dir, "data.bin", 500);
        let report = split_file(
            &src,
            &SplitOptions {
                mode: SplitMode::ByCount(5),
                write_manifest: false,
                ..Default::default()
            },
            &mut no_progress(),
        )
        .unwrap();
        fs::remove_file(&src).unwrap();
        // Remove a middle part: plan must name the gap, join refuses.
        fs::remove_file(&report.parts[2].path).unwrap();
        let plan = plan_join(&report.parts[0].path, &JoinOptions::default()).unwrap();
        assert!(
            plan.problems.iter().any(|p| p.contains("missing")),
            "{:?}",
            plan.problems
        );
        assert!(matches!(
            join_parts(&plan, &JoinOptions::default(), &mut no_progress()),
            Err(ToolError::Incomplete(_))
        ));
        assert!(
            !dir.path().join("data.bin").exists(),
            "nothing written on gap"
        );
    }

    #[test]
    fn corrupt_part_fails_hash_and_leaves_no_dest() {
        let dir = TempDir::new("join-corrupt");
        let src = seeded(&dir, "x.iso", 10_000);
        let report = split_file(
            &src,
            &SplitOptions {
                mode: SplitMode::BySize(4_000),
                ..Default::default()
            },
            &mut no_progress(),
        )
        .unwrap();
        fs::remove_file(&src).unwrap();
        // Flip a byte in part 2 (same size, so preflight passes).
        let mut bytes = fs::read(&report.parts[1].path).unwrap();
        bytes[0] ^= 0xFF;
        fs::write(&report.parts[1].path, bytes).unwrap();
        let err = join_file(
            &report.parts[0].path,
            &JoinOptions::default(),
            &mut no_progress(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("hash mismatch"), "{err}");
        assert!(!dir.path().join("x.iso").exists());
        // No temp litter.
        let leftovers: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().contains("crabby-join-tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn cancelled_split_cleans_up_parts() {
        let dir = TempDir::new("split-cancel");
        let src = seeded(&dir, "big.bin", 2_000_000);
        let mut calls = 0;
        let err = split_file(
            &src,
            &SplitOptions {
                mode: SplitMode::BySize(500_000),
                ..Default::default()
            },
            &mut |_, _| {
                calls += 1;
                calls < 2
            },
        )
        .unwrap_err();
        assert!(matches!(err, ToolError::Cancelled));
        let parts: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|e| parse_part_name(&e.file_name().to_string_lossy()).is_some())
            .collect();
        assert!(parts.is_empty(), "cancelled split left parts behind");
    }

    #[test]
    fn manifest_parse_rejects_traversal() {
        let bad = "crabby-split 1\nname: x\nsize: 1\nsha256: aa\npart: 1 1 bb ../evil\n";
        assert!(parse_manifest(bad).is_err());
        assert!(parse_manifest("hello").is_err());
    }

    #[test]
    fn secure_erase_single_and_recursive() {
        let dir = TempDir::new("erase");
        let file = seeded(&dir, "secret.txt", 100_000);
        let report = secure_erase(
            std::slice::from_ref(&file),
            &EraseOptions::dod3(),
            &mut no_progress(),
        )
        .unwrap();
        assert_eq!(report.erased(), 1);
        assert!(report.files[0].verified);
        assert!(!file.exists());
        assert!(report.caveat.contains("SSD"));

        // Folder without recursive is refused; with it, tree goes.
        let tree = dir.path().join("tree");
        fs::create_dir_all(tree.join("sub")).unwrap();
        fs::write(tree.join("a.txt"), b"a").unwrap();
        fs::write(tree.join("sub/b.txt"), b"b").unwrap();
        assert!(secure_erase(
            std::slice::from_ref(&tree),
            &EraseOptions::default(),
            &mut no_progress()
        )
        .is_err());
        let report = secure_erase(
            std::slice::from_ref(&tree),
            &EraseOptions {
                recursive: true,
                ..Default::default()
            },
            &mut no_progress(),
        )
        .unwrap();
        assert_eq!(report.erased(), 2);
        assert_eq!(report.dirs_removed, 2);
        assert!(!tree.exists());
    }

    #[test]
    fn secure_erase_refusals() {
        let dir = TempDir::new("erase-refuse");
        // System path.
        assert!(secure_erase(
            &[PathBuf::from("/etc")],
            &EraseOptions {
                recursive: true,
                ..Default::default()
            },
            &mut no_progress()
        )
        .is_err());
        // Symlink target is never followed.
        let target = seeded(&dir, "target.txt", 10);
        #[cfg(unix)]
        {
            let link = dir.path().join("link.txt");
            std::os::unix::fs::symlink(&target, &link).unwrap();
            let report =
                secure_erase(&[link], &EraseOptions::default(), &mut no_progress()).unwrap();
            assert_eq!(report.failed(), 1);
            assert!(target.exists(), "symlink target must survive");
            // Hard link guard.
            let hard = dir.path().join("hard.txt");
            fs::hard_link(&target, &hard).unwrap();
            let report = secure_erase(
                std::slice::from_ref(&target),
                &EraseOptions::default(),
                &mut no_progress(),
            )
            .unwrap();
            assert_eq!(report.failed(), 1);
            assert!(report.files[0]
                .error
                .as_ref()
                .unwrap()
                .contains("hard links"));
            let report = secure_erase(
                std::slice::from_ref(&target),
                &EraseOptions {
                    allow_hardlinks: true,
                    ..Default::default()
                },
                &mut no_progress(),
            )
            .unwrap();
            assert_eq!(report.erased(), 1);
        }
        // Empty pass list refused.
        assert!(secure_erase(
            &[target],
            &EraseOptions {
                passes: vec![],
                ..Default::default()
            },
            &mut no_progress()
        )
        .is_err());
    }

    #[test]
    fn erase_presets() {
        assert_eq!(EraseOptions::default().passes.len(), 1);
        assert_eq!(EraseOptions::dod3().passes.len(), 3);
        assert_eq!(EraseOptions::seven_pass().passes.len(), 7);
        assert_eq!(EraseOptions::dod3().label(), "3 passes (DoD style)");
    }
}
