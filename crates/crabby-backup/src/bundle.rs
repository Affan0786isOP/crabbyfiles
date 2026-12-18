//! Self-contained snapshot bundles (`.crabbundle`): one file
//! carrying a snapshot's manifest plus every chunk and legacy
//! plain file it references, so a snapshot can move to another
//! machine/destination without dragging the whole job folder
//! (the honest limit in [`crate::dedup`]: a snapshot folder
//! alone is not self-contained).
//!
//! Format (all integers big-endian):
//! ```text
//! "CRABBY-BUNDLE 1\n"
//! record*  kind:u8  name_len:u32  name  data_len:u64
//!          sha256_hex:[u8;64]  data
//! kind 'M' manifest (name = snapshot id, exactly one, first)
//! kind 'C' chunk    (name = chunk SHA-256 hex)
//! kind 'F' legacy plain file (name = manifest rel_path)
//! ```
//! Every record's bytes are hash-checked against its header on
//! inspect/import, and the record set is cross-checked against
//! the manifest: a missing referenced chunk/file, an
//! unreferenced extra record, a duplicate, a traversal name or
//! a case collision is refused, never partially imported.
//! Import is plan-first ([`plan_bundle_import`]) and executes
//! under the per-job lock into a `.partial-` snapshot directory
//! renamed into place, exactly like a backup run; an existing
//! snapshot id is refused, never overwritten. Empty dirs and
//! materialized symlinks are recreated from the manifest.
//!
//! Honest limits: a bundle is not encrypted or signed (the
//! manifest chain rules still apply; `.crabenc` is the
//! encryption layer), not compressed, and carries one snapshot
//! only — its parent chain link stays a digest reference to a
//! snapshot the destination may not have.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use foundation::crypto::Sha256;

use crate::dedup::{chunk_path, store_for_snapshot};
use crate::lock::JobLock;
use crate::{
    check_case_collisions, check_rel_path, create_symlink, hex, invalid, is_sha256_hex,
    read_manifest_text, BackupError, Result, SnapshotManifest, MANIFEST_NAME,
};

pub const BUNDLE_MAGIC: &[u8] = b"CRABBY-BUNDLE 1\n";
const MAX_RECORDS: usize = 4_000_000;
const MAX_NAME_LEN: usize = 8192;
const IO_BLOCK: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundleInfo {
    pub job_id: String,
    pub job_name: String,
    pub snapshot_id: String,
    pub created_unix: u64,
    pub files: usize,
    pub chunks: usize,
    pub legacy_files: usize,
    /// Sum of manifest file sizes (logical content bytes).
    pub content_bytes: u64,
    /// Sum of chunk + legacy record payload bytes in the bundle.
    pub stored_bytes: u64,
}

impl BundleInfo {
    pub fn summary(&self) -> String {
        format!(
            "bundle of snapshot {} (job {:?}, {}): {} file(s), {} chunk(s), {} legacy file(s), {} content / {} stored",
            self.snapshot_id,
            self.job_name,
            self.job_id,
            self.files,
            self.chunks,
            self.legacy_files,
            crate::human_bytes(self.content_bytes),
            crate::human_bytes(self.stored_bytes),
        )
    }
}

fn hash_stream<R: Read>(mut r: R, sink: Option<&mut dyn Write>) -> Result<(u64, String)> {
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; IO_BLOCK];
    let mut total = 0u64;
    let mut sink = sink;
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        if let Some(w) = sink.as_deref_mut() {
            w.write_all(&buf[..n])?;
        }
        total += n as u64;
    }
    Ok((total, hex(&hasher.finalize())))
}

fn write_record_header(
    out: &mut dyn Write,
    kind: u8,
    name: &str,
    len: u64,
    sha256_hex: &str,
) -> Result<()> {
    out.write_all(&[kind])?;
    out.write_all(&(name.len() as u32).to_be_bytes())?;
    out.write_all(name.as_bytes())?;
    out.write_all(&len.to_be_bytes())?;
    out.write_all(sha256_hex.as_bytes())?;
    Ok(())
}

