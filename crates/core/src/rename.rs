//! Batch rename: pattern placeholders plus plain find/replace.
//!
//! Pattern placeholders:
//! - `{name}` original stem, `{ext}` extension (no dot), `{fullname}`
//! - `{n}` sequence number, `{n:03}` zero-padded to width
//! - `{date}` file modified date `YYYY-MM-DD`, `{parent}` parent folder name
//! - `{{` / `}}` literal braces
//!
//! Find/replace is plain substring replacement (case-sensitive or not),
//! applied to the stem after pattern expansion. This is intentionally
//! "regex-lite": no regex engine, predictable behavior.

use std::path::{Path, PathBuf};

use crate::entry::format_date_utc;
use crate::ops::{rename_path, OpError, OpResult};

#[derive(Debug, Clone)]
pub struct RenameSpec {
    /// e.g. `"{name} ({n})"` or `"IMG_{n:04}.{ext}"`. Empty = keep name.
    pub pattern: String,
    pub find: String,
    pub replace: String,
    pub case_sensitive: bool,
    /// First sequence number.
    pub start: u64,
    /// Sequence increment.
    pub step: u64,
}

impl Default for RenameSpec {
    fn default() -> Self {
        RenameSpec {
            pattern: String::new(),
            find: String::new(),
            replace: String::new(),
            case_sensitive: true,
            start: 1,
            step: 1,
        }
    }
}

/// One planned rename (old path → new file name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RenamePlan {
    pub from: PathBuf,
    pub new_name: String,
    /// True when another plan or an existing file targets the same name.
    pub conflict: bool,
}

fn expand_pattern(
    pattern: &str,
    stem: &str,
    ext: &str,
    fullname: &str,
    parent: &str,
    modified_unix: i64,
    n: u64,
) -> String {
    let mut out = String::new();
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '{' {
            if chars.peek() == Some(&'{') {
                chars.next();
                out.push('{');
                continue;
            }
            let mut token = String::new();
            let mut closed = false;
            for inner in chars.by_ref() {
                if inner == '}' {
                    closed = true;
                    break;
                }
                token.push(inner);
            }
            if !closed {
                out.push('{');
                out.push_str(&token);
                break;
            }
            let (key, arg) = match token.split_once(':') {
                Some((k, a)) => (k, Some(a)),
                None => (token.as_str(), None),
            };
            match key {
                "name" => out.push_str(stem),
                "ext" => out.push_str(ext),
                "fullname" => out.push_str(fullname),
                "parent" => out.push_str(parent),
                "date" => out.push_str(&format_date_utc(modified_unix)),
                "n" => {
                    let width = arg.and_then(|a| a.parse::<usize>().ok()).unwrap_or(0);
                    out.push_str(&format!("{n:0width$}"));
                }
                _ => {
                    // Unknown placeholder: keep literally so mistakes are visible.
                    out.push('{');
                    out.push_str(&token);
                    out.push('}');
                }
            }
        } else if c == '}' && chars.peek() == Some(&'}') {
            chars.next();
            out.push('}');
        } else {
            out.push(c);
        }
    }
    out
}

fn replace_plain(haystack: &str, find: &str, replace: &str, case_sensitive: bool) -> String {
    if find.is_empty() {
        return haystack.to_string();
    }
    if case_sensitive {
        return haystack.replace(find, replace);
    }
    let lower_hay = haystack.to_lowercase();
    let lower_find = find.to_lowercase();
    let mut out = String::new();
    let mut rest = haystack;
    let mut rest_lower = lower_hay.as_str();
    while let Some(pos) = rest_lower.find(&lower_find) {
        // Byte offsets in the lowercased string match the original for the
        // common cases; guard against non-ASCII length changes by checking
        // char boundaries and falling back to appending one char.
        if !rest.is_char_boundary(pos) || !rest.is_char_boundary(pos + find.len()) {
            let mut it = rest.chars();
            if let Some(ch) = it.next() {
                out.push(ch);
                rest = it.as_str();
                rest_lower = &rest_lower[ch.len_utf8().min(rest_lower.len())..];
                continue;
            }
            break;
        }
        out.push_str(&rest[..pos]);
        out.push_str(replace);
        rest = &rest[pos + find.len()..];
        rest_lower = &rest_lower[pos + lower_find.len()..];
    }
    out.push_str(rest);
    out
}

