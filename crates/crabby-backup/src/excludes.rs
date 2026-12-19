//! Path-aware exclude patterns for backup jobs.
//!
//! Until this module, an exclude pattern was only an exact file
//! name or a `*.suffix` file-name test, and it was only ever
//! applied to files and symlinks: a directory named `target` or
//! `node_modules` in the exclude list (the demo Projects job has
//! always listed `target`) did not stop its contents being
//! scanned, hashed and backed up. Patterns are now a small,
//! documented glob language, evaluated against the path of each
//! entry *relative to its source root* (POSIX separators), for
//! directories as well as files and links:
//!
//! - `*.tmp`, `.DS_Store`, `target` — no `/`: matches the entry
//!   name at any depth (the historical meaning, kept). A matching
//!   directory is pruned: its whole subtree is skipped, it is not
//!   recorded in the manifest, and it counts once in
//!   `skipped_excluded` (its contents are not counted one by one).
//! - `build/output`, `docs/*.md` — contains `/`: matches that
//!   relative path starting at any depth, so `docs/*.md` also
//!   matches `notes/docs/x.md`.
//! - `/build/output` — leading `/` anchors the pattern to the
//!   source root: only the top-level `build/output` matches.
//! - `build/` — trailing `/` matches directories only. A symlink
//!   to a directory is not a directory here (links are never
//!   followed), so `link/` does not exclude a link named `link`.
//! - `**` as a whole segment matches zero or more path segments:
//!   `**/cache`, `build/**`, `a/**/b`. `**` inside a segment
//!   (`a**`) is rejected, not silently reinterpreted.
//! - Within a segment, `*` matches any run of characters, `?`
//!   exactly one, and `[...]` a character class with ranges
//!   (`[a-z]`, `[!0-9]`). Matching is case-sensitive on every
//!   platform, as the old exact-name test was. A backslash is a
//!   literal character, except a leading `\!`, which names a file
//!   whose name really starts with `!`.
//! - `!pattern` re-includes: patterns are evaluated in order and
//!   the *last* pattern matching an entry — or any ancestor
//!   directory of it — decides. So `build/` followed by
//!   `!build/keep.txt` backs up `keep.txt` and nothing else under
//!   `build`, while the reverse order excludes everything. An
//!   excluded directory is only pruned outright when no later
//!   negation could re-include something at or under it;
//!   otherwise the scan descends and decides entry by entry, and
//!   the directory is recorded only if something under it is
//!   actually kept (an excluded directory that keeps nothing is
//!   not recreated empty on restore, unlike a directory whose
//!   contents were individually excluded).
//!
//! The source root itself is never excluded by a pattern (it was
//! chosen explicitly); patterns apply to its contents, separately
//! for each source. A source that is a single file or symlink is
//! evaluated by its file name, as before. Empty segments
//! (`a//b`), `.`/`..` segments, unterminated character classes
//! and control characters are rejected when the job is validated,
//! so a malformed pattern fails the jobs file / `--add-job`
//! instead of silently matching nothing.

use crate::Result;

/// Longest pattern a job may carry; real patterns are short, and
/// the bound keeps the matchers' tables small by construction.
pub const MAX_EXCLUDE_PATTERN_LEN: usize = 1024;
/// Most `/`-separated segments a pattern may carry.
pub const MAX_EXCLUDE_SEGMENTS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Token {
    Star,
    AnyChar,
    Literal(char),
    Class {
        negated: bool,
        ranges: Vec<(char, char)>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Segment {
    Glob(Vec<Token>),
    /// `**`: zero or more whole path segments.
    DoubleStar,
}

/// One parsed exclude pattern. Construct via [`ExcludeSet`];
/// the original text stays on the job for the jobs file / UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExcludePattern {
    negated: bool,
    dir_only: bool,
    /// Leading `/`: match from the source root only.
    anchored: bool,
    /// No `/` in the pattern: match the entry name at any depth.
    basename: bool,
    segments: Vec<Segment>,
}

/// A job's parsed exclude list, in author order (last match wins).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExcludeSet {
    patterns: Vec<ExcludePattern>,
}

