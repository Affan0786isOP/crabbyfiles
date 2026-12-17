//! Saved views: named, persisted filter presets (source, levels,
//! query, provider, time window, sort). Plain-text format, one
//! `key=value` per line inside `[view]` blocks, so users can inspect
//! and hand-edit. Writes are atomic (temp file + rename) and never
//! touch OS logs — this is viewer state only.

use std::path::{Path, PathBuf};

use crate::analytics::EventSort;
use crate::{Filter, Level, LevelSet};

pub const MAX_VIEWS: usize = 64;
pub const MAX_NAME: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavedView {
    pub name: String,
    pub source: Option<String>,
    pub filter: Filter,
    pub sort: EventSort,
}

impl SavedView {
    pub fn new(
        name: &str,
        source: Option<String>,
        filter: Filter,
        sort: EventSort,
    ) -> Result<Self, String> {
        let name = name.trim().to_string();
        if name.is_empty() || name.chars().count() > MAX_NAME {
            return Err(format!("view name must be 1..={MAX_NAME} characters"));
        }
        if name.chars().any(|c| c.is_control() || c == '[' || c == ']') {
            return Err("view name contains illegal characters".into());
        }
        Ok(SavedView {
            name,
            source,
            filter,
            sort,
        })
    }

    /// One-line summary for lists/agent output.
    pub fn summary(&self) -> String {
        let levels: Vec<&str> = Level::ALL
            .iter()
            .filter(|l| self.filter.levels.contains(**l))
            .map(|l| l.label())
            .collect();
        format!(
            "{}: source={} levels={} query={:?} provider={} sort={}",
            self.name,
            self.source.as_deref().unwrap_or("any"),
            if levels.is_empty() {
                "none".into()
            } else {
                levels.join("+")
            },
            self.filter.query,
            self.filter.provider.as_deref().unwrap_or("any"),
            self.sort.label(),
        )
    }
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}
fn unesc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        if c == '\\' {
            match it.next() {
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn serialize_views(views: &[SavedView]) -> String {
    let mut out = String::from("# Crabby Event Viewer saved views v1\n");
    for v in views.iter().take(MAX_VIEWS) {
        out.push_str("[view]\n");
        out.push_str(&format!("name={}\n", esc(&v.name)));
        if let Some(s) = &v.source {
            out.push_str(&format!("source={}\n", esc(s)));
        }
        out.push_str(&format!("levels={}\n", v.filter.levels.0 & 0b1_1111));
        if !v.filter.query.is_empty() {
            out.push_str(&format!("query={}\n", esc(&v.filter.query)));
        }
        if let Some(p) = &v.filter.provider {
            out.push_str(&format!("provider={}\n", esc(p)));
        }
        if let Some(f) = v.filter.from_key {
            out.push_str(&format!("from={f}\n"));
        }
        if let Some(t) = v.filter.to_key {
            out.push_str(&format!("to={t}\n"));
        }
        out.push_str(&format!("sort={}\n", v.sort.label()));
    }
    out
}

/// Tolerant parse: malformed blocks/keys are skipped, never fatal;
/// duplicate names keep the first. Returns (views, skipped_blocks).
pub fn parse_views(text: &str) -> (Vec<SavedView>, usize) {
    let mut views: Vec<SavedView> = Vec::new();
    let mut skipped = 0usize;
    let mut cur: Option<(String, Option<String>, Filter, EventSort)> = None;
    let flush = |cur: &mut Option<(String, Option<String>, Filter, EventSort)>,
                 views: &mut Vec<SavedView>,
                 skipped: &mut usize| {
        if let Some((name, source, filter, sort)) = cur.take() {
            match SavedView::new(&name, source, filter, sort) {
                Ok(v)
                    if !views
                        .iter()
                        .any(|x: &SavedView| x.name.eq_ignore_ascii_case(&v.name))
                        && views.len() < MAX_VIEWS =>
                {
                    views.push(v)
                }
                _ => *skipped += 1,
            }
        }
    };
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line == "[view]" {
            flush(&mut cur, &mut views, &mut skipped);
            cur = Some((String::new(), None, Filter::default(), EventSort::Newest));
            continue;
        }
        let Some((k, val)) = line.split_once('=') else {
            continue;
        };
        let Some((name, source, filter, sort)) = cur.as_mut() else {
            continue;
        };
        match k.trim() {
            "name" => *name = unesc(val.trim()),
            "source" => *source = Some(unesc(val.trim())),
            "levels" => {
                if let Ok(n) = val.trim().parse::<u8>() {
                    filter.levels = LevelSet(n & 0b1_1111);
                }
            }
            "query" => filter.query = unesc(val.trim()),
            "provider" => filter.provider = Some(unesc(val.trim())),
            "from" => filter.from_key = val.trim().parse().ok(),
            "to" => filter.to_key = val.trim().parse().ok(),
            "sort" => *sort = EventSort::parse(val.trim()).unwrap_or(EventSort::Newest),
            _ => {}
        }
    }
    flush(&mut cur, &mut views, &mut skipped);
    (views, skipped)
}

/// Default state path: `$CRABBY_EV_VIEWS`, else
/// `$XDG_CONFIG_HOME/crabby/eventviewer-views.txt`, else
/// `$HOME/.config/crabby/eventviewer-views.txt`.
pub fn default_views_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("CRABBY_EV_VIEWS") {
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    if let Ok(x) = std::env::var("XDG_CONFIG_HOME") {
        if !x.is_empty() {
            return Some(PathBuf::from(x).join("crabby/eventviewer-views.txt"));
        }
    }
    std::env::var("HOME")
        .ok()
        .filter(|h| !h.is_empty())
        .map(|h| PathBuf::from(h).join(".config/crabby/eventviewer-views.txt"))
}

pub fn load_views(path: &Path) -> Result<Vec<SavedView>, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(parse_views(&text).0),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("cannot read saved views {}: {e}", path.display())),
    }
}

