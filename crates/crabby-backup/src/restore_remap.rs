//! Restore to an alternate location with path remapping
//! (Leap-39): recorded remap rules (source prefix ->
//! alternate prefix, conflict strategy) checked against a
//! recorded file list, shared by the health dialog, the
//! `--restore-remap` CLI and the `restore_remap_plan` /
//! `restore_remap_record` agent verbs.
//!
//! Honest scope: this is a plan over recorded paths and
//! sizes. Nothing is restored, copied or overwritten, no
//! target is probed and free space at the alternate
//! location is not verified; a real restore still runs
//! through the verified restore path with its own
//! confirmation. Persistence is strict atomic owner-only
//! (0600); symlink / corrupt / oversized files are refused
//! and bounds refuse rather than clamp.

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

pub const RESTORE_REMAP_FILE: &str = "restore-remap.txt";
pub const MAX_RESTORE_REMAP_BYTES: usize = 256 * 1024;
pub const MAX_PLANS: usize = 100;
pub const MAX_RULES: usize = 64;
pub const MAX_FILES: usize = 2000;
pub const MAX_PATH_CHARS: usize = 512;
pub const MAX_BYTES: u64 = 1 << 46;

fn valid_text(text: &str, what: &str, max: usize) -> Result<(), String> {
    if text.trim().is_empty() || text.trim() != text {
        return Err(format!("restore remap {what} is empty or padded"));
    }
    if text.chars().count() > max {
        return Err(format!("restore remap {what} over {max} chars; refusing"));
    }
    if text.chars().any(|c| c.is_control()) {
        return Err(format!("restore remap {what} holds control characters"));
    }
    let lower = text.to_ascii_lowercase();
    for marker in ["password=", "token=", "secret=", "api_key=", "private key"] {
        if lower.contains(marker) {
            return Err(format!(
                "restore remap {what} carries {marker} material; refusing to store secrets"
            ));
        }
    }
    Ok(())
}