impl ExcludeSet {
    /// Parse and validate every pattern. The error names the
    /// offending pattern so a jobs-file author can find it.
    pub fn parse_all(patterns: &[String]) -> Result<Self> {
        let mut parsed = Vec::with_capacity(patterns.len());
        for raw in patterns {
            parsed.push(ExcludePattern::parse(raw).map_err(|why| {
                crate::BackupError::Invalid(format!("exclude pattern {raw:?}: {why}"))
            })?);
        }
        Ok(Self { patterns: parsed })
    }

    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty()
    }

    /// Decide one entry: `rel` is its POSIX path relative to the
    /// source root (no leading `/`, never empty), `is_dir` says
    /// whether the entry itself is a directory (a symlink to one
    /// is not). Returns the index of the deciding pattern and
    /// whether it excludes, or `None` when no pattern matches the
    /// entry or any ancestor directory of it.
    pub fn decision(&self, rel: &str, is_dir: bool) -> Option<(usize, bool)> {
        if rel.is_empty() {
            return None;
        }
        let segments: Vec<&str> = rel.split('/').collect();
        let mut decided = None;
        for (index, pattern) in self.patterns.iter().enumerate() {
            if pattern.matches_entry(&segments, is_dir) {
                decided = Some((index, !pattern.negated));
            }
        }
        decided
    }

    pub fn is_excluded(&self, rel: &str, is_dir: bool) -> bool {
        matches!(self.decision(rel, is_dir), Some((_, true)))
    }

    /// Could a negation after pattern `after` re-include the
    /// directory `rel` or anything under it? The scan prunes an
    /// excluded directory only when this is false, so a negation
    /// is never defeated by pruning. Conservative: a basename or
    /// unanchored negation can match at any depth under `rel`, so
    /// it always counts; an anchored negation counts only when
    /// its segments are compatible with `rel` or a path under it.
    pub fn may_reinclude_under(&self, after: usize, rel: &str) -> bool {
        let dir_segments: Vec<&str> = rel.split('/').collect();
        let Some(rest) = after
            .checked_add(1)
            .and_then(|start| self.patterns.get(start..))
        else {
            return false;
        };
        rest.iter()
            .filter(|p| p.negated)
            .any(|p| p.could_match_at_or_under(&dir_segments))
    }
}

impl ExcludePattern {
    fn parse(raw: &str) -> std::result::Result<Self, String> {
        if raw.is_empty() {
            return Err("pattern is empty".into());
        }
        if raw.len() > MAX_EXCLUDE_PATTERN_LEN {
            return Err(format!(
                "pattern is longer than {MAX_EXCLUDE_PATTERN_LEN} bytes"
            ));
        }
        if raw.chars().any(|c| c.is_control()) {
            return Err("pattern contains a control character".into());
        }
        let (negated, body) = if let Some(rest) = raw.strip_prefix("\\!") {
            // `\!name`: a literal leading bang, not a negation.
            (false, format!("!{rest}"))
        } else if let Some(rest) = raw.strip_prefix('!') {
            (true, rest.to_string())
        } else {
            (false, raw.to_string())
        };
        let (dir_only, body) = match body.strip_suffix('/') {
            Some(rest) => (true, rest.to_string()),
            None => (false, body),
        };
        let (anchored, body) = match body.strip_prefix('/') {
            Some(rest) => (true, rest.to_string()),
            None => (false, body),
        };
        if body.is_empty() {
            return Err("pattern names nothing".into());
        }
        let basename = !anchored && !body.contains('/');
        let raw_segments: Vec<&str> = body.split('/').collect();
        if raw_segments.len() > MAX_EXCLUDE_SEGMENTS {
            return Err(format!(
                "pattern has more than {MAX_EXCLUDE_SEGMENTS} segments"
            ));
        }
        let mut segments = Vec::with_capacity(raw_segments.len());
        for segment in raw_segments {
            if segment.is_empty() {
                return Err("pattern contains an empty segment (`//`)".into());
            }
            if segment == "." || segment == ".." {
                return Err(format!(
                    "segment {segment:?} is not allowed; patterns are relative to the source root"
                ));
            }
            if segment == "**" {
                segments.push(Segment::DoubleStar);
            } else if segment.contains("**") {
                return Err("`**` must be a whole segment".into());
            } else {
                segments.push(Segment::Glob(parse_segment(segment)?));
            }
        }
        Ok(Self {
            negated,
            dir_only,
            anchored,
            basename,
            segments,
        })
    }