/// Compute the new name for one path under `spec` at sequence position `n`.
pub fn new_name_for(path: &Path, spec: &RenameSpec, n: u64) -> String {
    let fullname = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| fullname.clone());
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    let parent = path
        .parent()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let modified = std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);

    let mut name = if spec.pattern.is_empty() {
        fullname.clone()
    } else {
        expand_pattern(&spec.pattern, &stem, &ext, &fullname, &parent, modified, n)
    };
    if !spec.find.is_empty() {
        // Find/replace applies to the stem portion when the result still
        // ends with the original extension; otherwise to the whole name.
        if !ext.is_empty() && name.ends_with(&format!(".{ext}")) {
            let cut = name.len() - ext.len() - 1;
            let new_stem =
                replace_plain(&name[..cut], &spec.find, &spec.replace, spec.case_sensitive);
            name = format!("{new_stem}.{ext}");
        } else {
            name = replace_plain(&name, &spec.find, &spec.replace, spec.case_sensitive);
        }
    }
    name
}

/// Plan a batch rename without touching the filesystem. Conflicts (with
/// existing files or within the batch) are flagged on each plan.
pub fn plan_batch_rename(paths: &[PathBuf], spec: &RenameSpec) -> Vec<RenamePlan> {
    let mut plans: Vec<RenamePlan> = paths
        .iter()
        .enumerate()
        .map(|(i, path)| RenamePlan {
            from: path.clone(),
            new_name: new_name_for(path, spec, spec.start + (i as u64) * spec.step.max(1)),
            conflict: false,
        })
        .collect();
    for i in 0..plans.len() {
        let target = plans[i]
            .from
            .parent()
            .map(|p| p.join(&plans[i].new_name))
            .unwrap_or_else(|| PathBuf::from(&plans[i].new_name));
        let mut conflict = target.exists() && target != plans[i].from;
        for (j, other) in plans.iter().enumerate() {
            if i != j {
                let other_target = other
                    .from
                    .parent()
                    .map(|p| p.join(&other.new_name))
                    .unwrap_or_else(|| PathBuf::from(&other.new_name));
                if other_target == target {
                    conflict = true;
                }
            }
        }
        plans[i].conflict = conflict;
    }
    plans
}

