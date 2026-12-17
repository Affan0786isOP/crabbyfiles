//! Folder sync transport: the dumb-folder transport the sync
//! design (`SYNC_DESIGN.md`) always allowed. A sync folder
//! (local disk, USB stick, Syncthing/Dropbox-style replicated
//! folder, mounted WebDAV — anything that is a directory)
//! holds:
//!
//! ```text
//! <folder>/manifest.txt          last published manifest
//! <folder>/blobs/<hash>.note     content-addressed note blobs
//! <folder>/attachments/<path>    attachment files (best effort)
//! ```
//!
//! [`sync_with_folder`] is one full round: read the remote
//! manifest, three-way plan against the last-synced base,
//! apply pulls/deletes/conflicts locally (conflict copies,
//! never last-writer-wins), then publish the merged local
//! manifest + blobs back. Blob reads are hash-verified against
//! the manifest record before anything is applied, so a
//! corrupted or tampered folder cannot inject note content
//! that does not match its manifest. Attachment *files* copy
//! best-effort and never overwrite a differing local file;
//! missing ones are reported, not hidden.
//!
//! Honest limits: no network protocol (no WebDAV/S3 client),
//! no encryption at this layer (the folder sees note bodies —
//! use an encrypted volume/folder if that matters), and
//! concurrent syncs from two devices at the same instant are
//! last-publish-wins on `manifest.txt` (blobs are content-
//! addressed and never deleted, so the next round re-plans
//! from the surviving manifest and conflict-copies divergence
//! instead of losing it).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::model::{Attachment, Note, Store};
use crate::sync::{
    apply_merge_plan, build_manifest, mint_sync_id, note_content_hash, parse_manifest, plan_merge,
    serialize_manifest, ApplyReport, MergeAction, SyncError, SyncManifest,
};

type Result<T> = std::result::Result<T, SyncError>;

fn err(msg: impl Into<String>) -> SyncError {
    SyncError(msg.into())
}

/// Per-device sync state persisted beside the store file:
/// stable device id, local-id -> sync-id map, and the
/// last-synced base manifest (the three-way merge ancestor).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SyncState {
    pub device_id: String,
    pub known_ids: BTreeMap<u64, String>,
    pub base: Option<SyncManifest>,
}

const STATE_HEADER: &str = "crabby-notes-sync-state\tv1";

pub fn serialize_state(state: &SyncState) -> String {
    let mut out = format!("{STATE_HEADER}\ndevice\t{}\n", esc(&state.device_id));
    for (local, sync_id) in &state.known_ids {
        out.push_str(&format!("known\t{local}\t{}\n", esc(sync_id)));
    }
    if let Some(base) = &state.base {
        out.push_str("base-begin\n");
        out.push_str(&serialize_manifest(base));
        out.push_str("base-end\n");
    }
    out
}

pub fn parse_state(text: &str) -> Result<SyncState> {
    let mut lines = text.lines();
    if lines.next() != Some(STATE_HEADER) {
        return Err(err("bad sync-state header"));
    }
    let mut state = SyncState::default();
    let mut base_text: Option<String> = None;
    for line in lines {
        if let Some(buf) = &mut base_text {
            if line == "base-end" {
                state.base = Some(parse_manifest(buf)?);
                base_text = None;
            } else {
                buf.push_str(line);
                buf.push('\n');
            }
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        match parts.as_slice() {
            ["device", id] => state.device_id = unesc(id)?,
            ["known", local, sync_id] => {
                let local: u64 = local.parse().map_err(|_| err("bad known local id"))?;
                state.known_ids.insert(local, unesc(sync_id)?);
            }
            ["base-begin"] => base_text = Some(String::new()),
            _ => return Err(err(format!("malformed sync-state line: {line:?}"))),
        }
    }
    if base_text.is_some() {
        return Err(err("unterminated base manifest in sync state"));
    }
    Ok(state)
}

/// Sidecar path for a store file: `<store>.sync-state`.
pub fn state_path_for(store_path: &Path) -> PathBuf {
    let mut s = store_path.as_os_str().to_owned();
    s.push(".sync-state");
    PathBuf::from(s)
}

pub fn load_state(store_path: &Path, default_device: &str) -> SyncState {
    let path = state_path_for(store_path);
    match std::fs::read_to_string(&path) {
        Ok(text) => parse_state(&text).unwrap_or_else(|_| SyncState {
            device_id: default_device.to_string(),
            ..Default::default()
        }),
        Err(_) => SyncState {
            device_id: default_device.to_string(),
            ..Default::default()
        },
    }
}

pub fn save_state(store_path: &Path, state: &SyncState) -> Result<()> {
    let path = state_path_for(store_path);
    write_atomic(&path, serialize_state(state).as_bytes())
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| err(format!("create {}: {e}", parent.display())))?;
        }
    }
    let tmp = path.with_extension("tmp-sync");
    std::fs::write(&tmp, bytes).map_err(|e| err(format!("write {}: {e}", tmp.display())))?;
    std::fs::rename(&tmp, path).map_err(|e| err(format!("rename {}: {e}", path.display())))
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}
fn unesc(s: &str) -> Result<String> {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('\\') => out.push('\\'),
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                other => return Err(err(format!("bad escape \\{other:?}"))),
            }
        } else {
            out.push(c);
        }
    }
    Ok(out)
}