    /// Match an entry or any ancestor directory of it. Ancestors
    /// are directories by construction, so a dir-only pattern can
    /// match an ancestor of a file (that is what prunes the
    /// subtree) but not the file itself.
    fn matches_entry(&self, segments: &[&str], is_dir: bool) -> bool {
        // Ancestor prefixes first, then the entry itself.
        for end in 1..segments.len() {
            if self.matches_path(&segments[..end]) {
                return true;
            }
        }
        (!self.dir_only || is_dir) && self.matches_path(segments)
    }

    /// Match one concrete relative path (a directory prefix or the
    /// entry itself) against the pattern body, ignoring the
    /// dir-only flag (the caller applies it).
    fn matches_path(&self, path: &[&str]) -> bool {
        if self.basename {
            // One segment by construction; `**` alone matches
            // every name.
            return match &self.segments[0] {
                Segment::DoubleStar => true,
                Segment::Glob(tokens) => segment_matches(tokens, path[path.len() - 1]),
            };
        }
        if self.anchored {
            return segments_match(&self.segments, path);
        }
        // Unanchored path pattern: may start at any depth.
        (0..path.len()).any(|start| segments_match(&self.segments, &path[start..]))
    }

    fn could_match_at_or_under(&self, dir: &[&str]) -> bool {
        if self.basename || !self.anchored {
            // Can match a name / path at any depth under `dir`.
            return true;
        }
        anchored_could_match(&self.segments, dir)
    }
}

/// Can anchored pattern segments match `dir` itself, an ancestor
/// of it, or some path under it? Segment globs are tested against
/// the concrete directory names they would have to align with;
/// once the pattern runs past the directory, its remaining
/// segments can always name something underneath.
fn anchored_could_match(pattern: &[Segment], dir: &[&str]) -> bool {
    // DP over (pattern index, dir index), filled back to
    // front: the naive recursion is exponential in stacked
    // `**` segments (a 28-`**` anchored negation against a
    // 28-deep directory never finishes), and recursion depth
    // grew with directory depth. f(p, d) = pattern[p..] could
    // match at/under dir[d..]; empty pattern or dir means the
    // remaining pattern can name something at/under here.
    let mut f = vec![vec![true; dir.len() + 1]; pattern.len() + 1];
    for pi in (0..pattern.len()).rev() {
        for di in (0..dir.len()).rev() {
            f[pi][di] = match &pattern[pi] {
                Segment::DoubleStar => f[pi + 1][di] || f[pi][di + 1],
                Segment::Glob(tokens) => segment_matches(tokens, dir[di]) && f[pi + 1][di + 1],
            };
        }
    }
    f[0][0]
}

/// Whole-path segment matching with `**`.
fn segments_match(pattern: &[Segment], path: &[&str]) -> bool {
    // DP over (pattern index, path index), filled back to
    // front, so stacked `**` segments stay polynomial and
    // neither pattern nor path depth becomes recursion depth.
    // f(p, s) = pattern[p..] matches path[s..] exactly.
    let mut f = vec![vec![false; path.len() + 1]; pattern.len() + 1];
    f[pattern.len()][path.len()] = true;
    for pi in (0..=pattern.len()).rev() {
        for si in (0..=path.len()).rev() {
            if pi == pattern.len() {
                continue; // only si == path.len() is true, set above
            }
            f[pi][si] = match &pattern[pi] {
                Segment::DoubleStar => f[pi + 1][si] || (si < path.len() && f[pi][si + 1]),
                Segment::Glob(tokens) => {
                    si < path.len() && segment_matches(tokens, path[si]) && f[pi + 1][si + 1]
                }
            };
        }
    }
    f[0][0]
}

