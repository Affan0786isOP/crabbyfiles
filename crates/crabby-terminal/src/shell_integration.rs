//! Shell integration marks (OSC 133, FinalTerm/WezTerm/Windows
//! Terminal protocol) + OSC 7 working-directory reporting.
//!
//! A shell with integration emits:
//! - `OSC 133 ; A ST` prompt start
//! - `OSC 133 ; B ST` prompt end / command input start
//! - `OSC 133 ; C ST` command output start (command executed)
//! - `OSC 133 ; D ; <exit-code> ST` command finished
//! - `OSC 7 ; file://host/path ST` current working directory
//!
//! This module is the pure state machine: feed it OSC payloads
//! (after `ESC ]`, terminator stripped) tagged with the absolute
//! scrollback line the cursor was on, and it tracks command
//! blocks — prompt line, output range, exit code, duration — for
//! jump-to-prompt navigation, gutter success/failure dots and
//! "copy command output". Honest scope: marks are line-granular
//! (the grid is line based); a shell without integration simply
//! produces no marks and every query degrades to empty.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MarkKind {
    PromptStart,
    CommandStart,
    OutputStart,
    CommandEnd,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandBlock {
    /// Absolute line of the prompt (OSC 133;A).
    pub prompt_line: usize,
    /// Absolute line where output began (OSC 133;C), if seen.
    pub output_line: Option<usize>,
    /// Absolute line where the command finished (OSC 133;D).
    pub end_line: Option<usize>,
    /// Exit code from OSC 133;D;<code>; None while running or
    /// when the shell did not report one.
    pub exit_code: Option<i32>,
    /// Wall-clock milliseconds between C and D, when the caller
    /// supplied timestamps.
    pub duration_ms: Option<u64>,
    started_ms: Option<u64>,
}

impl CommandBlock {
    pub fn is_running(&self) -> bool {
        self.output_line.is_some() && self.end_line.is_none()
    }
    pub fn succeeded(&self) -> Option<bool> {
        self.exit_code.map(|c| c == 0)
    }
    /// Output line range (start..=end) for copy-output, when the
    /// command has finished.
    pub fn output_range(&self) -> Option<(usize, usize)> {
        match (self.output_line, self.end_line) {
            (Some(s), Some(e)) if e >= s => Some((s, e)),
            _ => None,
        }
    }
}

/// Parsed OSC 133 payload.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShellMark {
    pub kind: MarkKind,
    pub exit_code: Option<i32>,
}

/// Parse `133;A` / `133;B` / `133;C` / `133;D[;<code>]` payloads.
/// Extra `;key=value` parameters (WezTerm sends some) are ignored.
pub fn parse_osc133(payload: &str) -> Option<ShellMark> {
    let rest = payload.strip_prefix("133;")?;
    let mut parts = rest.split(';');
    let kind = match parts.next()? {
        "A" => MarkKind::PromptStart,
        "B" => MarkKind::CommandStart,
        "C" => MarkKind::OutputStart,
        "D" => MarkKind::CommandEnd,
        _ => return None,
    };
    let exit_code = if kind == MarkKind::CommandEnd {
        parts.next().and_then(|p| p.trim().parse::<i32>().ok())
    } else {
        None
    };
    Some(ShellMark { kind, exit_code })
}