/// Atomic save: write sibling temp file, rename over target.
pub fn save_views(path: &Path, views: &[SavedView]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
    }
    let tmp = path.with_extension("txt.tmp");
    std::fs::write(&tmp, serialize_views(views))
        .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("cannot replace {}: {e}", path.display()))
}

/// Insert or replace by name (case-insensitive); enforces MAX_VIEWS.
pub fn upsert_view(views: &mut Vec<SavedView>, view: SavedView) -> Result<(), String> {
    if let Some(slot) = views
        .iter_mut()
        .find(|v| v.name.eq_ignore_ascii_case(&view.name))
    {
        *slot = view;
        return Ok(());
    }
    if views.len() >= MAX_VIEWS {
        return Err(format!("saved-view limit ({MAX_VIEWS}) reached"));
    }
    views.push(view);
    Ok(())
}

pub fn delete_view(views: &mut Vec<SavedView>, name: &str) -> bool {
    let before = views.len();
    views.retain(|v| !v.name.eq_ignore_ascii_case(name.trim()));
    views.len() != before
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> SavedView {
        SavedView::new(
            "Errors only",
            Some("journal".into()),
            Filter {
                query: "sshd failed".into(),
                levels: LevelSet::at_least(Level::Error),
                source: None,
                provider: Some("sshd".into()),
                from_key: Some(100),
                to_key: Some(200),
            },
            EventSort::Oldest,
        )
        .unwrap()
    }

    #[test]
    fn round_trip() {
        let views = vec![sample()];
        let (back, skipped) = parse_views(&serialize_views(&views));
        assert_eq!(skipped, 0);
        assert_eq!(back, views);
    }

    #[test]
    fn tolerant_parse_skips_bad_and_dupes() {
        let text = "[view]\nname=\n[view]\nname=Ok\nlevels=99\nbogus=x\n[view]\nname=ok\n";
        let (views, skipped) = parse_views(text);
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].filter.levels.0, 0b1_1111 & 99);
        assert_eq!(skipped, 2);
    }

    #[test]
    fn name_validation_and_upsert_delete() {
        assert!(SavedView::new("  ", None, Filter::default(), EventSort::Newest).is_err());
        assert!(SavedView::new("[x]", None, Filter::default(), EventSort::Newest).is_err());
        let mut views = vec![sample()];
        let mut v2 = sample();
        v2.filter.query = "changed".into();
        upsert_view(&mut views, v2).unwrap();
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].filter.query, "changed");
        assert!(delete_view(&mut views, "errors ONLY"));
        assert!(!delete_view(&mut views, "errors only"));
    }

    #[test]
    fn file_save_load_atomic() {
        let dir = std::env::temp_dir().join(format!("crabby-ev-views-{}", std::process::id()));
        let path = dir.join("views.txt");
        save_views(&path, &[sample()]).unwrap();
        assert_eq!(load_views(&path).unwrap(), vec![sample()]);
        assert!(!path.with_extension("txt.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
        assert!(load_views(&path).unwrap().is_empty());
    }
}