/// Tokenize one segment. `[` must open a well-formed class;
/// everything else except `*`/`?` is literal (backslash included).
fn parse_segment(segment: &str) -> std::result::Result<Vec<Token>, String> {
    let chars: Vec<char> = segment.chars().collect();
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '*' => {
                tokens.push(Token::Star);
                i += 1;
            }
            '?' => {
                tokens.push(Token::AnyChar);
                i += 1;
            }
            '[' => {
                let (token, next) = parse_class(&chars, i)?;
                tokens.push(token);
                i = next;
            }
            c => {
                tokens.push(Token::Literal(c));
                i += 1;
            }
        }
    }
    Ok(tokens)
}

/// Parse `[...]` starting at `start` (the `[`). A `]` right after
/// `[` or `[!` is a literal member; `-` at either end is literal;
/// `a-z` is a range and a reversed range is an error.
fn parse_class(chars: &[char], start: usize) -> std::result::Result<(Token, usize), String> {
    let mut i = start + 1;
    let negated = if i < chars.len() && chars[i] == '!' {
        i += 1;
        true
    } else {
        false
    };
    let mut ranges: Vec<(char, char)> = Vec::new();
    // A leading `]` is a member, not the closer.
    if i < chars.len() && chars[i] == ']' {
        ranges.push((']', ']'));
        i += 1;
    }
    loop {
        if i >= chars.len() {
            return Err("unterminated character class `[`".into());
        }
        if chars[i] == ']' {
            if ranges.is_empty() {
                return Err("empty character class `[]`".into());
            }
            return Ok((Token::Class { negated, ranges }, i + 1));
        }
        let lo = chars[i];
        if i + 2 < chars.len() && chars[i + 1] == '-' && chars[i + 2] != ']' {
            let hi = chars[i + 2];
            if lo > hi {
                return Err(format!("reversed character range `{lo}-{hi}`"));
            }
            ranges.push((lo, hi));
            i += 3;
        } else {
            ranges.push((lo, lo));
            i += 1;
        }
    }
}