/// Normalise a recorded path: forward slashes, no trailing
/// slash (except root), no `.`/`..` components. Refuses
/// rather than resolving anything against the filesystem.
pub fn normalise_path(text: &str, what: &str) -> Result<String, String> {
    valid_text(text, what, MAX_PATH_CHARS)?;
    let unified = text.replace('\\', "/");
    for component in unified.split('/') {
        if component == ".." || component == "." {
            return Err(format!(
                "restore remap {what} {text:?} holds a {component:?} component; refusing"
            ));
        }
    }
    let trimmed = unified.trim_end_matches('/');
    if trimmed.is_empty() {
        return Ok("/".to_string());
    }
    Ok(trimmed.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConflictStrategy {
    Skip,
    Rename,
    OverwritePlan,
}

impl ConflictStrategy {
    pub fn parse(text: &str) -> Result<ConflictStrategy, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "skip" => Ok(ConflictStrategy::Skip),
            "rename" => Ok(ConflictStrategy::Rename),
            "overwrite-plan" | "overwrite" => Ok(ConflictStrategy::OverwritePlan),
            other => Err(format!(
                "restore remap conflict strategy wants skip|rename|overwrite-plan, got {other:?}"
            )),
        }
    }
    pub fn key(&self) -> &'static str {
        match self {
            ConflictStrategy::Skip => "skip",
            ConflictStrategy::Rename => "rename",
            ConflictStrategy::OverwritePlan => "overwrite-plan",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemapRule {
    pub from_prefix: String,
    pub to_prefix: String,
    pub conflict: ConflictStrategy,
}

impl RemapRule {
    pub fn validate(&self) -> Result<(), String> {
        normalise_path(&self.from_prefix, "source prefix")?;
        normalise_path(&self.to_prefix, "alternate prefix")?;
        if self.from_prefix == self.to_prefix {
            return Err(format!(
                "restore remap rule maps {:?} onto itself; refusing (not an alternate location)",
                self.from_prefix
            ));
        }
        Ok(())
    }
    /// Spec: `from>to:conflict` (paths may hold colons only
    /// in a drive prefix, which the right-split preserves).
    pub fn parse_spec(spec: &str) -> Result<RemapRule, String> {
        let (from, rest) = spec
            .split_once('>')
            .ok_or_else(|| format!("remap rule spec {spec:?} wants from>to:conflict"))?;
        let (to, conflict) = rest
            .rsplit_once(':')
            .ok_or_else(|| format!("remap rule spec {spec:?} wants from>to:conflict"))?;
        let rule = RemapRule {
            from_prefix: normalise_path(from.trim(), "source prefix")?,
            to_prefix: normalise_path(to.trim(), "alternate prefix")?,
            conflict: ConflictStrategy::parse(conflict)?,
        };
        rule.validate()?;
        Ok(rule)
    }
    pub fn line(&self) -> String {
        format!(
            "{} -> {} (on conflict: {})",
            self.from_prefix,
            self.to_prefix,
            self.conflict.key()
        )
    }
    fn map(&self, path: &str) -> Option<String> {
        if path == self.from_prefix {
            return Some(self.to_prefix.clone());
        }
        let rest = path.strip_prefix(&self.from_prefix)?;
        if rest.starts_with('/') {
            Some(format!("{}{}", self.to_prefix, rest))
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreFile {
    pub path: String,
    pub bytes: u64,
}

impl RestoreFile {
    pub fn validate(&self) -> Result<(), String> {
        normalise_path(&self.path, "file path")?;
        if self.bytes > MAX_BYTES {
            return Err(format!(
                "restore remap file {:?} size out of bounds; refusing",
                self.path
            ));
        }
        Ok(())
    }
    /// Spec: `path:bytes` (right-split keeps drive colons).
    pub fn parse_spec(spec: &str) -> Result<RestoreFile, String> {
        let (path, bytes) = spec
            .rsplit_once(':')
            .ok_or_else(|| format!("restore file spec {spec:?} wants path:bytes"))?;
        let file = RestoreFile {
            path: normalise_path(path.trim(), "file path")?,
            bytes: bytes
                .trim()
                .parse()
                .map_err(|_| format!("restore file spec {spec:?} has a bad byte count"))?,
        };
        file.validate()?;
        Ok(file)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestoreRemapPlan {
    pub name: String,
    pub snapshot: String,
    pub rules: Vec<RemapRule>,
    pub files: Vec<RestoreFile>,
}

impl RestoreRemapPlan {
    pub fn validate(&self) -> Result<(), String> {
        valid_text(&self.name, "plan name", 120)?;
        valid_text(&self.snapshot, "snapshot", 160)?;
        if self.rules.is_empty() || self.rules.len() > MAX_RULES {
            return Err(format!(
                "restore remap plan {:?} names {} rule(s); refusing (1..={MAX_RULES})",
                self.name,
                self.rules.len()
            ));
        }
        if self.files.len() > MAX_FILES {
            return Err(format!(
                "restore remap plan {:?} names {} files; refusing (max {MAX_FILES})",
                self.name,
                self.files.len()
            ));
        }
        let mut froms: Vec<&str> = Vec::new();
        for rule in &self.rules {
            rule.validate()?;
            if froms.contains(&rule.from_prefix.as_str()) {
                return Err(format!(
                    "restore remap plan {:?} repeats source prefix {:?}; refusing",
                    self.name, rule.from_prefix
                ));
            }
            froms.push(&rule.from_prefix);
        }
        let mut paths: Vec<&str> = Vec::new();
        for file in &self.files {
            file.validate()?;
            if paths.contains(&file.path.as_str()) {
                return Err(format!(
                    "restore remap plan {:?} repeats file {:?}; refusing",
                    self.name, file.path
                ));
            }
            paths.push(&file.path);
        }
        Ok(())
    }

    /// Rules spec `from>to:conflict;...`, files spec
    /// `path:bytes;...` (files may be empty for a rules-only
    /// plan, which then maps nothing and says so).
    pub fn parse_spec(
        name: &str,
        snapshot: &str,
        rules_spec: &str,
        files_spec: &str,
    ) -> Result<RestoreRemapPlan, String> {
        let mut rules: Vec<RemapRule> = Vec::new();
        for part in rules_spec.split(';').filter(|s| !s.trim().is_empty()) {
            rules.push(RemapRule::parse_spec(part.trim())?);
        }
        let mut files: Vec<RestoreFile> = Vec::new();
        for part in files_spec.split(';').filter(|s| !s.trim().is_empty()) {
            files.push(RestoreFile::parse_spec(part.trim())?);
        }
        let plan = RestoreRemapPlan {
            name: name.trim().to_string(),
            snapshot: snapshot.trim().to_string(),
            rules,
            files,
        };
        plan.validate()?;
        Ok(plan)
    }

    /// Longest-prefix mapping for one recorded path.
    pub fn mapped(&self, path: &str) -> Option<(String, &RemapRule)> {
        let mut best: Option<(String, &RemapRule)> = None;
        for rule in &self.rules {
            if let Some(target) = rule.map(path) {
                let longer = best
                    .as_ref()
                    .is_none_or(|(_, current)| rule.from_prefix.len() > current.from_prefix.len());
                if longer {
                    best = Some((target, rule));
                }
            }
        }
        best
    }

    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.bytes).sum()
    }

    /// Exact alternate-location plan: every mapped target,
    /// unmapped files, target collisions with the governing
    /// conflict strategy, and total bytes. Plan only.
    pub fn plan_lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "Alternate-location restore plan {:?} from snapshot {:?}: {} rule(s), {} recorded file(s), {} total.",
            self.name,
            self.snapshot,
            self.rules.len(),
            self.files.len(),
            crate::human_bytes(self.total_bytes())
        )];
        for rule in &self.rules {
            lines.push(format!("  rule: {}", rule.line()));
        }
        let mut targets: Vec<(String, String, ConflictStrategy)> = Vec::new();
        let mut unmapped = 0usize;
        for file in &self.files {
            match self.mapped(&file.path) {
                Some((target, rule)) => {
                    lines.push(format!(
                        "  {} -> {} ({}, on conflict: {})",
                        file.path,
                        target,
                        crate::human_bytes(file.bytes),
                        rule.conflict.key()
                    ));
                    targets.push((target, file.path.clone(), rule.conflict));
                }
                None => {
                    unmapped += 1;
                    lines.push(format!(
                        "  unmapped: {} matches no rule and would not be restored by this plan",
                        file.path
                    ));
                }
            }
        }
        let mut collisions = 0usize;
        for i in 0..targets.len() {
            for j in (i + 1)..targets.len() {
                if targets[i].0 == targets[j].0 {
                    collisions += 1;
                    lines.push(format!(
                        "  collision: {:?} and {:?} both map to {:?} (governing strategies: {}, {}); resolve before any restore",
                        targets[i].1,
                        targets[j].1,
                        targets[i].0,
                        targets[i].2.key(),
                        targets[j].2.key()
                    ));
                }
            }
        }
        lines.push(format!(
            "Plan summary: {} mapped, {} unmapped, {} collision(s).",
            targets.len(),
            unmapped,
            collisions
        ));
        lines.push(
            "Plan only: nothing was restored, copied or overwritten, the alternate location was not probed and its free space is unverified."
                .into(),
        );
        lines
    }

    pub fn line(&self) -> String {
        format!(
            "{:?} from snapshot {:?}: {} rule(s), {} file(s), {}",
            self.name,
            self.snapshot,
            self.rules.len(),
            self.files.len(),
            crate::human_bytes(self.total_bytes())
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RestoreRemapBook {
    pub plans: Vec<RestoreRemapPlan>,
}

impl RestoreRemapBook {
    pub fn record(&mut self, plan: RestoreRemapPlan) -> Result<String, String> {
        plan.validate()?;
        if self
            .plans
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(&plan.name))
        {
            return Err(format!(
                "restore remap plan {:?} is already recorded; refusing a duplicate",
                plan.name
            ));
        }
        if self.plans.len() >= MAX_PLANS {
            return Err(format!("already {MAX_PLANS} restore remap plans; refusing"));
        }
        let line = plan.line();
        self.plans.push(plan);
        Ok(line)
    }

    pub fn get(&self, name: &str) -> Option<&RestoreRemapPlan> {
        self.plans
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
    }

    pub fn plan_for(&self, name: &str) -> Result<Vec<String>, String> {
        valid_text(name, "plan name", 120)?;
        let plan = self.get(name).ok_or_else(|| {
            format!("no restore remap plan {name:?} recorded; refusing to guess one")
        })?;
        Ok(plan.plan_lines())
    }

    pub fn summary(&self) -> String {
        format!("restore remap: {} recorded plan(s)", self.plans.len())
    }

    pub fn lines(&self, max: usize) -> Vec<String> {
        let mut lines = vec![self.summary()];
        if self.plans.is_empty() {
            lines.push("No alternate-location restore plans recorded yet.".into());
        }
        for plan in self.plans.iter().take(max) {
            lines.push(plan.line());
        }
        lines.push(
            "Plans only: recording or reading a plan restores, copies and overwrites nothing."
                .into(),
        );
        lines
    }

    pub fn demo() -> RestoreRemapBook {
        let mut book = RestoreRemapBook::default();
        let _ = book.record(
            RestoreRemapPlan::parse_spec(
                "Documents to spare drive",
                "2026-12-18T02:00",
                "/home/user/Documents>/mnt/spare/restored-documents:rename;/home/user/Documents/tax>/mnt/spare/tax-vault:skip",
                "/home/user/Documents/report.txt:2048;/home/user/Documents/tax/2025.txt:1024;/home/user/Pictures/cat.png:4096",
            )
            .expect("demo restore remap is valid"),
        );
        book
    }

    pub fn encode(&self) -> String {
        let mut out = String::from("crabby-backup-restore-remap v1\n");
        for plan in &self.plans {
            out.push_str(&format!(
                "plan: {}|{}\n",
                esc(&plan.name),
                esc(&plan.snapshot)
            ));
            for rule in &plan.rules {
                out.push_str(&format!(
                    "rule: {}|{}|{}\n",
                    esc(&rule.from_prefix),
                    esc(&rule.to_prefix),
                    rule.conflict.key()
                ));
            }
            for file in &plan.files {
                out.push_str(&format!("file: {}|{}\n", esc(&file.path), file.bytes));
            }
            out.push_str("end\n");
        }
        out
    }

    pub fn decode(text: &str) -> Result<RestoreRemapBook, String> {
        let mut lines = text.lines();
        if lines.next() != Some("crabby-backup-restore-remap v1") {
            return Err("restore remap file has an unknown header".into());
        }
        let mut book = RestoreRemapBook::default();
        let mut current: Option<RestoreRemapPlan> = None;
        for line in lines {
            if let Some(rest) = line.strip_prefix("plan: ") {
                if current.is_some() {
                    return Err("restore remap file nests plans; refusing".into());
                }
                let parts: Vec<&str> = rest.split('|').collect();
                if parts.len() != 2 {
                    return Err(format!("restore remap plan record {line:?} is malformed"));
                }
                current = Some(RestoreRemapPlan {
                    name: unesc(parts[0])?,
                    snapshot: unesc(parts[1])?,
                    rules: Vec::new(),
                    files: Vec::new(),
                });
            } else if let Some(rest) = line.strip_prefix("rule: ") {
                let plan = current
                    .as_mut()
                    .ok_or("restore remap file has a rule outside a plan")?;
                let parts: Vec<&str> = rest.split('|').collect();
                if parts.len() != 3 {
                    return Err(format!("restore remap rule record {line:?} is malformed"));
                }
                plan.rules.push(RemapRule {
                    from_prefix: unesc(parts[0])?,
                    to_prefix: unesc(parts[1])?,
                    conflict: ConflictStrategy::parse(parts[2])?,
                });
            } else if let Some(rest) = line.strip_prefix("file: ") {
                let plan = current
                    .as_mut()
                    .ok_or("restore remap file has a file outside a plan")?;
                let parts: Vec<&str> = rest.split('|').collect();
                if parts.len() != 2 {
                    return Err(format!("restore remap file record {line:?} is malformed"));
                }
                plan.files.push(RestoreFile {
                    path: unesc(parts[0])?,
                    bytes: parts[1]
                        .parse()
                        .map_err(|_| "restore remap file has a bad byte count".to_string())?,
                });
            } else if line == "end" {
                let plan = current
                    .take()
                    .ok_or("restore remap file ends a plan that never started")?;
                book.record(plan)?;
            } else {
                return Err(format!("restore remap file has an unknown record {line:?}"));
            }
        }
        if current.is_some() {
            return Err("restore remap file ends inside a plan; refusing".into());
        }
        Ok(book)
    }
}

fn esc(text: &str) -> String {
    text.replace('%', "%25")
        .replace('|', "%7C")
        .replace('\n', "%0A")
        .replace('\r', "%0D")
}

fn unesc(text: &str) -> Result<String, String> {
    // Strict inverse of esc(): only the canonical codes it
    // emits (%25/%7C/%0A/%0D) decode. Any other %XX (e.g. %2F for a
    // path separator, %00, lowercase spellings) is a forged
    // second spelling of a stored identity/path, refused
    // rather than silently rewritten.
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(idx) = rest.find('%') {
        out.push_str(&rest[..idx]);
        let code = rest[idx..]
            .get(..3)
            .ok_or_else(|| "bad escape at end of restore_remap file".to_string())?;
        out.push(match code {
            "%25" => '%',
            "%7C" => '|',
            "%0A" => '\n',
            "%0D" => '\r',
            _ => {
                return Err(format!(
                    "non-canonical escape {code:?} in restore_remap file"
                ))
            }
        });
        rest = &rest[idx + 3..];
    }
    out.push_str(rest);
    Ok(out)
}

pub fn restore_remap_path(dir: &Path) -> PathBuf {
    dir.join(RESTORE_REMAP_FILE)
}

pub fn load_restore_remap(dir: &Path) -> Result<Option<RestoreRemapBook>, String> {
    let path = restore_remap_path(dir);
    let meta = match fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Err(format!(
            "restore remap {} is not a regular non-symlink file; refusing",
            path.display()
        ));
    }
    let file = fs::File::open(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut buf = Vec::new();
    file.take(MAX_RESTORE_REMAP_BYTES as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if buf.len() > MAX_RESTORE_REMAP_BYTES {
        return Err(format!(
            "restore remap file {} is too large",
            path.display()
        ));
    }
    let text = String::from_utf8(buf)
        .map_err(|_| format!("restore remap file {} is not UTF-8", path.display()))?;
    RestoreRemapBook::decode(&text).map(Some)
}

pub fn save_restore_remap(dir: &Path, book: &RestoreRemapBook) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let path = restore_remap_path(dir);
    if let Ok(meta) = fs::symlink_metadata(&path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            return Err(format!(
                "restore remap {} is not a regular non-symlink file; refusing to overwrite",
                path.display()
            ));
        }
    }
    use std::sync::atomic::{AtomicU64, Ordering};
    static SAVE_COUNTER: AtomicU64 = AtomicU64::new(0);
    let tmp = dir.join(format!(
        ".restore-remap.tmp-{}-{}",
        std::process::id(),
        SAVE_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    {
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut f = options.open(&tmp).map_err(|e| e.to_string())?;
        f.write_all(book.encode().as_bytes())
            .map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    match fs::rename(&tmp, &path) {
        Ok(()) => {
            #[cfg(unix)]
            if let Ok(d) = fs::File::open(dir) {
                let _ = d.sync_all();
            }
            Ok(path)
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn longest_prefix_unmapped_and_collisions_named() {
        let book = RestoreRemapBook::demo();
        let plan = book
            .plan_for("Documents to spare drive")
            .unwrap()
            .join("\n");
        assert!(
            plan.contains(
                "/home/user/Documents/report.txt -> /mnt/spare/restored-documents/report.txt"
            ),
            "{plan}"
        );
        assert!(
            plan.contains("/home/user/Documents/tax/2025.txt -> /mnt/spare/tax-vault/2025.txt"),
            "{plan}"
        );
        assert!(
            plan.contains("unmapped: /home/user/Pictures/cat.png"),
            "{plan}"
        );
        assert!(
            plan.contains("2 mapped, 1 unmapped, 0 collision(s)"),
            "{plan}"
        );
        assert!(plan.contains("Plan only"), "{plan}");

        let colliding = RestoreRemapPlan::parse_spec(
            "collide",
            "snap-1",
            "/a>/out:skip;/b>/out:rename",
            "/a/x.txt:1;/b/x.txt:2",
        )
        .unwrap();
        let lines = colliding.plan_lines().join("\n");
        assert!(lines.contains("collision:"), "{lines}");
        assert!(lines.contains("1 collision(s)"), "{lines}");
    }

    #[test]
    fn duplicates_self_map_and_traversal_refuse() {
        let mut book = RestoreRemapBook::demo();
        let dup = book.plans[0].clone();
        assert!(book.record(dup).is_err());
        assert!(RemapRule::parse_spec("/a>/a:skip").is_err());
        assert!(RestoreFile::parse_spec("/a/../etc/passwd:1").is_err());
        assert!(RestoreRemapPlan::parse_spec("p", "s", "", "/a:1").is_err());
        assert!(book.plan_for("missing").is_err());
    }

    #[test]
    fn encode_decode_corrupt_and_persistence_0600() {
        let book = RestoreRemapBook::demo();
        assert_eq!(RestoreRemapBook::decode(&book.encode()).unwrap(), book);
        assert!(RestoreRemapBook::decode("nope\n").is_err());
        assert!(RestoreRemapBook::decode(&format!("{}junk\n", book.encode())).is_err());
        let dir = std::env::temp_dir().join(format!(
            "crabby-backup-restore-remap-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(load_restore_remap(&dir).unwrap(), None);
        save_restore_remap(&dir, &book).unwrap();
        assert_eq!(load_restore_remap(&dir).unwrap(), Some(book.clone()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(restore_remap_path(&dir))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
            let target = dir.join("elsewhere.txt");
            fs::write(&target, book.encode()).unwrap();
            fs::remove_file(restore_remap_path(&dir)).unwrap();
            std::os::unix::fs::symlink(&target, restore_remap_path(&dir)).unwrap();
            assert!(load_restore_remap(&dir).is_err());
            assert!(save_restore_remap(&dir, &book).is_err());
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