/// Parse `7;file://host/path` into a local path. Percent-decoding
/// is applied; a non-local host is still returned as the path
/// (the caller decides whether to trust it — for display and for
/// new-tab cwd on the same machine it is what shells emit).
/// Windows drive paths (`file:///C:/Users/…`) lose the leading
/// slash before the drive letter.
pub fn parse_osc7(payload: &str) -> Option<String> {
    let uri = payload.strip_prefix("7;")?;
    let rest = uri.strip_prefix("file://")?;
    // rest = host/path or /path
    let path = match rest.find('/') {
        Some(idx) => &rest[idx..],
        None => return None,
    };
    let decoded = percent_decode(path);
    let b = decoded.as_bytes();
    if b.len() > 2 && b[0] == b'/' && b[1].is_ascii_alphabetic() && b[2] == b':' {
        Some(decoded[1..].to_string())
    } else {
        Some(decoded)
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && (bytes[i + 1] as char).is_ascii_hexdigit()
            && (bytes[i + 2] as char).is_ascii_hexdigit()
        {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("0");
            out.push(u8::from_str_radix(hex, 16).unwrap_or(b'%'));
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Tracks command blocks for one pane.
#[derive(Clone, Debug, Default)]
pub struct ShellIntegration {
    blocks: Vec<CommandBlock>,
    /// Latest OSC 7 cwd reported by the shell.
    pub cwd: Option<String>,
    /// Cap on retained blocks (oldest dropped, like scrollback).
    pub max_blocks: usize,
}

impl ShellIntegration {
    pub fn new() -> ShellIntegration {
        ShellIntegration {
            blocks: Vec::new(),
            cwd: None,
            max_blocks: 500,
        }
    }

    pub fn blocks(&self) -> &[CommandBlock] {
        &self.blocks
    }

    pub fn has_marks(&self) -> bool {
        !self.blocks.is_empty()
    }

    /// Feed one OSC payload observed at absolute `line`, at
    /// `now_ms` (monotonic; only used for durations). Returns true
    /// when the payload was a shell-integration sequence.
    pub fn on_osc(&mut self, payload: &str, line: usize, now_ms: u64) -> bool {
        if let Some(cwd) = parse_osc7(payload) {
            self.cwd = Some(cwd);
            return true;
        }
        let Some(mark) = parse_osc133(payload) else {
            return false;
        };
        match mark.kind {
            MarkKind::PromptStart => {
                // A fresh prompt closes any block left dangling
                // (shell killed mid-command, missing D).
                if let Some(last) = self.blocks.last_mut() {
                    if last.end_line.is_none() && last.output_line.is_some() {
                        last.end_line = Some(line.saturating_sub(1).max(last.prompt_line));
                    }
                }
                self.blocks.push(CommandBlock {
                    prompt_line: line,
                    output_line: None,
                    end_line: None,
                    exit_code: None,
                    duration_ms: None,
                    started_ms: None,
                });
                if self.blocks.len() > self.max_blocks.max(1) {
                    let excess = self.blocks.len() - self.max_blocks.max(1);
                    self.blocks.drain(..excess);
                }
            }
            MarkKind::CommandStart => {
                // Prompt rendered; nothing to record beyond the
                // block existing. If B arrives without A (some
                // shells), start the block here.
                if self.blocks.last().is_none_or(|b| b.end_line.is_some()) {
                    self.blocks.push(CommandBlock {
                        prompt_line: line,
                        output_line: None,
                        end_line: None,
                        exit_code: None,
                        duration_ms: None,
                        started_ms: None,
                    });
                }
            }
            MarkKind::OutputStart => {
                if let Some(last) = self.blocks.last_mut() {
                    if last.output_line.is_none() {
                        last.output_line = Some(line);
                        last.started_ms = Some(now_ms);
                    }
                }
            }
            MarkKind::CommandEnd => {
                if let Some(last) = self.blocks.last_mut() {
                    if last.end_line.is_none() {
                        last.end_line = Some(line);
                        last.exit_code = mark.exit_code;
                        last.duration_ms =
                            last.started_ms.map(|start| now_ms.saturating_sub(start));
                    }
                }
            }
        }
        true
    }

    /// Prompt line strictly above `line` (Ctrl+Up jump-to-prompt).
    pub fn prev_prompt(&self, line: usize) -> Option<usize> {
        self.blocks
            .iter()
            .map(|b| b.prompt_line)
            .filter(|&p| p < line)
            .max()
    }

    /// Prompt line strictly below `line` (Ctrl+Down).
    pub fn next_prompt(&self, line: usize) -> Option<usize> {
        self.blocks
            .iter()
            .map(|b| b.prompt_line)
            .filter(|&p| p > line)
            .min()
    }

    /// Block governing `line` (last prompt at or above it).
    pub fn block_at(&self, line: usize) -> Option<&CommandBlock> {
        self.blocks.iter().rev().find(|b| b.prompt_line <= line)
    }

    /// Most recent finished command's exit code, for the status bar.
    pub fn last_exit_code(&self) -> Option<i32> {
        self.blocks.iter().rev().find_map(|b| b.exit_code)
    }

    /// Shift all recorded lines after scrollback trimming removed
    /// `dropped` lines from the top; blocks entirely above the cut
    /// are discarded.
    pub fn on_scrollback_trim(&mut self, dropped: usize) {
        self.blocks.retain_mut(|b| {
            if b.end_line.is_some_and(|e| e < dropped) {
                return false;
            }
            b.prompt_line = b.prompt_line.saturating_sub(dropped);
            b.output_line = b.output_line.map(|l| l.saturating_sub(dropped));
            b.end_line = b.end_line.map(|l| l.saturating_sub(dropped));
            true
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_marks_and_osc7() {
        assert_eq!(parse_osc133("133;A").unwrap().kind, MarkKind::PromptStart);
        assert_eq!(parse_osc133("133;D;0").unwrap().exit_code, Some(0));
        assert_eq!(parse_osc133("133;D;127").unwrap().exit_code, Some(127));
        assert_eq!(parse_osc133("133;D").unwrap().exit_code, None);
        assert!(parse_osc133("133;Z").is_none());
        assert!(parse_osc133("0;title").is_none());

        assert_eq!(
            parse_osc7("7;file://host/home/roshan/my%20dir").as_deref(),
            Some("/home/roshan/my dir")
        );
        assert_eq!(
            parse_osc7("7;file:///C:/Users/roshan").as_deref(),
            Some("C:/Users/roshan")
        );
        assert!(parse_osc7("7;https://example.com").is_none());
    }

    #[test]
    fn command_lifecycle_and_navigation() {
        let mut si = ShellIntegration::new();
        assert!(!si.on_osc("0;title", 0, 0));
        assert!(si.on_osc("7;file://h/home/roshan", 0, 0));
        assert_eq!(si.cwd.as_deref(), Some("/home/roshan"));

        si.on_osc("133;A", 0, 100);
        si.on_osc("133;B", 0, 100);
        si.on_osc("133;C", 1, 200);
        assert!(si.blocks()[0].is_running());
        si.on_osc("133;D;0", 5, 1450);
        let b = &si.blocks()[0];
        assert_eq!(b.exit_code, Some(0));
        assert_eq!(b.succeeded(), Some(true));
        assert_eq!(b.duration_ms, Some(1250));
        assert_eq!(b.output_range(), Some((1, 5)));

        si.on_osc("133;A", 6, 2000);
        si.on_osc("133;C", 7, 2100);
        si.on_osc("133;D;1", 8, 2200);
        assert_eq!(si.last_exit_code(), Some(1));
        assert_eq!(si.prev_prompt(6), Some(0));
        assert_eq!(si.next_prompt(0), Some(6));
        assert_eq!(si.next_prompt(6), None);
        assert_eq!(si.block_at(7).unwrap().prompt_line, 6);
    }

    #[test]
    fn missing_end_mark_closed_by_next_prompt_and_trim() {
        let mut si = ShellIntegration::new();
        si.on_osc("133;A", 10, 0);
        si.on_osc("133;C", 11, 0);
        // No D (Ctrl+C in some shells): next prompt closes it.
        si.on_osc("133;A", 20, 0);
        assert_eq!(si.blocks()[0].end_line, Some(19));
        assert_eq!(si.blocks()[0].exit_code, None);

        si.on_scrollback_trim(15);
        // First block ended at 19 (>= 15) so it survives, shifted.
        assert_eq!(si.blocks()[0].prompt_line, 0);
        assert_eq!(si.blocks()[1].prompt_line, 5);
        si.on_scrollback_trim(100);
        assert!(si.blocks().is_empty() || si.blocks()[0].prompt_line == 0);
    }

    #[test]
    fn block_cap_enforced() {
        let mut si = ShellIntegration::new();
        si.max_blocks = 3;
        for i in 0..10 {
            si.on_osc("133;A", i * 2, 0);
            si.on_osc("133;D;0", i * 2 + 1, 0);
        }
        assert_eq!(si.blocks().len(), 3);
        assert_eq!(si.blocks()[0].prompt_line, 14);
    }
}