// ------------------------------------------------------------- blobs

const BLOB_HEADER: &str = "crabby-notes-note-blob\tv1";

/// Serialize one note as a sync blob. Header fields are
/// tab-separated/escaped; the body follows verbatim after a
/// blank line so markdown survives byte-exact.
pub fn serialize_blob(note: &Note, notebook_name: Option<&str>) -> String {
    let mut out = format!("{BLOB_HEADER}\n");
    out.push_str(&format!("title\t{}\n", esc(&note.title)));
    out.push_str(&format!("notebook\t{}\n", esc(notebook_name.unwrap_or(""))));
    for tag in &note.tags {
        out.push_str(&format!("tag\t{}\n", esc(tag)));
    }
    out.push_str(&format!(
        "flags\t{}\t{}\t{}\n",
        note.pinned as u8, note.archived as u8, note.trashed as u8
    ));
    out.push_str(&format!(
        "times\t{}\t{}\n",
        note.created_at, note.updated_at
    ));
    for att in &note.attachments {
        out.push_str(&format!(
            "attachment\t{}\t{}\t{}\t{}\t{}\n",
            esc(&att.file_name),
            esc(&att.mime),
            att.size_bytes,
            esc(att.sha256_hex.as_deref().unwrap_or("")),
            esc(&att.relative_path),
        ));
    }
    out.push('\n');
    out.push_str(&note.body);
    out
}

pub fn parse_blob(text: &str) -> Result<(Note, Option<String>)> {
    let (header, body) = text
        .split_once("\n\n")
        .ok_or_else(|| err("blob missing body separator"))?;
    let mut lines = header.lines();
    if lines.next() != Some(BLOB_HEADER) {
        return Err(err("bad blob header"));
    }
    let mut note = Note {
        id: 0,
        title: String::new(),
        body: body.to_string(),
        notebook_id: None,
        tags: Vec::new(),
        pinned: false,
        archived: false,
        trashed: false,
        created_at: 0,
        updated_at: 0,
        attachments: Vec::new(),
    };
    let mut notebook = None;
    for line in lines {
        let parts: Vec<&str> = line.split('\t').collect();
        match parts.as_slice() {
            ["title", v] => note.title = unesc(v)?,
            ["notebook", v] => {
                let v = unesc(v)?;
                notebook = if v.is_empty() { None } else { Some(v) };
            }
            ["tag", v] => note.tags.push(unesc(v)?),
            ["flags", p, a, t] => {
                note.pinned = *p == "1";
                note.archived = *a == "1";
                note.trashed = *t == "1";
            }
            ["times", c, u] => {
                note.created_at = c.parse().map_err(|_| err("bad blob created_at"))?;
                note.updated_at = u.parse().map_err(|_| err("bad blob updated_at"))?;
            }
            ["attachment", name, mime, size, sha, rel] => {
                let sha = unesc(sha)?;
                note.attachments.push(Attachment {
                    id: 0,
                    file_name: unesc(name)?,
                    mime: unesc(mime)?,
                    size_bytes: size.parse().map_err(|_| err("bad attachment size"))?,
                    sha256_hex: if sha.is_empty() { None } else { Some(sha) },
                    relative_path: unesc(rel)?,
                });
            }
            _ => return Err(err(format!("malformed blob line: {line:?}"))),
        }
    }
    note.tags.sort();
    note.tags.dedup();
    Ok((note, notebook))
}

