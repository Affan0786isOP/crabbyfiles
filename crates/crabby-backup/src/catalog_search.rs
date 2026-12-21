//! Backup catalog search (Leap-47): recorded model shared by GUI, CLI and agent verbs.
//! Partial-base audit: base existed, this manager layer was absent.
//! Honest scope: recorded model only; no catalog was searched and nothing was restored. Strict atomic 0600 sidecar; bounds/duplicates refuse, never clamp; secret-shaped refused.

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
pub const MAX_BYTES: usize = 256 * 1024;
pub const MAX_ENTRIES: usize = 500;
fn valid_text(t: &str, w: &str, m: usize) -> Result<(), String> {
    if t.trim().is_empty() || t.trim() != t {
        return Err(format!("{w} is empty or padded"));
    }
    if t.chars().count() > m {
        return Err(format!("{w} over {m} chars; refusing"));
    }
    if t.chars().any(|c| c.is_control() || c == '|' || c == ';') || crate::has_invisible_format(t) {
        return Err(format!("{w} holds control or separator characters"));
    }
    let l = t.to_ascii_lowercase();
    for x in [
        "password=",
        "password:",
        "token=",
        "secret=",
        "api_key=",
        "apikey=",
        "private key",
        "bearer ",
    ] {
        if l.contains(x) {
            return Err(format!(
                "{w} carries credential-shaped material; refusing to store secrets"
            ));
        }
    }
    if let Some(p) = l.find("://") {
        let a = l[p + 3..].split('/').next().unwrap_or("");
        if a.contains('@') {
            return Err(format!("{w} carries URL credentials; refusing"));
        }
    }
    Ok(())
}
fn num(t: &str, w: &str) -> Result<u64, String> {
    crate::parse_canonical_u64(t).ok_or_else(|| format!("{w} wants a number, got {t:?}"))
}
#[allow(dead_code)]
fn inum(t: &str, w: &str) -> Result<i64, String> {
    let digits = t.strip_prefix('-').unwrap_or(t);
    if digits == "0" && t.starts_with('-') {
        return Err(format!("{w} wants a whole number, got {t:?}"));
    }
    crate::parse_canonical_u64(digits)
        .and_then(|v| {
            if t.starts_with('-') {
                i64::try_from(v).ok().map(|v| -v).or(if v == 1 << 63 {
                    Some(i64::MIN)
                } else {
                    None
                })
            } else {
                i64::try_from(v).ok()
            }
        })
        .ok_or_else(|| format!("{w} wants a whole number, got {t:?}"))
}
fn esc(t: &str) -> String {
    t.replace('%', "%25")
        .replace('|', "%7C")
        .replace('\n', "%0A")
        .replace('\r', "%0D")
}
fn unesc(t: &str) -> Result<String, String> {
    // Strict inverse of esc(): only the canonical codes it
    // emits (%25/%7C/%0A/%0D) decode. Any other %XX (e.g. %2F for a
    // path separator, %00, lowercase spellings) is a forged
    // second spelling of a stored identity/path, refused
    // rather than silently rewritten.
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    while let Some(idx) = rest.find('%') {
        out.push_str(&rest[..idx]);
        let code = rest[idx..]
            .get(..3)
            .ok_or_else(|| "bad escape at end of catalog_search file".to_string())?;
        out.push(match code {
            "%25" => '%',
            "%7C" => '|',
            "%0A" => '\n',
            "%0D" => '\r',
            _ => {
                return Err(format!(
                    "non-canonical escape {code:?} in catalog_search file"
                ))
            }
        });
        rest = &rest[idx + 3..];
    }
    out.push_str(rest);
    Ok(out)
}
fn one_of(v: &str, a: &[&str], w: &str) -> Result<(), String> {
    if a.contains(&v) {
        Ok(())
    } else {
        Err(format!("{w} {v:?} wants one of {}; refusing", a.join("|")))
    }
}
fn bounded(v: u64, m: u64, w: &str) -> Result<(), String> {
    if v > m {
        Err(format!("{w} {v} over {m}; refusing"))
    } else {
        Ok(())
    }
}
#[allow(dead_code)]
fn yes_no(v: &str, w: &str) -> Result<bool, String> {
    match v {
        "yes" => Ok(true),
        "no" => Ok(false),
        _ => Err(format!("{w} {v:?} wants yes|no; refusing")),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogQuery {
    pub name: String,
    pub scope: String,
    pub pattern: String,
    pub matches: u64,
    pub snapshot: String,
    pub state: String,
}
impl CatalogQuery {
    pub fn validate(&self) -> Result<(), String> {
        valid_text(&self.name, "catalog query name", 80)?;
        valid_text(&self.pattern, "catalog pattern", 200)?;
        valid_text(&self.snapshot, "catalog snapshot", 80)?;
        one_of(
            &self.scope,
            &["files", "snapshots", "jobs"],
            "catalog scope",
        )?;
        one_of(&self.state, &["saved", "stale", "empty"], "catalog state")?;
        bounded(self.matches, 10000000, "catalog matches")?;
        if self.state == "empty" && self.matches > 0 {
            return Err(format!(
                "catalog query {} marked empty with {} match(es); refusing",
                self.name, self.matches
            ));
        }
        Ok(())
    }
    pub fn parse_spec(spec: &str) -> Result<Self, String> {
        let p: Vec<&str> = spec.split('|').collect();
        if p.len() != 6 {
            return Err(format!("catalog_search spec {spec:?} wants name|scope(files|snapshots|jobs)|pattern|matches|snapshot|state(saved|stale|empty)"));
        }
        let e = Self {
            name: p[0].into(),
            scope: p[1].into(),
            pattern: p[2].into(),
            matches: num(p[3], "catalog matches")?,
            snapshot: p[4].into(),
            state: p[5].into(),
        };
        e.validate()?;
        Ok(e)
    }
    pub fn spec(&self) -> String {
        format!(
            "{}|{}|{}|{}|{}|{}",
            self.name, self.scope, self.pattern, self.matches, self.snapshot, self.state
        )
    }
    pub fn line(&self) -> String {
        format!(
            "{} {} search {:?} in {}: {} match(es), {}",
            self.name, self.scope, self.pattern, self.snapshot, self.matches, self.state
        )
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogSearchBook {
    pub owner: String,
    pub header: u64,
    pub entries: Vec<CatalogQuery>,
}
impl Default for CatalogSearchBook {
    fn default() -> Self {
        Self {
            owner: "job".into(),
            header: 0,
            entries: Vec::new(),
        }
    }
}
impl CatalogSearchBook {
    pub fn validate(&self) -> Result<(), String> {
        valid_text(&self.owner, "catalog_search owner", 120)?;
        bounded(self.header, 1000000, "max_results")?;
        if self.entries.len() > MAX_ENTRIES {
            return Err("too many entries; refusing".into());
        }
        for (i, e) in self.entries.iter().enumerate() {
            e.validate()?;
            if self.entries[..i].iter().any(|x| x.name == e.name) {
                return Err(format!(
                    "catalog_search {} recorded twice; refusing duplicate",
                    e.name
                ));
            }
        }
        Ok(())
    }
    pub fn record_entry(&mut self, spec: &str) -> Result<String, String> {
        let e = CatalogQuery::parse_spec(spec)?;
        if self.entries.len() >= MAX_ENTRIES {
            return Err("too many entries; refusing".into());
        }
        if self.entries.iter().any(|x| x.name == e.name) {
            return Err(format!(
                "catalog_search {} already recorded; refusing duplicate",
                e.name
            ));
        }
        let l = e.line();
        self.entries.push(e);
        self.validate()?;
        Ok(l)
    }
    pub fn parse_spec(owner: &str, header: &str, entries: &str) -> Result<Self, String> {
        let mut b = Self {
            owner: owner.into(),
            ..Default::default()
        };
        if !header.is_empty() {
            b.header = num(header, "max_results")?
        }
        // Whole-empty entries spec = no entries; empty entries
        // between separators poison, never filtered away.
        if !entries.is_empty() {
            for p in entries.split(';') {
                b.record_entry(p)?;
            }
        }
        b.validate()?;
        Ok(b)
    }
    pub fn apply_record(&mut self, spec: &str) -> Result<Vec<String>, String> {
        if let Some(rest) = spec.strip_prefix("state:") {
            let (k, v) = rest
                .rsplit_once(':')
                .ok_or("state step wants state:<key>:<state>")?;
            let e = self
                .entries
                .iter_mut()
                .find(|e| e.name == k)
                .ok_or_else(|| format!("no catalog_search {k} recorded; refusing"))?;
            let mut c = e.clone();
            c.state = v.into();
            c.validate()?;
            *e = c;
            let l = e.line();
            self.validate()?;
            return Ok(vec![
                format!("Updated {l} in {:?}.", self.owner),
                "Recorded model only: no catalog was searched and nothing was restored.".into(),
            ]);
        }
        let l = self.record_entry(spec)?;
        self.validate()?;
        Ok(vec![
            format!("Recorded {l} in {:?}.", self.owner),
            "Recorded model only: no catalog was searched and nothing was restored.".into(),
        ])
    }
    pub fn ordered(&self) -> Vec<&CatalogQuery> {
        let mut v: Vec<_> = self.entries.iter().collect();
        v.sort_by(|a, b| a.name.cmp(&b.name));
        v
    }
    pub fn findings(&self) -> Vec<String> {
        let mut l = Vec::new();
        if self.entries.is_empty() {
            l.push("empty: no catalog_search entries recorded".into())
        }
        for e in self.ordered() {
            if e.state == "stale" {
                l.push(format!(
                    "stale: catalog query {} predates the latest snapshot",
                    e.name
                ))
            }
            if e.matches == 0 {
                l.push(format!(
                    "no-matches: catalog query {} found nothing",
                    e.name
                ))
            }
            if self.header > 0 && e.matches > self.header {
                l.push(format!(
                    "truncated: catalog query {} has {} match(es) over limit {}",
                    e.name, e.matches, self.header
                ))
            }
            if e.pattern == "*" || e.pattern == "**" {
                l.push(format!(
                    "wildcard: catalog query {} matches everything",
                    e.name
                ))
            }
        }
        if l.is_empty() {
            l.push(format!(
                "Backup catalog search audit clean: {} entr(ies).",
                self.entries.len()
            ))
        }
        l
    }
    pub fn plan(&self) -> Vec<String> {
        let mut l = vec![format!("Backup catalog search plan for {:?}:", self.owner)];
        for e in self.ordered() {
            l.push(format!(
                "  search {} catalog for {:?} in snapshot {}, cap {} result(s)",
                e.scope, e.pattern, e.snapshot, self.header
            ))
        }
        l.push("Plan only: no catalog was searched and nothing was restored.".into());
        l
    }
    pub fn summary(&self) -> String {
        format!(
            "catalog_search: {:?}, {} entr(ies), max_results {}",
            self.owner,
            self.entries.len(),
            self.header
        )
    }
    pub fn lines(&self, max: usize) -> Vec<String> {
        let mut l = vec![self.summary()];
        l.extend(
            self.ordered()
                .iter()
                .take(max)
                .map(|e| format!("  {}", e.line())),
        );
        l.extend(self.findings().into_iter().take(max));
        l.extend(self.plan().into_iter().take(max));
        l.push("Recorded model only: no catalog was searched and nothing was restored.".into());
        l
    }
    pub fn demo() -> Self {
        Self::parse_spec("nightly","100","Invoices|files|invoice-2026|42|snap-21000|saved;Everything|files|*|5000|snap-21000|stale;Missing|files|zzz|0|snap-21000|empty").expect("demo catalog_search valid")
    }
    pub fn encode(&self) -> String {
        let mut o = String::from("crabby-backup-catalog_search v1\n");
        o.push_str(&format!("book: {}|{}\n", esc(&self.owner), self.header));
        for e in &self.entries {
            o.push_str(&format!("entry: {}\n", esc(&e.spec())))
        }
        o
    }
    pub fn decode(text: &str) -> Result<Self, String> {
        let mut lines = text.lines();
        if lines.next() != Some("crabby-backup-catalog_search v1") {
            return Err("catalog_search file has an unknown header".into());
        }
        let mut book: Option<Self> = None;
        for line in lines {
            if let Some(r) = line.strip_prefix("book: ") {
                if book.is_some() {
                    return Err("repeated book record".into());
                }
                let p: Vec<&str> = r.split('|').collect();
                if p.len() != 2 {
                    return Err("malformed book record".into());
                }
                book = Some(Self {
                    owner: unesc(p[0])?,
                    header: num(p[1], "max_results")?,
                    entries: Vec::new(),
                })
            } else if let Some(r) = line.strip_prefix("entry: ") {
                book.as_mut()
                    .ok_or("entry before book")?
                    .record_entry(&unesc(r)?)?;
            } else {
                return Err(format!("unknown record {line:?}"));
            }
        }
        let b = book.ok_or("no book record")?;
        b.validate()?;
        Ok(b)
    }
}
pub const FILE: &str = "catalog-search.txt";
pub fn path(dir: &Path) -> PathBuf {
    dir.join(FILE)
}
pub fn load(dir: &Path) -> Result<Option<CatalogSearchBook>, String> {
    let p = path(dir);
    let m = match fs::symlink_metadata(&p) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", p.display())),
    };
    if m.file_type().is_symlink() || !m.is_file() {
        return Err(format!(
            "{} is not a regular non-symlink file; refusing",
            p.display()
        ));
    }
    let f = crate::open_regular_no_follow(&p).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    f.take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    if buf.len() > MAX_BYTES {
        return Err("file too large".into());
    }
    CatalogSearchBook::decode(&String::from_utf8(buf).map_err(|_| "not UTF-8".to_string())?)
        .map(Some)
}
pub fn save(dir: &Path, book: &CatalogSearchBook) -> Result<PathBuf, String> {
    book.validate()?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let p = path(dir);
    if let Ok(m) = fs::symlink_metadata(&p) {
        if m.file_type().is_symlink() || !m.is_file() {
            return Err("refusing to overwrite non-regular file".into());
        }
    }
    use std::sync::atomic::{AtomicU64, Ordering};
    static C: AtomicU64 = AtomicU64::new(0);
    let tmp = dir.join(format!(
        ".catalog_search.tmp-{}-{}",
        std::process::id(),
        C.fetch_add(1, Ordering::Relaxed)
    ));
    {
        let mut o = fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o.open(&tmp).map_err(|e| e.to_string())?;
        f.write_all(book.encode().as_bytes())
            .map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    match fs::rename(&tmp, &p) {
        Ok(()) => {
            #[cfg(unix)]
            if let Ok(d) = fs::File::open(dir) {
                let _ = d.sync_all();
            }
            Ok(p)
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
    fn demo_audit_plan_steps() {
        let mut b = CatalogSearchBook::demo();
        let f = b.findings().join("\n");
        assert!(f.contains("truncated: catalog query Everything"), "{f}");
        assert!(b.plan().len() > 2);
        let k = b.entries[0].name.clone();
        let st = b.entries[0].state.clone();
        b.apply_record(&format!("state:{k}:{st}")).unwrap();
        assert!(b.apply_record(&b.entries[0].spec()).is_err());
    }
    #[test]
    fn bounds_refuse() {
        assert!(CatalogSearchBook::parse_spec("S", "0", "X|files|a|3|s|empty").is_err());
        assert!(CatalogSearchBook::parse_spec("password=x", "", "").is_err());
    }
    #[test]
    fn persistence_0600() {
        let b = CatalogSearchBook::demo();
        assert_eq!(CatalogSearchBook::decode(&b.encode()).unwrap(), b);
        assert!(CatalogSearchBook::decode("nope\n").is_err());
        let dir =
            std::env::temp_dir().join(format!("crabby-catalog_search-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        assert_eq!(load(&dir).unwrap(), None);
        save(&dir, &b).unwrap();
        assert_eq!(load(&dir).unwrap(), Some(b));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(path(&dir)).unwrap().permissions().mode() & 0o777,
                0o600
            );
            let t = dir.join("else.txt");
            fs::write(&t, "x").unwrap();
            fs::remove_file(path(&dir)).unwrap();
            std::os::unix::fs::symlink(&t, path(&dir)).unwrap();
            assert!(load(&dir).is_err());
            assert!(save(&dir, &CatalogSearchBook::demo()).is_err());
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn proof148_catalog_spec_exact_no_trim_repair() {
        for bad in [
            " Invoices|files|invoice-2026|42|snap-21000|saved",
            "Invoices| files|invoice-2026|42|snap-21000|saved",
            "Invoices|files|invoice-2026| 42|snap-21000|saved",
            "Invoices|files|invoice-2026|42|snap-21000| saved",
        ] {
            assert!(CatalogQuery::parse_spec(bad).is_err(), "spec {bad:?}");
        }
        // Stored entry records go through the same parser: a
        // padded field in the file must not repair into state.
        assert!(CatalogSearchBook::decode(
            "crabby-backup-catalog_search v1\nbook: nightly|100\nentry:  Invoices%7Cfiles%7Cinvoice-2026%7C42%7Csnap-21000%7Csaved\n"
        )
        .is_err());
        assert!(CatalogSearchBook::parse_spec(" nightly", "100", "").is_err());
        assert!(CatalogSearchBook::parse_spec("nightly", " 100", "").is_err());
        assert!(CatalogSearchBook::parse_spec(
            "nightly",
            "100",
            "Invoices|files|invoice-2026|42|snap-21000|saved;;Missing|files|zzz|0|snap-21000|empty"
        )
        .is_err());
        assert!(
            CatalogQuery::parse_spec("Invoices|files|invoice-2026|42|snap-21000|saved").is_ok()
        );
    }
}

pub use load as load_catalog_search;
pub use path as catalog_search_path;
pub use save as save_catalog_search;