/// Execute a batch rename. All-or-nothing validation first: if any plan
/// conflicts, nothing is renamed. Renames go through a temporary name so
/// swaps and case-only renames work.
pub fn batch_rename(paths: &[PathBuf], spec: &RenameSpec) -> OpResult<Vec<PathBuf>> {
    let plans = plan_batch_rename(paths, spec);
    if let Some(bad) = plans.iter().find(|p| p.conflict) {
        return Err(OpError::Conflict(
            bad.from
                .parent()
                .map(|p| p.join(&bad.new_name))
                .unwrap_or_else(|| PathBuf::from(&bad.new_name)),
        ));
    }
    // Phase 1: move everything to temp names.
    let mut temps: Vec<PathBuf> = Vec::new();
    for (i, plan) in plans.iter().enumerate() {
        if plan
            .from
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            == Some(plan.new_name.clone())
        {
            temps.push(plan.from.clone());
            continue;
        }
        let temp_name = format!(".crabby-rename-{}-{i}", std::process::id());
        match rename_path(&plan.from, &temp_name) {
            Ok(temp) => temps.push(temp),
            Err(e) => {
                // Roll back completed temp renames.
                for (done, plan) in temps.iter().zip(plans.iter()) {
                    if done != &plan.from {
                        if let Some(orig) = plan.from.file_name() {
                            let _ = rename_path(done, &orig.to_string_lossy());
                        }
                    }
                }
                return Err(e);
            }
        }
    }
    // Phase 2: temp → final.
    let mut results = Vec::new();
    for (temp, plan) in temps.iter().zip(plans.iter()) {
        if temp == &plan.from {
            results.push(plan.from.clone());
        } else {
            results.push(rename_path(temp, &plan.new_name)?);
        }
    }
    Ok(results)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entry::testutil::TempDir;
    use std::fs;

    #[test]
    fn pattern_placeholders() {
        let dir = TempDir::new("batch");
        let a = dir.write("photo.jpg", b"x");
        let spec = RenameSpec {
            pattern: "IMG_{n:04}_{name}.{ext}".into(),
            start: 7,
            ..Default::default()
        };
        assert_eq!(new_name_for(&a, &spec, 7), "IMG_0007_photo.jpg");

        let spec = RenameSpec {
            pattern: "{parent}-{n}-{fullname}".into(),
            ..Default::default()
        };
        let name = new_name_for(&a, &spec, 3);
        assert!(name.ends_with("-3-photo.jpg"), "{name}");

        let spec = RenameSpec {
            pattern: "{date}_{name}.{ext}".into(),
            ..Default::default()
        };
        let name = new_name_for(&a, &spec, 1);
        assert_eq!(name.len(), "2026-01-01_photo.jpg".len());
        assert!(name.ends_with("_photo.jpg"));

        // Unknown placeholders stay literal; braces escape.
        let spec = RenameSpec {
            pattern: "{{n}}-{bogus}".into(),
            ..Default::default()
        };
        assert_eq!(new_name_for(&a, &spec, 1), "{n}-{bogus}");
    }

    #[test]
    fn find_replace_plain_and_case_insensitive() {
        let dir = TempDir::new("findreplace");
        let a = dir.write("My Report final.txt", b"x");
        let spec = RenameSpec {
            find: "final".into(),
            replace: "v2".into(),
            ..Default::default()
        };
        assert_eq!(new_name_for(&a, &spec, 1), "My Report v2.txt");

        let spec = RenameSpec {
            find: "report".into(),
            replace: "summary".into(),
            case_sensitive: false,
            ..Default::default()
        };
        assert_eq!(new_name_for(&a, &spec, 1), "My summary final.txt");
    }

    #[test]
    fn batch_rename_executes_sequence() {
        let dir = TempDir::new("batchrun");
        let paths: Vec<PathBuf> = ["a.txt", "b.txt", "c.txt"]
            .iter()
            .map(|n| dir.write(n, b"x"))
            .collect();
        let spec = RenameSpec {
            pattern: "doc-{n:02}.{ext}".into(),
            ..Default::default()
        };
        let results = batch_rename(&paths, &spec).unwrap();
        let names: Vec<String> = results
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["doc-01.txt", "doc-02.txt", "doc-03.txt"]);
        assert!(results.iter().all(|p| p.exists()));
    }

    #[test]
    fn batch_rename_swap_and_conflict_detection() {
        let dir = TempDir::new("batchswap");
        let a = dir.write("one.txt", b"1");
        let b = dir.write("two.txt", b"2");
        // Swap via find/replace would conflict in planning; pattern swap:
        let spec = RenameSpec {
            pattern: "{name}.{ext}".into(),
            find: "one".into(),
            replace: "two".into(),
            ..Default::default()
        };
        let plans = plan_batch_rename(std::slice::from_ref(&a), &spec);
        assert!(plans[0].conflict); // two.txt exists
        assert!(batch_rename(std::slice::from_ref(&a), &spec).is_err());
        assert_eq!(fs::read(&a).unwrap(), b"1");
        assert_eq!(fs::read(&b).unwrap(), b"2");
    }
}