fn blob_path(dir: &Path, hash: &str) -> PathBuf {
    dir.join("blobs").join(format!("{hash}.note"))
}

/// Publish the store's manifest + live-note blobs into `dir`.
/// Returns the published manifest. Attachment files under
/// `attach_base` copy best-effort; missing ones are returned.
pub fn publish_folder(
    store: &Store,
    known_ids: &BTreeMap<u64, String>,
    previous: Option<&SyncManifest>,
    dir: &Path,
    device_id: &str,
    now: i64,
    attach_base: Option<&Path>,
) -> Result<(SyncManifest, Vec<String>)> {
    let manifest = build_manifest(store, device_id, known_ids, previous, now);
    std::fs::create_dir_all(dir.join("blobs"))
        .map_err(|e| err(format!("create {}: {e}", dir.display())))?;
    let mut missing = Vec::new();
    for note in &store.notes {
        let sync_id = known_ids
            .get(&note.id)
            .cloned()
            .unwrap_or_else(|| mint_sync_id(device_id, note.id));
        let Some(record) = manifest.records.get(&sync_id) else {
            continue;
        };
        let notebook_name = note
            .notebook_id
            .and_then(|id| store.notebooks.iter().find(|n| n.id == id))
            .map(|n| n.name.as_str());
        let path = blob_path(dir, &record.content_hash);
        if !path.exists() {
            write_atomic(&path, serialize_blob(note, notebook_name).as_bytes())?;
        }
        if let Some(base) = attach_base {
            for att in &note.attachments {
                let src = base.join(&att.relative_path);
                let dst = dir.join("attachments").join(&att.relative_path);
                if src.is_file() {
                    if !dst.exists() {
                        if let Some(parent) = dst.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        if std::fs::copy(&src, &dst).is_err() {
                            missing.push(att.relative_path.clone());
                        }
                    }
                } else {
                    missing.push(att.relative_path.clone());
                }
            }
        }
    }
    write_atomic(
        &dir.join("manifest.txt"),
        serialize_manifest(&manifest).as_bytes(),
    )?;
    Ok((manifest, missing))
}