/// Export `snapshot_dir` (in `<job>/snapshots/<id>` layout) to a
/// new bundle file. Refuses to overwrite an existing file and
/// refuses a snapshot whose referenced chunks/legacy files are
/// missing or hash-mismatched — a bundle is only written when
/// it is provably complete. Written to a sibling temp file and
/// renamed, so a failed export never leaves a partial bundle
/// under the final name.
pub fn export_bundle(snapshot_dir: &Path, out_path: &Path) -> Result<BundleInfo> {
    if out_path.exists() {
        return invalid(format!(
            "bundle file {} already exists; refusing to overwrite it",
            out_path.display()
        ));
    }
    let manifest_text = read_manifest_text(snapshot_dir)?;
    let manifest = SnapshotManifest::from_text(&manifest_text)?;
    let store = store_for_snapshot(snapshot_dir).ok_or_else(|| {
        BackupError::Invalid(format!(
            "snapshot {} is not in <job>/snapshots/<id> layout",
            snapshot_dir.display()
        ))
    })?;
    // Unique referenced chunks, hash -> len (conflicting lens for
    // one hash mean a spliced manifest).
    let mut chunks: BTreeMap<&str, u32> = BTreeMap::new();
    let mut legacy: Vec<&crate::FileEntry> = Vec::new();
    for f in &manifest.files {
        if f.is_chunked() {
            for c in &f.chunks {
                match chunks.insert(c.sha256_hex.as_str(), c.len) {
                    Some(prev) if prev != c.len => {
                        return invalid(format!(
                            "chunk {} referenced with conflicting lengths {prev} and {}",
                            c.sha256_hex, c.len
                        ));
                    }
                    _ => {}
                }
            }
        } else {
            legacy.push(f);
        }
    }
    let tmp = out_path.with_extension("crabbundle-partial");
    let write = |tmp: &Path| -> Result<u64> {
        let mut out = std::io::BufWriter::new(fs::File::create(tmp)?);
        out.write_all(BUNDLE_MAGIC)?;
        let mbytes = manifest_text.as_bytes();
        write_record_header(
            &mut out,
            b'M',
            &manifest.snapshot_id,
            mbytes.len() as u64,
            &hex(&foundation::crypto::sha256(mbytes)),
        )?;
        out.write_all(mbytes)?;
        let mut stored = 0u64;
        for (hash, len) in &chunks {
            let path = chunk_path(&store, hash)?;
            let file = fs::File::open(&path).map_err(|e| {
                BackupError::NotFound(format!("referenced chunk {hash} missing: {e}"))
            })?;
            // Hash while copying; header first needs the hash,
            // which is the chunk name itself, verified after.
            write_record_header(&mut out, b'C', hash, u64::from(*len), hash)?;
            let (n, digest) = hash_stream(file, Some(&mut out))?;
            if n != u64::from(*len) || digest != *hash {
                return invalid(format!(
                    "chunk {hash} on disk is {n} bytes hashing to {digest}; snapshot is corrupt, bundle not written"
                ));
            }
            stored += n;
        }
        for f in &legacy {
            let path = snapshot_dir.join("files").join(&f.rel_path);
            let file = fs::File::open(&path).map_err(|e| {
                BackupError::NotFound(format!("legacy file {} missing: {e}", f.rel_path))
            })?;
            write_record_header(&mut out, b'F', &f.rel_path, f.size, &f.sha256_hex)?;
            let (n, digest) = hash_stream(file, Some(&mut out))?;
            if n != f.size || digest != f.sha256_hex {
                return invalid(format!(
                    "legacy file {} on disk does not match the manifest; bundle not written",
                    f.rel_path
                ));
            }
            stored += n;
        }
        out.flush()?;
        out.get_ref().sync_all()?;
        Ok(stored)
    };
    match write(&tmp) {
        Ok(stored) => {
            fs::rename(&tmp, out_path)?;
            Ok(BundleInfo {
                job_id: manifest.job_id.clone(),
                job_name: manifest.job_name.clone(),
                snapshot_id: manifest.snapshot_id.clone(),
                created_unix: manifest.created_unix,
                files: manifest.files.len(),
                chunks: chunks.len(),
                legacy_files: legacy.len(),
                content_bytes: manifest.total_bytes(),
                stored_bytes: stored,
            })
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

struct RecordHead {
    kind: u8,
    name: String,
    len: u64,
    sha256_hex: String,
}

/// Streaming bundle reader: yields record heads; the caller must
/// consume each payload (hash/copy/skip) before the next head.
struct BundleReader {
    inner: std::io::BufReader<fs::File>,
    records: usize,
}

impl BundleReader {
    fn open(path: &Path) -> Result<Self> {
        let mut inner = std::io::BufReader::new(
            fs::File::open(path)
                .map_err(|e| BackupError::NotFound(format!("bundle {}: {e}", path.display())))?,
        );
        let mut magic = vec![0u8; BUNDLE_MAGIC.len()];
        inner.read_exact(&mut magic).map_err(|_| {
            BackupError::Invalid("bundle is truncated or not a CRABBY-BUNDLE 1 file".into())
        })?;
        if magic != BUNDLE_MAGIC {
            return invalid("not a CRABBY-BUNDLE 1 file");
        }
        Ok(Self { inner, records: 0 })
    }
    fn next_head(&mut self) -> Result<Option<RecordHead>> {
        let mut kind = [0u8; 1];
        match self.inner.read(&mut kind)? {
            0 => return Ok(None),
            _ => {}
        }
        self.records += 1;
        if self.records > MAX_RECORDS {
            return invalid(format!("bundle has more than {MAX_RECORDS} records"));
        }
        let mut b4 = [0u8; 4];
        self.inner.read_exact(&mut b4)?;
        let name_len = u32::from_be_bytes(b4) as usize;
        if name_len == 0 || name_len > MAX_NAME_LEN {
            return invalid(format!("bundle record name length {name_len} is invalid"));
        }
        let mut name = vec![0u8; name_len];
        self.inner.read_exact(&mut name)?;
        let name = String::from_utf8(name)
            .map_err(|_| BackupError::Invalid("bundle record name is not UTF-8".into()))?;
        let mut b8 = [0u8; 8];
        self.inner.read_exact(&mut b8)?;
        let len = u64::from_be_bytes(b8);
        let mut digest = [0u8; 64];
        self.inner.read_exact(&mut digest)?;
        let sha256_hex = String::from_utf8(digest.to_vec())
            .map_err(|_| BackupError::Invalid("bundle record digest is not UTF-8".into()))?;
        if !is_sha256_hex(&sha256_hex) {
            return invalid("bundle record digest is not a SHA-256 hex string");
        }
        Ok(Some(RecordHead {
            kind: kind[0],
            name,
            len,
            sha256_hex,
        }))
    }
    /// Consume `len` payload bytes, hashing them and optionally
    /// copying to `sink`. Returns the payload digest.
    fn consume(&mut self, len: u64, sink: Option<&mut dyn Write>) -> Result<String> {
        let mut hasher = Sha256::new();
        let mut remaining = len;
        let mut buf = vec![0u8; IO_BLOCK];
        let mut sink = sink;
        while remaining > 0 {
            let want = remaining.min(IO_BLOCK as u64) as usize;
            self.inner
                .read_exact(&mut buf[..want])
                .map_err(|_| BackupError::Invalid("bundle payload is truncated".into()))?;
            hasher.update(&buf[..want]);
            if let Some(w) = sink.as_deref_mut() {
                w.write_all(&buf[..want])?;
            }
            remaining -= want as u64;
        }
        Ok(hex(&hasher.finalize()))
    }
}

/// What a bundle must contain, derived from its manifest.
fn expected_records(
    manifest: &SnapshotManifest,
) -> Result<(BTreeMap<String, u32>, BTreeMap<String, (u64, String)>)> {
    let mut chunks: BTreeMap<String, u32> = BTreeMap::new();
    let mut legacy: BTreeMap<String, (u64, String)> = BTreeMap::new();
    for f in &manifest.files {
        if f.is_chunked() {
            for c in &f.chunks {
                if let Some(prev) = chunks.insert(c.sha256_hex.clone(), c.len) {
                    if prev != c.len {
                        return invalid(format!(
                            "chunk {} referenced with conflicting lengths",
                            c.sha256_hex
                        ));
                    }
                }
            }
        } else {
            legacy.insert(f.rel_path.clone(), (f.size, f.sha256_hex.clone()));
        }
    }
    Ok((chunks, legacy))
}

fn valid_component(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 255
        && !id.contains(['/', '\\', '\0'])
        && id != "."
        && id != ".."
        && !id.starts_with(".partial-")
}

/// Read and fully verify a bundle (every payload re-hashed,
/// record set cross-checked against the manifest) without
/// writing anything. Returns the manifest and bundle info.
pub fn inspect_bundle(path: &Path) -> Result<(SnapshotManifest, BundleInfo)> {
    let mut reader = BundleReader::open(path)?;
    let head = reader
        .next_head()?
        .ok_or_else(|| BackupError::Invalid("bundle has no manifest record".into()))?;
    if head.kind != b'M' {
        return invalid("bundle's first record is not the manifest");
    }
    if head.len > crate::MAX_MANIFEST_BYTES {
        return invalid("bundle manifest exceeds the manifest size bound");
    }
    let mut manifest_bytes = Vec::with_capacity(head.len as usize);
    let digest = reader.consume(head.len, Some(&mut manifest_bytes))?;
    if digest != head.sha256_hex {
        return invalid("bundle manifest payload does not match its digest");
    }
    let manifest_text = String::from_utf8(manifest_bytes)
        .map_err(|_| BackupError::Invalid("bundle manifest is not UTF-8".into()))?;
    let manifest = SnapshotManifest::from_text(&manifest_text)?;
    if head.name != manifest.snapshot_id {
        return invalid("bundle manifest record name does not match the snapshot id");
    }
    if !valid_component(&manifest.job_id) || !valid_component(&manifest.snapshot_id) {
        return invalid("bundle job/snapshot id is not a safe single path component");
    }
    let (want_chunks, want_legacy) = expected_records(&manifest)?;
    let mut seen_chunks: BTreeSet<String> = BTreeSet::new();
    let mut seen_legacy: BTreeSet<String> = BTreeSet::new();
    let mut stored = 0u64;
    while let Some(head) = reader.next_head()? {
        match head.kind {
            b'C' => {
                let Some(want_len) = want_chunks.get(&head.name) else {
                    return invalid(format!("bundle carries unreferenced chunk {}", head.name));
                };
                if head.len != u64::from(*want_len) || head.sha256_hex != head.name {
                    return invalid(format!("bundle chunk {} header is inconsistent", head.name));
                }
                if !seen_chunks.insert(head.name.clone()) {
                    return invalid(format!("bundle carries chunk {} twice", head.name));
                }
            }
            b'F' => {
                check_rel_path(&head.name)?;
                let Some((want_len, want_hash)) = want_legacy.get(&head.name) else {
                    return invalid(format!(
                        "bundle carries unreferenced legacy file {:?}",
                        head.name
                    ));
                };
                if head.len != *want_len || &head.sha256_hex != want_hash {
                    return invalid(format!(
                        "bundle legacy file {:?} header is inconsistent",
                        head.name
                    ));
                }
                if !seen_legacy.insert(head.name.clone()) {
                    return invalid(format!("bundle carries legacy file {:?} twice", head.name));
                }
            }
            other => {
                return invalid(format!("bundle record kind {:?} is unknown", other as char));
            }
        }
        let digest = reader.consume(head.len, None)?;
        if digest != head.sha256_hex {
            return invalid(format!(
                "bundle record {:?} payload does not match its digest",
                head.name
            ));
        }
        stored += head.len;
    }
    if seen_chunks.len() != want_chunks.len() || seen_legacy.len() != want_legacy.len() {
        return invalid(format!(
            "bundle is incomplete: {} of {} chunks and {} of {} legacy files present",
            seen_chunks.len(),
            want_chunks.len(),
            seen_legacy.len(),
            want_legacy.len()
        ));
    }
    check_case_collisions(manifest.files.iter().map(|f| f.rel_path.as_str()))?;
    let info = BundleInfo {
        job_id: manifest.job_id.clone(),
        job_name: manifest.job_name.clone(),
        snapshot_id: manifest.snapshot_id.clone(),
        created_unix: manifest.created_unix,
        files: manifest.files.len(),
        chunks: seen_chunks.len(),
        legacy_files: seen_legacy.len(),
        content_bytes: manifest.total_bytes(),
        stored_bytes: stored,
    };
    Ok((manifest, info))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BundleImportPlan {
    pub info: BundleInfo,
    /// `<destination>/<job-id>` the import lands in.
    pub job_dir: PathBuf,
    pub snapshot_dir: PathBuf,
    /// True when the snapshot id already exists there (import
    /// will refuse; shown in the plan so the human sees why).
    pub snapshot_exists: bool,
}

impl BundleImportPlan {
    pub fn summary(&self) -> String {
        format!(
            "{} -> {}{}",
            self.info.summary(),
            self.snapshot_dir.display(),
            if self.snapshot_exists {
                " (ALREADY EXISTS: import will refuse)"
            } else {
                ""
            }
        )
    }
}

/// Plan importing `bundle` under `destination` (the folder that
/// holds `<job-id>/` directories). Verifies the whole bundle;
/// writes nothing.
pub fn plan_bundle_import(bundle: &Path, destination: &Path) -> Result<BundleImportPlan> {
    let (_manifest, info) = inspect_bundle(bundle)?;
    let job_dir = destination.join(&info.job_id);
    let snapshot_dir = job_dir.join("snapshots").join(&info.snapshot_id);
    let snapshot_exists = snapshot_dir.exists();
    Ok(BundleImportPlan {
        info,
        job_dir,
        snapshot_dir,
        snapshot_exists,
    })
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BundleImportReport {
    pub snapshot_id: String,
    pub new_chunks: usize,
    pub reused_chunks: usize,
    pub legacy_files: usize,
}

/// Execute a bundle import: re-verifies the bundle while
/// streaming it in (a bundle swapped after planning cannot
/// smuggle unverified bytes), under the per-job lock. Chunks
/// already in the store are reused only after a size check and
/// are never overwritten; the snapshot lands via a `.partial-`
/// directory rename. Refuses when the snapshot already exists.
pub fn execute_bundle_import(bundle: &Path, destination: &Path) -> Result<BundleImportReport> {
    let (manifest, info) = inspect_bundle(bundle)?;
    let job_dir = destination.join(&info.job_id);
    let _lock = JobLock::acquire(&job_dir, "bundle-import")?;
    let snapshots_dir = job_dir.join("snapshots");
    let snapshot_dir = snapshots_dir.join(&info.snapshot_id);
    if snapshot_dir.exists() {
        return invalid(format!(
            "snapshot {} already exists in {}; refusing to overwrite it",
            info.snapshot_id,
            job_dir.display()
        ));
    }
    fs::create_dir_all(&snapshots_dir)?;
    let store = job_dir.join("chunks");
    let partial = snapshots_dir.join(format!(".partial-import-{}", info.snapshot_id));
    if partial.exists() {
        return invalid(format!(
            "leftover partial import {} exists; inspect/remove it first",
            partial.display()
        ));
    }
    let result = (|| -> Result<BundleImportReport> {
        fs::create_dir_all(partial.join("files"))?;
        let mut report = BundleImportReport {
            snapshot_id: info.snapshot_id.clone(),
            ..Default::default()
        };
        let mut reader = BundleReader::open(bundle)?;
        let head = reader.next_head()?.expect("inspect verified manifest");
        let mut manifest_bytes = Vec::new();
        let digest = reader.consume(head.len, Some(&mut manifest_bytes))?;
        let reparsed = String::from_utf8(manifest_bytes)
            .ok()
            .and_then(|t| SnapshotManifest::from_text(&t).ok());
        if digest != head.sha256_hex || reparsed.as_ref() != Some(&manifest) {
            return invalid("bundle changed between inspect and import; refusing");
        }
        while let Some(head) = reader.next_head()? {
            match head.kind {
                b'C' => {
                    let path = chunk_path(&store, &head.name)?;
                    if let Ok(md) = fs::symlink_metadata(&path) {
                        if md.file_type().is_symlink() || !md.is_file() || md.len() != head.len {
                            return invalid(format!(
                                "chunk store corrupt: {} exists but is not a {}-byte regular file",
                                path.display(),
                                head.len
                            ));
                        }
                        // Present with the right size: still hash
                        // the bundle payload (never trust either
                        // side blindly), keep the stored chunk.
                        let digest = reader.consume(head.len, None)?;
                        if digest != head.sha256_hex {
                            return invalid("bundle chunk payload digest mismatch");
                        }
                        report.reused_chunks += 1;
                    } else {
                        if let Some(parent) = path.parent() {
                            fs::create_dir_all(parent)?;
                        }
                        let tmp = path.with_extension("partial");
                        let mut file = fs::File::create(&tmp)?;
                        let digest = reader.consume(head.len, Some(&mut file))?;
                        file.sync_all()?;
                        drop(file);
                        if digest != head.sha256_hex {
                            let _ = fs::remove_file(&tmp);
                            return invalid("bundle chunk payload digest mismatch");
                        }
                        // Another job process may have landed the
                        // same chunk meanwhile; rename would
                        // replace identical content, but keep the
                        // create-only discipline instead.
                        match fs::hard_link(&tmp, &path) {
                            Ok(()) => {
                                let _ = fs::remove_file(&tmp);
                                report.new_chunks += 1;
                            }
                            Err(_) if path.exists() => {
                                let _ = fs::remove_file(&tmp);
                                report.reused_chunks += 1;
                            }
                            Err(e) => return Err(e.into()),
                        }
                    }
                }
                b'F' => {
                    check_rel_path(&head.name)?;
                    let path = partial.join("files").join(&head.name);
                    if let Some(parent) = path.parent() {
                        fs::create_dir_all(parent)?;
                    }
                    let mut file = fs::File::create(&path)?;
                    let digest = reader.consume(head.len, Some(&mut file))?;
                    file.sync_all()?;
                    if digest != head.sha256_hex {
                        return invalid("bundle legacy file payload digest mismatch");
                    }
                    report.legacy_files += 1;
                }
                _ => return invalid("bundle record kind is unknown"),
            }
        }
        // Recreate empty dirs + materialized symlinks the way a
        // backup run would have left them, so verify sees the
        // same snapshot shape.
        for dir in &manifest.empty_dirs {
            check_rel_path(dir)?;
            fs::create_dir_all(partial.join("files").join(dir))?;
        }
        for link in &manifest.symlinks {
            if link.stored {
                check_rel_path(&link.rel_path)?;
                let path = partial.join("files").join(&link.rel_path);
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                // Best-effort like backup: an OS refusal (Windows
                // symlink privilege) leaves the manifest record,
                // which restore uses either way.
                let _ = create_symlink(&link.target, link.target_kind, &path);
            }
        }
        fs::write(partial.join(MANIFEST_NAME), manifest.to_text())?;
        fs::rename(&partial, &snapshot_dir)?;
        Ok(report)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&partial);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{list_snapshots, run_backup, verify_snapshot, BackupJob};

    fn tempdir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-bundle-test-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn bundle_round_trip_into_fresh_destination_verifies() {
        let root = tempdir("roundtrip");
        let src = root.join("src");
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("a.txt"), b"hello bundle").unwrap();
        fs::write(src.join("sub/b.bin"), vec![7u8; 200_000]).unwrap();
        fs::create_dir_all(src.join("empty")).unwrap();
        let job = BackupJob::new("Docs", vec![src], root.join("dest"));
        run_backup(&job, 1_700_000_000).unwrap();
        let snap = list_snapshots(&job).pop().unwrap();
        let bundle = root.join("snap.crabbundle");
        let info = export_bundle(&snap.dir, &bundle).unwrap();
        assert_eq!(info.files, 2);
        assert!(info.chunks >= 2);
        // Refuses overwrite.
        assert!(export_bundle(&snap.dir, &bundle).is_err());
        let (manifest, inspected) = inspect_bundle(&bundle).unwrap();
        assert_eq!(inspected, info);
        assert_eq!(manifest.snapshot_id, info.snapshot_id);

        let dest2 = root.join("dest2");
        let plan = plan_bundle_import(&bundle, &dest2).unwrap();
        assert!(!plan.snapshot_exists);
        let report = execute_bundle_import(&bundle, &dest2).unwrap();
        assert_eq!(report.new_chunks, info.chunks);
        assert_eq!(report.reused_chunks, 0);
        let imported = dest2
            .join(&info.job_id)
            .join("snapshots")
            .join(&info.snapshot_id);
        let verify = verify_snapshot(&imported).unwrap();
        assert!(verify.is_healthy(), "{}", verify.summary());
        // Second import refuses: snapshot exists.
        assert!(plan_bundle_import(&bundle, &dest2).unwrap().snapshot_exists);
        assert!(execute_bundle_import(&bundle, &dest2).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn tampered_or_truncated_bundle_is_refused() {
        let root = tempdir("tamper");
        let src = root.join("src");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("a.txt"), b"integrity matters").unwrap();
        let job = BackupJob::new("Docs", vec![src], root.join("dest"));
        run_backup(&job, 1_700_000_000).unwrap();
        let snap = list_snapshots(&job).pop().unwrap();
        let bundle = root.join("snap.crabbundle");
        export_bundle(&snap.dir, &bundle).unwrap();
        let mut bytes = fs::read(&bundle).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xff;
        fs::write(&bundle, &bytes).unwrap();
        assert!(inspect_bundle(&bundle).is_err());
        assert!(execute_bundle_import(&bundle, &root.join("d2")).is_err());
        // Truncation and bad magic too.
        fs::write(&bundle, &bytes[..bytes.len() / 2]).unwrap();
        assert!(inspect_bundle(&bundle).is_err());
        fs::write(&bundle, b"not a bundle").unwrap();
        assert!(inspect_bundle(&bundle).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn legacy_plain_files_bundle_and_import() {
        // Hand-built pre-dedup snapshot: manifest with no chunk
        // records, bytes plain under files/.
        let root = tempdir("legacy");
        let snap = root.join("job1/snapshots/snap-1");
        fs::create_dir_all(snap.join("files/0-src")).unwrap();
        let content = b"legacy bytes";
        fs::write(snap.join("files/0-src/old.txt"), content).unwrap();
        let manifest = SnapshotManifest {
            version: 1,
            snapshot_id: "snap-1".into(),
            job_id: "job1".into(),
            job_name: "Old".into(),
            created_unix: 42,
            parent_id: None,
            parent_manifest_sha256: None,
            sources: vec!["src".into()],
            empty_dirs: vec![],
            symlinks: vec![],
            dirs: vec![],
            files: vec![crate::FileEntry {
                rel_path: "0-src/old.txt".into(),
                size: content.len() as u64,
                modified_unix: 42,
                sha256_hex: hex(&foundation::crypto::sha256(content)),
                chunks: vec![],
                mode: None,
                hardlink_of: None,
            }],
        };
        fs::write(snap.join(MANIFEST_NAME), manifest.to_text()).unwrap();
        let bundle = root.join("legacy.crabbundle");
        let info = export_bundle(&snap, &bundle).unwrap();
        assert_eq!(info.legacy_files, 1);
        assert_eq!(info.chunks, 0);
        let dest = root.join("dest");
        let report = execute_bundle_import(&bundle, &dest).unwrap();
        assert_eq!(report.legacy_files, 1);
        let imported = dest.join("job1/snapshots/snap-1/files/0-src/old.txt");
        assert_eq!(fs::read(imported).unwrap(), content);
        let _ = fs::remove_dir_all(&root);
    }
}