/// Classic wildcard DP over tokens x text chars, so a segment
/// full of `*` cannot blow up exponentially on a long name.
fn segment_matches(tokens: &[Token], text: &str) -> bool {
    let text: Vec<char> = text.chars().collect();
    // dp[t] = tokens[..t] match the text consumed so far.
    let mut dp = vec![false; tokens.len() + 1];
    dp[0] = true;
    for (t, token) in tokens.iter().enumerate() {
        if matches!(token, Token::Star) {
            dp[t + 1] = dp[t];
        }
    }
    for ch in &text {
        let mut next = vec![false; tokens.len() + 1];
        for (t, token) in tokens.iter().enumerate() {
            next[t + 1] = match token {
                Token::Star => next[t] || dp[t + 1],
                Token::AnyChar => dp[t],
                Token::Literal(c) => dp[t] && c == ch,
                Token::Class { negated, ranges } => {
                    dp[t] && (ranges.iter().any(|(lo, hi)| lo <= ch && ch <= hi) != *negated)
                }
            };
        }
        dp = next;
    }
    dp[tokens.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(patterns: &[&str]) -> ExcludeSet {
        ExcludeSet::parse_all(&patterns.iter().map(|s| s.to_string()).collect::<Vec<_>>()).unwrap()
    }

    #[test]
    fn basename_patterns_keep_their_historical_meaning() {
        let s = set(&["*.tmp", ".DS_Store", "target"]);
        assert!(s.is_excluded("a.tmp", false));
        assert!(s.is_excluded("sub/dir/a.tmp", false));
        assert!(s.is_excluded(".DS_Store", false));
        assert!(s.is_excluded("x/.DS_Store", false));
        assert!(!s.is_excluded("a.tmpx", false));
        assert!(!s.is_excluded("tmp", false));
        // The fix: a directory named `target` is excluded, and so
        // is everything under it, at any depth.
        assert!(s.is_excluded("target", true));
        assert!(s.is_excluded("crates/x/target/debug/app", false));
        assert!(!s.is_excluded("target2", true));
        // A `*.tmp` directory prunes its contents too.
        assert!(s.is_excluded("scratch.tmp/notes.txt", false));
    }

    #[test]
    fn segment_globs_star_question_and_classes() {
        let s = set(&["build-?.log", "[abc]*.o", "file[!0-9].txt", "v[0-9][0-9]"]);
        assert!(s.is_excluded("build-1.log", false));
        assert!(!s.is_excluded("build-12.log", false));
        assert!(s.is_excluded("apple.o", false));
        assert!(!s.is_excluded("date.o", false));
        assert!(s.is_excluded("filex.txt", false));
        assert!(!s.is_excluded("file5.txt", false));
        assert!(s.is_excluded("deep/v42", true));
        assert!(!s.is_excluded("v4", true));
        // `*` matches the empty run and leading dots, as the old
        // suffix test did.
        assert!(set(&["*.tmp"]).is_excluded(".tmp", false));
        // Case-sensitive everywhere.
        assert!(!set(&["target"]).is_excluded("Target", true));
        // A literal leading bang via `\!`.
        let s = set(&["\\!important.txt"]);
        assert!(s.is_excluded("!important.txt", false));
        assert!(!s.is_excluded("important.txt", false));
    }

    #[test]
    fn path_patterns_anchor_and_float() {
        let floating = set(&["docs/*.md"]);
        assert!(floating.is_excluded("docs/a.md", false));
        assert!(floating.is_excluded("notes/docs/a.md", false));
        assert!(!floating.is_excluded("docs/sub/a.md", false));
        assert!(!floating.is_excluded("docs/a.txt", false));

        let anchored = set(&["/docs/*.md"]);
        assert!(anchored.is_excluded("docs/a.md", false));
        assert!(!anchored.is_excluded("notes/docs/a.md", false));

        let anchored_dir = set(&["/build"]);
        assert!(anchored_dir.is_excluded("build/out.bin", false));
        assert!(!anchored_dir.is_excluded("x/build/out.bin", false));
    }

    #[test]
    fn double_star_segments() {
        let s = set(&["**/cache", "build/**", "a/**/b.txt"]);
        assert!(s.is_excluded("cache", true));
        assert!(s.is_excluded("x/y/cache/data", false));
        assert!(s.is_excluded("build", true));
        assert!(s.is_excluded("build/x/y/z", false));
        assert!(s.is_excluded("a/b.txt", false));
        assert!(s.is_excluded("a/x/y/b.txt", false));
        assert!(!s.is_excluded("a/x/y/c.txt", false));
        assert!(!s.is_excluded("other/b.txt", false));
        // `**` alone excludes everything.
        assert!(set(&["**"]).is_excluded("anything/at/all", false));
    }

    #[test]
    fn dir_only_patterns_do_not_match_files_or_links() {
        let s = set(&["build/"]);
        assert!(s.is_excluded("build", true));
        assert!(s.is_excluded("build/out.bin", false));
        // A file (or a symlink, reported is_dir=false) named
        // `build` is not matched by `build/`.
        assert!(!s.is_excluded("build", false));
        assert!(!s.is_excluded("x/build", false));
    }

    #[test]
    fn last_matching_pattern_decides() {
        let s = set(&["*.log", "!keep.log"]);
        assert!(s.is_excluded("a.log", false));
        assert!(!s.is_excluded("keep.log", false));
        assert!(!s.is_excluded("sub/keep.log", false));

        let s = set(&["build/", "!build/keep.txt"]);
        assert!(s.is_excluded("build", true));
        assert!(s.is_excluded("build/junk.bin", false));
        assert!(!s.is_excluded("build/keep.txt", false));
        // Reverse order: the exclusion is last, so it wins.
        let s = set(&["!build/keep.txt", "build/"]);
        assert!(s.is_excluded("build/keep.txt", false));
        // Re-including the directory itself re-includes contents
        // (the negation matches the ancestor).
        let s = set(&["build/", "!build"]);
        assert!(!s.is_excluded("build/anything", false));
    }

    #[test]
    fn may_reinclude_under_gates_pruning() {
        // Anchored negation elsewhere: pruning is safe.
        let s = set(&["build/", "!/other/keep.txt"]);
        let (index, excluded) = s.decision("build", true).unwrap();
        assert!(excluded);
        assert!(!s.may_reinclude_under(index, "build"));
        // Anchored negation under the excluded directory: descend.
        let s = set(&["build/", "!/build/keep.txt"]);
        let (index, _) = s.decision("build", true).unwrap();
        assert!(s.may_reinclude_under(index, "build"));
        // Basename / unanchored negations can match at any depth.
        let s = set(&["build/", "!keep.txt"]);
        let (index, _) = s.decision("build", true).unwrap();
        assert!(s.may_reinclude_under(index, "build"));
        let s = set(&["build/", "!sub/keep.txt"]);
        let (index, _) = s.decision("build", true).unwrap();
        assert!(s.may_reinclude_under(index, "build"));
        // A negation *before* the deciding exclusion cannot
        // re-include (last match wins), so pruning stays safe.
        let s = set(&["!keep.txt", "build/"]);
        let (index, _) = s.decision("build", true).unwrap();
        assert!(!s.may_reinclude_under(index, "build"));
        // Glob segment in an anchored negation.
        let s = set(&["b*/", "!/build/keep.txt"]);
        let (index, _) = s.decision("build", true).unwrap();
        assert!(s.may_reinclude_under(index, "build"));
        let s = set(&["build/", "!/b?ild/keep.txt"]);
        let (index, _) = s.decision("build", true).unwrap();
        assert!(s.may_reinclude_under(index, "build"));
    }

    #[test]
    fn malformed_patterns_are_rejected_by_name() {
        for bad in [
            "", "!", "/", "!/", "a//b", "./a", "a/../b", "a**", "***", "[abc", "[]", "[!]",
            "[z-a]", "a\tb",
        ] {
            let err = ExcludeSet::parse_all(&[bad.to_string()]).unwrap_err();
            assert!(
                err.to_string().contains("exclude pattern"),
                "{bad:?} -> {err}"
            );
        }
        // Well-formed edge cases parse.
        for good in [
            "[]a]",
            "[a-]",
            "[-a]",
            "**",
            "/**",
            "a/**",
            "\\!x",
            "sp ace.txt",
        ] {
            assert!(
                ExcludeSet::parse_all(&[good.to_string()]).is_ok(),
                "{good:?}"
            );
        }
        assert!(set(&["[]a]"]).is_excluded("]", false));
        assert!(set(&["[a-]"]).is_excluded("-", false));
    }

    #[test]
    fn hostile_exclude_inputs_do_not_panic_or_blow_up() {
        // Index past the pattern list (incl. overflow) is "no
        // later negation", not a panic.
        let s = set(&["build/", "!build/keep.txt"]);
        assert!(!s.may_reinclude_under(usize::MAX, "build"));
        assert!(!s.may_reinclude_under(99, "build"));
        // Empty rel path matches nothing, even `*`.
        assert_eq!(set(&["*"]).decision("", false), None);
        // Stacked `**` in an anchored negation: the could-match
        // check must be polynomial, not exponential in segments.
        let pat = format!("!/{}/zzz", vec!["**"; 28].join("/"));
        let s = set(&["x/", &pat]);
        let dir = vec!["a"; 28].join("/");
        assert!(s.may_reinclude_under(0, &dir));
        let deep = vec!["a"; 200].join("/");
        assert!(!set(&["/**/zzz"]).is_excluded(&deep, true));
    }
}