/// Read + hash-verify one remote blob. A blob whose content
/// does not hash to the manifest record is refused outright.
fn read_blob(dir: &Path, hash: &str) -> Result<(Note, Option<String>)> {
    let path = blob_path(dir, hash);
    let text = std::fs::read_to_string(&path)
        .map_err(|e| err(format!("read blob {}: {e}", path.display())))?;
    let (note, notebook) = parse_blob(&text)?;
    let actual = note_content_hash(&note, notebook.as_deref());
    if actual != hash {
        return Err(err(format!(
            "blob hash mismatch: manifest {hash}, content {actual} — refusing"
        )));
    }
    Ok((note, notebook))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderSyncReport {
    pub apply: ApplyReport,
    pub pushed: usize,
    pub push_deleted: usize,
    pub unchanged: usize,
    /// Attachment files referenced but not copied (missing on
    /// the publishing side, or already present locally).
    pub attachments_missing: Vec<String>,
}

/// One full folder-sync round against `dir`, mutating `store`
/// and `state` (known ids + new base). The caller persists
/// the store and [`save_state`] afterwards.
pub fn sync_with_folder(
    store: &mut Store,
    state: &mut SyncState,
    dir: &Path,
    now: i64,
    attach_base: Option<&Path>,
    conflict_date: &str,
) -> Result<FolderSyncReport> {
    if state.device_id.trim().is_empty() {
        return Err(err("sync device id is empty"));
    }
    // Mint stable ids for notes never synced before planning,
    // so local manifest ids match what apply/publish record.
    for note in &store.notes {
        state
            .known_ids
            .entry(note.id)
            .or_insert_with(|| mint_sync_id(&state.device_id, note.id));
    }
    let remote = match std::fs::read_to_string(dir.join("manifest.txt")) {
        Ok(text) => parse_manifest(&text)?,
        Err(_) => SyncManifest::default(),
    };
    let base = state.base.clone().unwrap_or_default();
    let local = build_manifest(
        store,
        &state.device_id,
        &state.known_ids,
        state.base.as_ref(),
        now,
    );
    let titles: BTreeMap<String, String> = store
        .notes
        .iter()
        .filter_map(|n| {
            state
                .known_ids
                .get(&n.id)
                .map(|sid| (sid.clone(), n.title.clone()))
        })
        .collect();
    let plan = plan_merge(&base, &local, &remote, &titles, conflict_date);

    // Fetch + verify blobs the plan needs before applying any.
    let mut remote_notes: BTreeMap<String, Note> = BTreeMap::new();
    let mut remote_notebooks: BTreeMap<String, String> = BTreeMap::new();
    for action in &plan {
        let sync_id = match action {
            MergeAction::Pull(id) => Some(id),
            MergeAction::Conflict { sync_id, .. } => Some(sync_id),
            _ => None,
        };
        if let Some(sync_id) = sync_id {
            if let Some(record) = remote.records.get(sync_id) {
                if !record.deleted {
                    let (note, notebook) = read_blob(dir, &record.content_hash)?;
                    if let Some(name) = notebook {
                        remote_notebooks.insert(sync_id.clone(), name);
                    }
                    remote_notes.insert(sync_id.clone(), note);
                }
            }
        }
    }
    let apply = apply_merge_plan(
        store,
        &mut state.known_ids,
        &plan,
        &remote_notes,
        &remote_notebooks,
        now,
    );
    // Attachment files for pulled/conflict notes: copy in,
    // never overwrite a differing local file.
    let mut missing = Vec::new();
    if let Some(base_dir) = attach_base {
        for note in remote_notes.values() {
            for att in &note.attachments {
                let src = dir.join("attachments").join(&att.relative_path);
                let dst = base_dir.join(&att.relative_path);
                if src.is_file() && !dst.exists() {
                    if let Some(parent) = dst.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    if std::fs::copy(&src, &dst).is_err() {
                        missing.push(att.relative_path.clone());
                    }
                } else if !dst.exists() {
                    missing.push(att.relative_path.clone());
                }
            }
        }
    }
    // Publish merged state; this manifest becomes the new base.
    for note in &store.notes {
        state
            .known_ids
            .entry(note.id)
            .or_insert_with(|| mint_sync_id(&state.device_id, note.id));
    }
    let (published, publish_missing) = publish_folder(
        store,
        &state.known_ids,
        Some(&local),
        dir,
        &state.device_id,
        now,
        attach_base,
    )?;
    missing.extend(publish_missing);
    missing.sort();
    missing.dedup();
    state.base = Some(published);
    Ok(FolderSyncReport {
        pushed: plan
            .iter()
            .filter(|a| matches!(a, MergeAction::Push(_)))
            .count(),
        push_deleted: plan
            .iter()
            .filter(|a| matches!(a, MergeAction::PushDelete(_)))
            .count(),
        unchanged: plan
            .iter()
            .filter(|a| matches!(a, MergeAction::Unchanged(_) | MergeAction::Converged(_)))
            .count(),
        apply,
        attachments_missing: missing,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "crabby-notes-transport-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn blob_and_state_round_trip() {
        let mut store = Store::new();
        let nb = store.create_notebook("Work\tNotes", 0x123456);
        let id = store.create_note("T\tle", "body\n\n---\nnot front matter\n", Some(nb), 100);
        store.add_tag(id, "sync", 100);
        let note = store.note(id).unwrap().clone();
        let text = serialize_blob(&note, Some("Work\tNotes"));
        let (back, notebook) = parse_blob(&text).unwrap();
        assert_eq!(back.title, note.title);
        assert_eq!(back.body, note.body);
        assert_eq!(back.tags, note.tags);
        assert_eq!(notebook.as_deref(), Some("Work\tNotes"));
        assert_eq!(
            note_content_hash(&back, notebook.as_deref()),
            note_content_hash(&note, Some("Work\tNotes"))
        );

        let mut state = SyncState {
            device_id: "lap\ttop".into(),
            known_ids: [(7, "lap-7".into())].into(),
            base: Some(build_manifest(
                &store,
                "lap\ttop",
                &BTreeMap::new(),
                None,
                200,
            )),
        };
        let parsed = parse_state(&serialize_state(&state)).unwrap();
        assert_eq!(parsed, state);
        state.base = None;
        assert_eq!(parse_state(&serialize_state(&state)).unwrap(), state);
        assert!(parse_state("nope\n").is_err());
    }

    #[test]
    fn folder_sync_two_stores_pull_conflict_delete() {
        let dir = temp_dir("round");
        // Device A publishes two notes.
        let mut a = Store::new();
        let a1 = a.create_note("Shared", "from A", None, 100);
        let a2 = a.create_note("Doomed", "bye", None, 100);
        let mut state_a = SyncState {
            device_id: "laptop".into(),
            ..Default::default()
        };
        let r = sync_with_folder(&mut a, &mut state_a, &dir, 110, None, "2026-12-17").unwrap();
        assert_eq!(r.pushed, 2);

        // Device B (empty) pulls both.
        let mut b = Store::new();
        let mut state_b = SyncState {
            device_id: "phone".into(),
            ..Default::default()
        };
        let r = sync_with_folder(&mut b, &mut state_b, &dir, 120, None, "2026-12-17").unwrap();
        assert_eq!(r.apply.pulled.len(), 2);
        assert_eq!(b.notes.len(), 2);

        // Both edit Shared differently; A deletes Doomed.
        let b_shared = b.notes.iter().find(|n| n.title == "Shared").unwrap().id;
        b.notes.iter_mut().find(|n| n.id == b_shared).unwrap().body = "from B".into();
        a.notes.iter_mut().find(|n| n.id == a1).unwrap().body = "from A v2".into();
        a.trash(a2, 135);
        assert!(a.purge(a2));
        sync_with_folder(&mut a, &mut state_a, &dir, 140, None, "2026-12-17").unwrap();
        let r = sync_with_folder(&mut b, &mut state_b, &dir, 150, None, "2026-12-17").unwrap();
        // Conflict copy kept both edits; delete pulled as trash.
        assert_eq!(r.apply.conflicts.len(), 1);
        assert_eq!(r.apply.pull_deleted.len(), 1);
        let bodies: Vec<&str> = b.notes.iter().map(|n| n.body.as_str()).collect();
        assert!(bodies.contains(&"from B"));
        assert!(bodies.contains(&"from A v2"));
        assert!(
            b.notes
                .iter()
                .find(|n| n.title == "Doomed")
                .unwrap()
                .trashed
        );

        // Second round is a no-op pull-wise (conflict copy pushes).
        let r = sync_with_folder(&mut b, &mut state_b, &dir, 160, None, "2026-12-17").unwrap();
        assert!(r.apply.pulled.is_empty());
        assert!(r.apply.conflicts.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tampered_blob_is_refused() {
        let dir = temp_dir("tamper");
        let mut a = Store::new();
        a.create_note("Real", "real body", None, 100);
        let mut state_a = SyncState {
            device_id: "laptop".into(),
            ..Default::default()
        };
        sync_with_folder(&mut a, &mut state_a, &dir, 110, None, "2026-12-17").unwrap();
        // Tamper with the blob body in the folder.
        let blob = std::fs::read_dir(dir.join("blobs"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        let text = std::fs::read_to_string(&blob).unwrap();
        std::fs::write(&blob, text.replace("real body", "evil body")).unwrap();
        let mut b = Store::new();
        let mut state_b = SyncState {
            device_id: "phone".into(),
            ..Default::default()
        };
        let result = sync_with_folder(&mut b, &mut state_b, &dir, 120, None, "2026-12-17");
        assert!(result.is_err());
        assert!(b.notes.is_empty(), "nothing applied from tampered blob");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
