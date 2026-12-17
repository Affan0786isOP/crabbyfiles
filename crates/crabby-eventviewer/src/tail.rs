//! Live tail/follow for plain log files: poll-based append reader.
//! Detects truncation/rotation (file shrank, or inode changed on
//! Unix) and restarts from the beginning, labelled via `rotated`.
//! Partial last lines are held until their newline arrives, so an
//! event is never emitted half-written. Read-only: never writes to
//! or truncates the followed file.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use crate::{parse_log_text, Event};

pub struct TailWatcher {
    path: PathBuf,
    source_id: String,
    offset: u64,
    inode: Option<u64>,
    partial: String,
    next_id: u64,
}

#[derive(Debug, Default)]
pub struct TailBatch {
    pub events: Vec<Event>,
    /// True when rotation/truncation was detected this poll.
    pub rotated: bool,
}

fn inode_of(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).ok().map(|m| m.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

impl TailWatcher {
    /// Start following at end-of-file (only new lines), or from the
    /// start when `from_start` is set.
    pub fn open(path: &Path, source_id: &str, from_start: bool) -> Result<Self, String> {
        let meta = std::fs::metadata(path)
            .map_err(|e| format!("cannot follow {}: {e}", path.display()))?;
        Ok(TailWatcher {
            path: path.to_path_buf(),
            source_id: source_id.to_string(),
            offset: if from_start { 0 } else { meta.len() },
            inode: inode_of(path),
            partial: String::new(),
            next_id: 1,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Read any appended complete lines. Missing file (mid-rotation)
    /// is an empty batch, not an error; other IO errors surface.
    pub fn poll(&mut self) -> Result<TailBatch, String> {
        let meta = match std::fs::metadata(&self.path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(TailBatch::default()),
            Err(e) => return Err(format!("cannot stat {}: {e}", self.path.display())),
        };
        let mut rotated = false;
        let inode = inode_of(&self.path);
        if meta.len() < self.offset || (self.inode.is_some() && inode != self.inode) {
            // Truncated or replaced: start over, drop held partial.
            self.offset = 0;
            self.partial.clear();
            rotated = true;
        }
        self.inode = inode;
        if meta.len() == self.offset {
            return Ok(TailBatch {
                events: Vec::new(),
                rotated,
            });
        }
        let mut f = std::fs::File::open(&self.path)
            .map_err(|e| format!("cannot open {}: {e}", self.path.display()))?;
        f.seek(SeekFrom::Start(self.offset))
            .map_err(|e| format!("cannot seek {}: {e}", self.path.display()))?;
        let mut buf = Vec::new();
        f.read_to_end(&mut buf)
            .map_err(|e| format!("cannot read {}: {e}", self.path.display()))?;
        self.offset += buf.len() as u64;
        let text = format!("{}{}", self.partial, String::from_utf8_lossy(&buf));
        let (complete, rest) = match text.rfind('\n') {
            Some(i) => (text[..=i].to_string(), text[i + 1..].to_string()),
            None => (String::new(), text),
        };
        self.partial = rest;
        let mut events = parse_log_text(&complete, &self.source_id);
        for e in &mut events {
            e.id = self.next_id;
            self.next_id += 1;
        }
        Ok(TailBatch { events, rotated })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tmp(name: &str) -> PathBuf {
        let p =
            std::env::temp_dir().join(format!("crabby-ev-tail-{}-{name}.log", std::process::id()));
        let _ = std::fs::remove_file(&p);
        p
    }

    #[test]
    fn append_partial_and_rotation() {
        let p = tmp("a");
        std::fs::write(&p, "Jan  1 00:00:01 host sshd[1]: first\n").unwrap();
        let mut w = TailWatcher::open(&p, "file:test", false).unwrap();
        assert!(w.poll().unwrap().events.is_empty(), "starts at EOF");

        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        writeln!(f, "Jan  1 00:00:02 host sshd[1]: second error").unwrap();
        write!(f, "Jan  1 00:00:03 host sshd[1]: partial").unwrap();
        drop(f);
        let b = w.poll().unwrap();
        assert_eq!(b.events.len(), 1);
        assert!(b.events[0].message.contains("second"));
        assert!(!b.rotated);

        let mut f = std::fs::OpenOptions::new().append(true).open(&p).unwrap();
        writeln!(f, " completed").unwrap();
        drop(f);
        let b = w.poll().unwrap();
        assert_eq!(b.events.len(), 1);
        assert!(b.events[0].message.contains("partial completed"));

        // Truncation = rotation restart.
        std::fs::write(&p, "Jan  1 00:00:04 host sshd[1]: after rotate\n").unwrap();
        let b = w.poll().unwrap();
        assert!(b.rotated);
        assert_eq!(b.events.len(), 1);
        assert!(b.events[0].message.contains("after rotate"));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn missing_file_is_empty_batch() {
        let p = tmp("b");
        std::fs::write(&p, "x\n").unwrap();
        let mut w = TailWatcher::open(&p, "file:test", true).unwrap();
        assert_eq!(w.poll().unwrap().events.len(), 1);
        std::fs::remove_file(&p).unwrap();
        assert!(w.poll().unwrap().events.is_empty());
    }
}
