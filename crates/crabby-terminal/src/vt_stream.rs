//! Incremental (streaming) VT escape-sequence reassembler (Leap-12).
//!
//! `vt.rs` scans a complete buffer in one shot. A live PTY never
//! delivers complete buffers: reads split anywhere — inside a CSI,
//! between `ESC` and `\` of a string terminator, in the middle of a
//! multi-byte UTF-8 character, or inside an OSC 52 payload. Feeding
//! each read to a one-shot scanner misclassifies every split
//! sequence as malformed and, worse, a policy layer built on it
//! (strip-before-replay, clipboard gating) can be evaded by a
//! program that simply writes its sequence in two writes.
//!
//! [`VtStream`] is the missing state machine: feed arbitrary
//! chunks, get completed units out. Design rules, mirroring the
//! rest of the crate:
//!
//! - **Total and panic-free on hostile streams.** Every byte in
//!   every state has a defined transition. `CAN`/`SUB` abort a
//!   sequence (ECMA-48), a fresh `ESC` inside a string that is not
//!   `ST` aborts and resynchronises, C1 bytes are recognised, and
//!   invalid UTF-8 is counted, never unwrapped.
//! - **Bounded pending state.** A CSI parameter run, an OSC/DCS/APC
//!   payload, or a text run cannot grow without limit: past the
//!   cap the unit is reported once as [`StreamEvent::Oversized`]
//!   and further payload bytes are *dropped and counted* until the
//!   terminator, so a never-terminating string costs O(1) memory.
//! - **Classification, not execution.** Completed sequences are
//!   labelled with the same [`crate::vt::SequenceKind`] /
//!   [`crate::vt::Risk`] vocabulary as the one-shot scanner, so a
//!   caller can apply one policy to both paths. Payload bytes of
//!   completed string sequences are returned (capped) because the
//!   consumer — OSC 52 gate, title handler, kitty assembler —
//!   needs them; text is returned as bytes for the grid.
//! - **Chunk-boundary invariance** is the tested invariant: for
//!   any input, feeding it whole and feeding it byte-by-byte
//!   yields the same sequence classification stream (text runs may
//!   be segmented differently, and are coalescible by the caller).
//!
//! Honest limits: this reassembles and classifies; it does not
//! execute sequences against a grid (that is `crate::core`), does
//! not decode sixel/kitty payloads (`graphics.rs`), and treats
//! `ESC` inside a string followed by a non-`\` byte as abort +
//! resync, which matches xterm.

use crate::vt::{Risk, SequenceKind};

/// Largest chunk accepted by one [`VtStream::feed`] call; larger
/// chunks are processed up to the cap and the excess is counted
/// in [`FeedReport::dropped_chunk_bytes`] (never silently eaten:
/// the caller re-feeds the remainder).
pub const MAX_CHUNK_BYTES: usize = 1024 * 1024;
/// Cap on buffered CSI parameter/intermediate bytes.
pub const MAX_CSI_PENDING: usize = 256;
/// Cap on buffered string payload (OSC/DCS/APC/PM/SOS).
pub const MAX_STRING_PENDING: usize = 64 * 1024;
/// Cap on one buffered text run before it is flushed as an event.
pub const MAX_TEXT_PENDING: usize = 16 * 1024;
/// Cap on events returned by one feed; further completed units
/// are counted in [`FeedReport::events_dropped`] and in the
/// running [`StreamStats`], so counts stay exact.
pub const MAX_EVENTS_PER_FEED: usize = 8192;
/// Cap on `ESC` intermediate bytes (`ESC ( ( ( …` floods).
pub const MAX_ESC_INTERMEDIATES: usize = 8;

/// Which string sequence is being accumulated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StringKind {
    Osc,
    Dcs,
    Apc,
    Pm,
    Sos,
}

impl StringKind {
    pub fn name(self) -> &'static str {
        match self {
            StringKind::Osc => "osc",
            StringKind::Dcs => "dcs",
            StringKind::Apc => "apc",
            StringKind::Pm => "pm",
            StringKind::Sos => "sos",
        }
    }
    fn sequence_kind(self) -> SequenceKind {
        match self {
            // OSC is refined by command number at completion.
            StringKind::Osc => SequenceKind::OscOther,
            StringKind::Dcs => SequenceKind::Dcs,
            StringKind::Apc => SequenceKind::Apc,
            StringKind::Pm | StringKind::Sos => SequenceKind::StringOther,
        }
    }
}

/// Why a unit was aborted instead of completed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AbortReason {
    /// `CAN` (0x18) or `SUB` (0x1A) inside a sequence.
    Cancelled,
    /// A fresh `ESC` that did not form `ST` inside a string, or
    /// an `ESC` interrupting a CSI.
    InterruptedByEsc,
    /// A byte that cannot appear in this position (e.g. a C0
    /// control inside CSI parameters other than the aborters).
    InvalidByte,
    /// [`VtStream::finish`] with a sequence still open.
    EndOfStream,
}

impl AbortReason {
    pub fn name(self) -> &'static str {
        match self {
            AbortReason::Cancelled => "cancelled",
            AbortReason::InterruptedByEsc => "interrupted-by-esc",
            AbortReason::InvalidByte => "invalid-byte",
            AbortReason::EndOfStream => "end-of-stream",
        }
    }
}

/// One completed unit from the stream.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamEvent {
    /// Printable text bytes (may contain multi-byte UTF-8; split
    /// characters are held back until complete or proven invalid,
    /// so a text event never ends mid-character unless the bytes
    /// were invalid, which is reported separately).
    Text(Vec<u8>),
    /// A C0 control or DEL in ground state.
    Control(u8),
    /// Bytes that are not valid UTF-8 in ground state.
    InvalidBytes(usize),
    /// A completed CSI sequence.
    Csi {
        kind: SequenceKind,
        private_marker: Option<u8>,
        /// Parameter bytes (`0x30`–`0x3F`), capped.
        params: Vec<u8>,
        /// Intermediate bytes (`0x20`–`0x2F`), capped.
        intermediates: Vec<u8>,
        final_byte: u8,
    },
    /// A completed string sequence (OSC/DCS/APC/PM/SOS). Payload
    /// excludes the introducer and terminator.
    Str {
        kind: SequenceKind,
        string_kind: StringKind,
        osc_command: Option<u32>,
        payload: Vec<u8>,
        /// Payload bytes dropped past the cap (0 normally).
        dropped: usize,
    },
    /// A completed non-CSI/string escape (`ESC c`, `ESC ( B`, …).
    Escape {
        kind: SequenceKind,
        intermediates: Vec<u8>,
        final_byte: u8,
    },
    /// A unit that exceeded its pending cap. Emitted once, at the
    /// moment the cap is crossed; the stream then drops payload
    /// until the unit terminates or aborts.
    Oversized { what: &'static str, cap: usize },
    /// A sequence aborted before completion.
    Aborted {
        what: &'static str,
        reason: AbortReason,
        buffered: usize,
    },
}

impl StreamEvent {
    pub fn kind(&self) -> SequenceKind {
        match self {
            StreamEvent::Text(_) => SequenceKind::Text,
            StreamEvent::Control(_) => SequenceKind::Control,
            StreamEvent::InvalidBytes(_) => SequenceKind::InvalidBytes,
            StreamEvent::Csi { kind, .. } => *kind,
            StreamEvent::Str { kind, .. } => *kind,
            StreamEvent::Escape { kind, .. } => *kind,
            StreamEvent::Oversized { .. } | StreamEvent::Aborted { .. } => SequenceKind::Malformed,
        }
    }
    pub fn risk(&self) -> Risk {
        match self {
            StreamEvent::Oversized { .. } | StreamEvent::Aborted { .. } => Risk::Malformed,
            StreamEvent::Text(_) | StreamEvent::Control(_) => Risk::Benign,
            StreamEvent::InvalidBytes(_) => Risk::Stateful,
            StreamEvent::Csi { kind, .. }
            | StreamEvent::Str { kind, .. }
            | StreamEvent::Escape { kind, .. } => kind_risk(*kind),
        }
    }
}

/// Risk of a sequence kind, mirroring `vt::Sequence::risk`.
pub fn kind_risk(kind: SequenceKind) -> Risk {
    match kind {
        SequenceKind::Text
        | SequenceKind::Control
        | SequenceKind::Sgr
        | SequenceKind::Cursor
        | SequenceKind::Edit => Risk::Benign,
        SequenceKind::InvalidBytes
        | SequenceKind::Mode
        | SequenceKind::Title
        | SequenceKind::WorkingDirectory
        | SequenceKind::Hyperlink
        | SequenceKind::ShellIntegration
        | SequenceKind::Color
        | SequenceKind::Charset
        | SequenceKind::EscapeOther
        | SequenceKind::OscOther
        | SequenceKind::Dcs
        | SequenceKind::Apc
        | SequenceKind::StringOther => Risk::Stateful,
        SequenceKind::Query
        | SequenceKind::Window
        | SequenceKind::Clipboard
        | SequenceKind::Notification => Risk::Sensitive,
        SequenceKind::Malformed => Risk::Malformed,
    }
}

/// Running totals for the life of a stream. All saturating.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamStats {
    pub bytes_fed: u64,
    pub chunks_fed: u64,
    pub text_bytes: u64,
    pub controls: u64,
    pub invalid_bytes: u64,
    pub csi: u64,
    pub strings: u64,
    pub escapes: u64,
    pub oversized: u64,
    pub aborted: u64,
    pub dropped_payload_bytes: u64,
    pub sensitive: u64,
    pub max_risk: Option<Risk>,
}

impl StreamStats {
    fn note(&mut self, event: &StreamEvent) {
        let risk = event.risk();
        if risk == Risk::Sensitive {
            self.sensitive = self.sensitive.saturating_add(1);
        }
        self.max_risk = Some(match self.max_risk {
            Some(prev) if prev >= risk => prev,
            _ => risk,
        });
        match event {
            StreamEvent::Text(b) => {
                self.text_bytes = self.text_bytes.saturating_add(b.len() as u64)
            }
            StreamEvent::Control(_) => self.controls = self.controls.saturating_add(1),
            StreamEvent::InvalidBytes(n) => {
                self.invalid_bytes = self.invalid_bytes.saturating_add(*n as u64)
            }
            StreamEvent::Csi { .. } => self.csi = self.csi.saturating_add(1),
            StreamEvent::Str { dropped, .. } => {
                self.strings = self.strings.saturating_add(1);
                self.dropped_payload_bytes =
                    self.dropped_payload_bytes.saturating_add(*dropped as u64);
            }
            StreamEvent::Escape { .. } => self.escapes = self.escapes.saturating_add(1),
            StreamEvent::Oversized { .. } => self.oversized = self.oversized.saturating_add(1),
            StreamEvent::Aborted { .. } => self.aborted = self.aborted.saturating_add(1),
        }
    }
}

/// Result of one [`VtStream::feed`] call.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FeedReport {
    pub events: Vec<StreamEvent>,
    /// Completed units past [`MAX_EVENTS_PER_FEED`] (counted in
    /// stats, not returned).
    pub events_dropped: usize,
    /// Chunk bytes past [`MAX_CHUNK_BYTES`] that were not
    /// processed; the caller must re-feed them.
    pub dropped_chunk_bytes: usize,
    /// True when the stream is mid-sequence at chunk end (the
    /// normal case for split sequences; not an error).
    pub pending: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum State {
    Ground,
    Esc,
    EscIntermediates {
        buf: Vec<u8>,
        oversized: bool,
    },
    Csi {
        params: Vec<u8>,
        intermediates: Vec<u8>,
        oversized: bool,
    },
    Str {
        kind: StringKind,
        payload: Vec<u8>,
        dropped: usize,
        oversized: bool,
    },
    /// `ESC` seen inside a string; next byte decides ST vs abort.
    StrEsc {
        kind: StringKind,
        payload: Vec<u8>,
        dropped: usize,
    },
}

impl State {
    fn what(&self) -> &'static str {
        match self {
            State::Ground => "ground",
            State::Esc | State::EscIntermediates { .. } => "escape",
            State::Csi { .. } => "csi",
            State::Str { kind, .. } | State::StrEsc { kind, .. } => kind.name(),
        }
    }
    fn buffered(&self) -> usize {
        match self {
            State::Ground | State::Esc => 0,
            State::EscIntermediates { buf, .. } => buf.len(),
            State::Csi {
                params,
                intermediates,
                ..
            } => params.len() + intermediates.len(),
            State::Str { payload, .. } | State::StrEsc { payload, .. } => payload.len(),
        }
    }
}

/// The streaming reassembler. One per PTY direction.
pub struct VtStream {
    state: State,
    text: Vec<u8>,
    /// Incomplete UTF-8 tail held across chunks (≤3 bytes) plus
    /// the expected continuation count / allowed range checks are
    /// done by re-validating the joined bytes.
    utf8_tail: Vec<u8>,
    stats: StreamStats,
}

impl Default for VtStream {
    fn default() -> Self {
        Self::new()
    }
}

impl VtStream {
    pub fn new() -> Self {
        VtStream {
            state: State::Ground,
            text: Vec::new(),
            utf8_tail: Vec::new(),
            stats: StreamStats::default(),
        }
    }

    pub fn stats(&self) -> StreamStats {
        self.stats
    }

    /// True while a sequence (or split UTF-8 character) is open.
    pub fn is_pending(&self) -> bool {
        self.state != State::Ground || !self.utf8_tail.is_empty()
    }

    /// Bytes currently buffered for the open unit (bounded by the
    /// caps; useful for a host memory gauge).
    pub fn pending_bytes(&self) -> usize {
        self.state
            .buffered()
            .saturating_add(self.text.len())
            .saturating_add(self.utf8_tail.len())
    }

    /// Feed one chunk. Never panics; see module docs for caps.
    pub fn feed(&mut self, chunk: &[u8]) -> FeedReport {
        let mut report = FeedReport::default();
        self.stats.chunks_fed = self.stats.chunks_fed.saturating_add(1);
        let (chunk, dropped) = if chunk.len() > MAX_CHUNK_BYTES {
            (&chunk[..MAX_CHUNK_BYTES], chunk.len() - MAX_CHUNK_BYTES)
        } else {
            (chunk, 0)
        };
        report.dropped_chunk_bytes = dropped;
        self.stats.bytes_fed = self.stats.bytes_fed.saturating_add(chunk.len() as u64);
        for &byte in chunk {
            self.step(byte, &mut report);
        }
        // Flush text at chunk end only if it ends on a character
        // boundary; a split character stays in utf8_tail.
        self.flush_text(&mut report, false);
        report.pending = self.is_pending();
        report
    }

    /// End of stream: flush text and report any open sequence as
    /// aborted. The stream is reusable afterwards (ground state).
    pub fn finish(&mut self) -> FeedReport {
        let mut report = FeedReport::default();
        self.flush_text(&mut report, true);
        if !self.utf8_tail.is_empty() {
            let n = self.utf8_tail.len();
            self.utf8_tail.clear();
            self.emit(StreamEvent::InvalidBytes(n), &mut report);
        }
        if self.state != State::Ground {
            let what = self.state.what();
            let buffered = self.state.buffered();
            self.state = State::Ground;
            self.emit(
                StreamEvent::Aborted {
                    what,
                    reason: AbortReason::EndOfStream,
                    buffered,
                },
                &mut report,
            );
        }
        report.pending = false;
        report
    }

    fn emit(&mut self, event: StreamEvent, report: &mut FeedReport) {
        self.stats.note(&event);
        if report.events.len() < MAX_EVENTS_PER_FEED {
            report.events.push(event);
        } else {
            report.events_dropped = report.events_dropped.saturating_add(1);
        }
    }

    fn flush_text(&mut self, report: &mut FeedReport, force: bool) {
        if self.text.is_empty() {
            return;
        }
        if !force && self.text.len() < MAX_TEXT_PENDING {
            // Keep accumulating across chunks for coalescing,
            // unless a non-text event is about to be emitted
            // (callers flush first in that case).
            return;
        }
        let text = std::mem::take(&mut self.text);
        self.emit(StreamEvent::Text(text), report);
    }

    fn flush_text_now(&mut self, report: &mut FeedReport) {
        if !self.text.is_empty() {
            let text = std::mem::take(&mut self.text);
            self.emit(StreamEvent::Text(text), report);
        }
    }

    /// Ground-state byte: text, control, or sequence introducer.
    fn ground(&mut self, byte: u8, report: &mut FeedReport) {
        match byte {
            0x1B => {
                self.flush_text_now(report);
                self.state = State::Esc;
            }
            0x9B => {
                // C1 CSI.
                self.flush_text_now(report);
                self.state = State::Csi {
                    params: Vec::new(),
                    intermediates: Vec::new(),
                    oversized: false,
                };
            }
            0x9D | 0x90 | 0x9F | 0x9E | 0x98 => {
                self.flush_text_now(report);
                let kind = match byte {
                    0x9D => StringKind::Osc,
                    0x90 => StringKind::Dcs,
                    0x9F => StringKind::Apc,
                    0x9E => StringKind::Pm,
                    _ => StringKind::Sos,
                };
                self.state = State::Str {
                    kind,
                    payload: Vec::new(),
                    dropped: 0,
                    oversized: false,
                };
            }
            0x00..=0x1F | 0x7F => {
                self.flush_text_now(report);
                self.emit(StreamEvent::Control(byte), report);
            }
            0x80..=0x9F => {
                // Other C1 controls: report as controls.
                self.flush_text_now(report);
                self.emit(StreamEvent::Control(byte), report);
            }
            _ => self.text_byte(byte, report),
        }
    }

    /// Append a printable byte, validating UTF-8 incrementally.
    /// A split character is held in `utf8_tail`; bytes proven
    /// invalid are counted and dropped (never emitted as text,
    /// so downstream `from_utf8` on text events always succeeds).
    fn text_byte(&mut self, byte: u8, report: &mut FeedReport) {
        if self.utf8_tail.is_empty() && byte < 0x80 {
            self.text.push(byte);
            if self.text.len() >= MAX_TEXT_PENDING {
                self.flush_text_now(report);
            }
            return;
        }
        self.utf8_tail.push(byte);
        match std::str::from_utf8(&self.utf8_tail) {
            Ok(_) => {
                let tail = std::mem::take(&mut self.utf8_tail);
                self.text.extend_from_slice(&tail);
                if self.text.len() >= MAX_TEXT_PENDING {
                    self.flush_text_now(report);
                }
            }
            Err(e) if e.error_len().is_none() && self.utf8_tail.len() < 4 => {
                // Possibly incomplete; wait for more bytes.
            }
            Err(e) => {
                let valid = e.valid_up_to();
                if valid > 0 {
                    let good: Vec<u8> = self.utf8_tail.drain(..valid).collect();
                    self.text.extend_from_slice(&good);
                }
                let bad = e.error_len().unwrap_or(self.utf8_tail.len()).max(1);
                let bad = bad.min(self.utf8_tail.len());
                self.utf8_tail.drain(..bad);
                self.flush_text_now(report);
                self.emit(StreamEvent::InvalidBytes(bad), report);
                // Any remainder may start a new character; replay
                // it through the same validation.
                let rest = std::mem::take(&mut self.utf8_tail);
                for b in rest {
                    self.text_byte(b, report);
                }
            }
        }
    }

    fn abort(&mut self, reason: AbortReason, report: &mut FeedReport) {
        let what = self.state.what();
        let buffered = self.state.buffered();
        self.state = State::Ground;
        self.emit(
            StreamEvent::Aborted {
                what,
                reason,
                buffered,
            },
            report,
        );
    }

    fn step(&mut self, byte: u8, report: &mut FeedReport) {
        // CAN/SUB abort any open sequence (ECMA-48).
        if (byte == 0x18 || byte == 0x1A) && self.state != State::Ground {
            self.abort(AbortReason::Cancelled, report);
            return;
        }
        match std::mem::replace(&mut self.state, State::Ground) {
            State::Ground => self.ground(byte, report),
            State::Esc => self.esc(byte, report),
            State::EscIntermediates {
                mut buf,
                mut oversized,
            } => match byte {
                0x20..=0x2F => {
                    if buf.len() >= MAX_ESC_INTERMEDIATES {
                        // Oversized is documented as emitted
                        // once per unit; the flag enforces it
                        // (previously every extra intermediate
                        // re-emitted it).
                        if !oversized {
                            oversized = true;
                            self.emit(
                                StreamEvent::Oversized {
                                    what: "escape",
                                    cap: MAX_ESC_INTERMEDIATES,
                                },
                                report,
                            );
                        }
                        // Drop the rest of this escape by staying
                        // in intermediates with a full buffer;
                        // final byte still completes it.
                    } else {
                        buf.push(byte);
                    }
                    self.state = State::EscIntermediates { buf, oversized };
                }
                0x30..=0x7E => {
                    let kind = if buf.first() == Some(&b'(')
                        || buf.first() == Some(&b')')
                        || buf.first() == Some(&b'*')
                        || buf.first() == Some(&b'+')
                    {
                        SequenceKind::Charset
                    } else {
                        SequenceKind::EscapeOther
                    };
                    self.emit(
                        StreamEvent::Escape {
                            kind,
                            intermediates: buf,
                            final_byte: byte,
                        },
                        report,
                    );
                }
                0x1B => {
                    self.state = State::EscIntermediates { buf, oversized };
                    self.abort(AbortReason::InterruptedByEsc, report);
                    self.state = State::Esc;
                }
                _ => {
                    self.state = State::EscIntermediates { buf, oversized };
                    self.abort(AbortReason::InvalidByte, report);
                    self.ground(byte, report);
                }
            },
            State::Csi {
                mut params,
                mut intermediates,
                mut oversized,
            } => match byte {
                0x30..=0x3F if intermediates.is_empty() => {
                    if params.len() >= MAX_CSI_PENDING {
                        if !oversized {
                            oversized = true;
                            self.emit(
                                StreamEvent::Oversized {
                                    what: "csi",
                                    cap: MAX_CSI_PENDING,
                                },
                                report,
                            );
                        }
                        self.stats.dropped_payload_bytes =
                            self.stats.dropped_payload_bytes.saturating_add(1);
                    } else {
                        params.push(byte);
                    }
                    self.state = State::Csi {
                        params,
                        intermediates,
                        oversized,
                    };
                }
                0x20..=0x2F => {
                    if intermediates.len() < MAX_ESC_INTERMEDIATES {
                        intermediates.push(byte);
                    } else if !oversized {
                        oversized = true;
                        self.emit(
                            StreamEvent::Oversized {
                                what: "csi",
                                cap: MAX_ESC_INTERMEDIATES,
                            },
                            report,
                        );
                        self.stats.dropped_payload_bytes =
                            self.stats.dropped_payload_bytes.saturating_add(1);
                    }
                    self.state = State::Csi {
                        params,
                        intermediates,
                        oversized,
                    };
                }
                0x40..=0x7E => {
                    let private_marker = params
                        .first()
                        .copied()
                        .filter(|b| matches!(b, b'?' | b'>' | b'=' | b'<'));
                    let kind = classify_csi(&params, &intermediates, byte);
                    self.emit(
                        StreamEvent::Csi {
                            kind,
                            private_marker,
                            params,
                            intermediates,
                            final_byte: byte,
                        },
                        report,
                    );
                }
                0x1B => {
                    self.state = State::Csi {
                        params,
                        intermediates,
                        oversized,
                    };
                    self.abort(AbortReason::InterruptedByEsc, report);
                    self.state = State::Esc;
                }
                _ => {
                    self.state = State::Csi {
                        params,
                        intermediates,
                        oversized,
                    };
                    self.abort(AbortReason::InvalidByte, report);
                    self.ground(byte, report);
                }
            },
            State::Str {
                kind,
                mut payload,
                mut dropped,
                mut oversized,
            } => match byte {
                0x07 if kind == StringKind::Osc => {
                    self.complete_string(kind, payload, dropped, report)
                }
                0x9C => self.complete_string(kind, payload, dropped, report),
                0x1B => {
                    self.state = State::StrEsc {
                        kind,
                        payload,
                        dropped,
                    };
                }
                _ => {
                    if payload.len() >= MAX_STRING_PENDING {
                        if !oversized {
                            oversized = true;
                            self.emit(
                                StreamEvent::Oversized {
                                    what: kind.name(),
                                    cap: MAX_STRING_PENDING,
                                },
                                report,
                            );
                        }
                        dropped = dropped.saturating_add(1);
                    } else {
                        payload.push(byte);
                    }
                    self.state = State::Str {
                        kind,
                        payload,
                        dropped,
                        oversized,
                    };
                }
            },
            State::StrEsc {
                kind,
                payload,
                dropped,
            } => {
                if byte == b'\\' {
                    self.complete_string(kind, payload, dropped, report);
                } else {
                    // Not ST: the string is aborted and this ESC
                    // starts a fresh escape with `byte` as its
                    // next byte (xterm resync behaviour).
                    self.state = State::Str {
                        kind,
                        payload,
                        dropped,
                        oversized: false,
                    };
                    self.abort(AbortReason::InterruptedByEsc, report);
                    self.state = State::Esc;
                    self.step(byte, report);
                }
            }
        }
    }

    fn esc(&mut self, byte: u8, report: &mut FeedReport) {
        match byte {
            b'[' => {
                self.state = State::Csi {
                    params: Vec::new(),
                    intermediates: Vec::new(),
                    oversized: false,
                }
            }
            b']' | b'P' | b'_' | b'^' | b'X' => {
                let kind = match byte {
                    b']' => StringKind::Osc,
                    b'P' => StringKind::Dcs,
                    b'_' => StringKind::Apc,
                    b'^' => StringKind::Pm,
                    _ => StringKind::Sos,
                };
                self.state = State::Str {
                    kind,
                    payload: Vec::new(),
                    dropped: 0,
                    oversized: false,
                };
            }
            0x20..=0x2F => {
                self.state = State::EscIntermediates {
                    buf: vec![byte],
                    oversized: false,
                };
            }
            0x30..=0x7E => {
                self.emit(
                    StreamEvent::Escape {
                        kind: SequenceKind::EscapeOther,
                        intermediates: Vec::new(),
                        final_byte: byte,
                    },
                    report,
                );
            }
            0x1B => {
                // ESC ESC: first is aborted, second stays open.
                self.state = State::Esc;
                self.emit(
                    StreamEvent::Aborted {
                        what: "escape",
                        reason: AbortReason::InterruptedByEsc,
                        buffered: 0,
                    },
                    report,
                );
            }
            _ => {
                self.emit(
                    StreamEvent::Aborted {
                        what: "escape",
                        reason: AbortReason::InvalidByte,
                        buffered: 0,
                    },
                    report,
                );
                self.ground(byte, report);
            }
        }
    }

    fn complete_string(
        &mut self,
        kind: StringKind,
        payload: Vec<u8>,
        dropped: usize,
        report: &mut FeedReport,
    ) {
        let (seq_kind, osc_command) = if kind == StringKind::Osc {
            let cmd = parse_osc_command(&payload);
            (osc_kind(cmd, &payload), cmd)
        } else {
            (kind.sequence_kind(), None)
        };
        self.emit(
            StreamEvent::Str {
                kind: seq_kind,
                string_kind: kind,
                osc_command,
                payload,
                dropped,
            },
            report,
        );
    }
}

/// Numeric OSC command (`52` in `52;c;…`), saturating; `None`
/// when the payload does not start with digits.
pub fn parse_osc_command(payload: &[u8]) -> Option<u32> {
    let mut value: u32 = 0;
    let mut any = false;
    for &b in payload.iter().take(10) {
        if b.is_ascii_digit() {
            any = true;
            value = value.saturating_mul(10).saturating_add(u32::from(b - b'0'));
        } else {
            break;
        }
    }
    any.then_some(value)
}

fn osc_kind(command: Option<u32>, payload: &[u8]) -> SequenceKind {
    match command {
        Some(0 | 1 | 2) => SequenceKind::Title,
        Some(7) => SequenceKind::WorkingDirectory,
        Some(8) => SequenceKind::Hyperlink,
        Some(9) => {
            if payload.starts_with(b"9;9") {
                SequenceKind::WorkingDirectory
            } else {
                SequenceKind::Notification
            }
        }
        Some(52) => SequenceKind::Clipboard,
        Some(133 | 633) => SequenceKind::ShellIntegration,
        Some(4 | 10 | 11 | 12 | 13 | 14 | 15 | 16 | 17 | 18 | 19 | 104 | 110 | 111 | 112) => {
            SequenceKind::Color
        }
        Some(99 | 777) => SequenceKind::Notification,
        Some(1337) => {
            if payload.starts_with(b"1337;CurrentDir") {
                SequenceKind::WorkingDirectory
            } else {
                SequenceKind::OscOther
            }
        }
        _ => SequenceKind::OscOther,
    }
}

/// Classify a completed CSI by final byte + private marker,
/// mirroring the one-shot scanner's vocabulary.
pub fn classify_csi(params: &[u8], intermediates: &[u8], final_byte: u8) -> SequenceKind {
    match final_byte {
        b'm' => SequenceKind::Sgr,
        b'A' | b'B' | b'C' | b'D' | b'E' | b'F' | b'G' | b'H' | b'f' | b'd' | b'e' | b'a'
        | b'`' => SequenceKind::Cursor,
        b'J' | b'K' | b'L' | b'M' | b'P' | b'S' | b'T' | b'X' | b'@' | b'b' | b'r' => {
            // CSI … T is scroll-down, but CSI … ; … ; … t is the
            // window op; uppercase T here is edit.
            SequenceKind::Edit
        }
        b'h' | b'l' => SequenceKind::Mode,
        b't' => SequenceKind::Window,
        b'c' | b'n' | b'R' | b'q' if intermediates.contains(&b' ') || final_byte != b'q' => {
            // DA / DSR / CPR / DECRQM-ish queries elicit a reply.
            // Plain CSI … q is cursor style (stateful, below).
            if final_byte == b'q' && !intermediates.contains(&b'$') {
                SequenceKind::Mode
            } else {
                SequenceKind::Query
            }
        }
        b'u' if params.first() == Some(&b'?') => SequenceKind::Query,
        _ => {
            let _ = params;
            SequenceKind::EscapeOther
        }
    }
}

/// Counts-only summary, safe for agent/audit surfaces: no payload
/// or text content.
pub fn summary(stats: &StreamStats) -> String {
    format!(
        "vt stream: {} byte(s) in {} chunk(s), {} text byte(s), {} control(s), \
         {} csi, {} string(s), {} escape(s), {} invalid byte(s), {} oversized, \
         {} aborted, {} dropped payload byte(s), {} sensitive",
        stats.bytes_fed,
        stats.chunks_fed,
        stats.text_bytes,
        stats.controls,
        stats.csi,
        stats.strings,
        stats.escapes,
        stats.invalid_bytes,
        stats.oversized,
        stats.aborted,
        stats.dropped_payload_bytes,
        stats.sensitive,
    )
}

/// Feed `input` in fixed-size chunks and return the classification
/// stream — the chunk-boundary invariance probe used by tests and
/// available to hosts validating a policy layer.
pub fn classify_in_chunks(input: &[u8], chunk: usize) -> Vec<SequenceKind> {
    let chunk = chunk.max(1);
    let mut stream = VtStream::new();
    let mut kinds = Vec::new();
    for part in input.chunks(chunk) {
        for event in stream.feed(part).events {
            // Text segmentation is chunk-dependent by design.
            if event.kind() != SequenceKind::Text {
                kinds.push(event.kind());
            }
        }
    }
    for event in stream.finish().events {
        if event.kind() != SequenceKind::Text {
            kinds.push(event.kind());
        }
    }
    kinds
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed_all(chunks: &[&[u8]]) -> (Vec<StreamEvent>, StreamStats) {
        let mut s = VtStream::new();
        let mut events = Vec::new();
        for c in chunks {
            events.extend(s.feed(c).events);
        }
        events.extend(s.finish().events);
        (events, s.stats())
    }

    #[test]
    fn split_csi_and_osc_reassemble() {
        let (events, _) = feed_all(&[b"hi\x1b[3", b"1mred\x1b]52;c;QUJD", b"\x07done"]);
        assert!(events.iter().any(|e| matches!(
            e,
            StreamEvent::Csi {
                kind: SequenceKind::Sgr,
                final_byte: b'm',
                ..
            }
        )));
        let osc = events
            .iter()
            .find(|e| matches!(e, StreamEvent::Str { .. }))
            .unwrap();
        match osc {
            StreamEvent::Str {
                kind,
                osc_command,
                payload,
                ..
            } => {
                assert_eq!(*kind, SequenceKind::Clipboard);
                assert_eq!(*osc_command, Some(52));
                assert_eq!(payload, b"52;c;QUJD");
            }
            _ => unreachable!(),
        }
        assert_eq!(osc.risk(), Risk::Sensitive);
    }

    #[test]
    fn split_st_and_split_utf8() {
        // ESC at end of chunk, '\' at start of next; 'é' split.
        let (events, stats) = feed_all(&[b"caf\xc3", b"\xa9 \x1b]0;t\x1b", b"\\x"]);
        assert_eq!(stats.invalid_bytes, 0);
        assert!(events.iter().any(|e| matches!(
            e,
            StreamEvent::Str {
                kind: SequenceKind::Title,
                ..
            }
        )));
        let text: Vec<u8> = events
            .iter()
            .filter_map(|e| match e {
                StreamEvent::Text(b) => Some(b.clone()),
                _ => None,
            })
            .flatten()
            .collect();
        assert_eq!(String::from_utf8(text).unwrap(), "café x");
    }

    #[test]
    fn chunk_boundary_invariance() {
        let input: &[u8] = b"a\x1b[?25l\x1b]8;;https://x.example\x1b\\link\x1b]8;;\x1b\\\x1b[6n\x1b(B\x07\x9b31m\xc3\xa9\xffz";
        let whole = classify_in_chunks(input, input.len());
        for chunk in [1usize, 2, 3, 5, 7, 16] {
            assert_eq!(classify_in_chunks(input, chunk), whole, "chunk={chunk}");
        }
        assert!(whole.contains(&SequenceKind::Query));
        assert!(whole.contains(&SequenceKind::Hyperlink));
        assert!(whole.contains(&SequenceKind::Charset));
        assert!(whole.contains(&SequenceKind::InvalidBytes));
    }

    #[test]
    fn oversized_emitted_once_per_unit() {
        // Regression (Glint review): escape intermediates past
        // the cap re-emitted Oversized for every byte.
        let mut s = VtStream::new();
        let mut input = vec![0x1B];
        input.extend(std::iter::repeat(b'(').take(64));
        input.push(b'B');
        let report = s.feed(&input);
        assert_eq!(
            report
                .events
                .iter()
                .filter(|e| matches!(e, StreamEvent::Oversized { .. }))
                .count(),
            1
        );
        assert_eq!(s.stats().oversized, 1);
        // Same for a CSI intermediate flood.
        let mut s = VtStream::new();
        let mut input = b"\x1b[".to_vec();
        input.extend(std::iter::repeat(b' ').take(64));
        input.push(b'm');
        let report = s.feed(&input);
        assert_eq!(
            report
                .events
                .iter()
                .filter(|e| matches!(e, StreamEvent::Oversized { .. }))
                .count(),
            1
        );
    }

    #[test]
    fn hostile_string_is_capped_and_counted() {
        let mut s = VtStream::new();
        let mut input = b"\x1b]52;c;".to_vec();
        input.extend(std::iter::repeat(b'A').take(MAX_STRING_PENDING + 5000));
        let report = s.feed(&input);
        assert!(report.pending);
        assert!(s.pending_bytes() <= MAX_STRING_PENDING + 16);
        assert!(report
            .events
            .iter()
            .any(|e| matches!(e, StreamEvent::Oversized { what: "osc", .. })));
        let done = s.feed(b"\x07");
        match &done.events[0] {
            StreamEvent::Str {
                payload, dropped, ..
            } => {
                assert_eq!(payload.len(), MAX_STRING_PENDING);
                assert_eq!(*dropped, 5005); // "52;c;" + 5000 past cap
            }
            other => panic!("expected string, got {other:?}"),
        }
        assert_eq!(s.stats().oversized, 1);
    }

    #[test]
    fn can_sub_and_esc_resync() {
        let (events, stats) = feed_all(&[b"\x1b[31\x18ok\x1b]0;title\x1b[32mgreen"]);
        assert_eq!(stats.aborted, 2);
        assert!(events.iter().any(|e| matches!(
            e,
            StreamEvent::Aborted {
                reason: AbortReason::Cancelled,
                ..
            }
        )));
        assert!(events.iter().any(|e| matches!(
            e,
            StreamEvent::Csi {
                kind: SequenceKind::Sgr,
                ..
            }
        )));
    }

    #[test]
    fn csi_param_flood_capped() {
        let mut input = b"\x1b[".to_vec();
        input.extend(std::iter::repeat(b'9').take(100_000));
        input.push(b'm');
        let (events, stats) = feed_all(&[&input]);
        assert_eq!(stats.oversized, 1);
        assert!(stats.dropped_payload_bytes > 99_000);
        assert!(events.iter().any(|e| matches!(
            e,
            StreamEvent::Csi { params, .. } if params.len() == MAX_CSI_PENDING
        )));
    }

    #[test]
    fn finish_reports_open_sequence() {
        let mut s = VtStream::new();
        s.feed(b"\x1b]52;c;QUJD");
        let report = s.finish();
        assert!(matches!(
            report.events.last(),
            Some(StreamEvent::Aborted {
                what: "osc",
                reason: AbortReason::EndOfStream,
                ..
            })
        ));
        assert!(!s.is_pending());
        // Reusable after finish.
        let again = s.feed(b"ok");
        assert!(again.events.is_empty() || matches!(again.events[0], StreamEvent::Text(_)));
    }

    #[test]
    fn invalid_utf8_counted_not_emitted() {
        let (events, stats) = feed_all(&[b"a\xff\xfe b\xc3\x28c"]);
        assert!(stats.invalid_bytes >= 3);
        for e in &events {
            if let StreamEvent::Text(b) = e {
                assert!(std::str::from_utf8(b).is_ok());
            }
        }
    }

    #[test]
    fn deterministic_fuzz_never_panics_and_stays_bounded() {
        // xorshift PRNG over escape-heavy alphabet, random chunking.
        let alphabet: &[u8] =
            b"\x1b[]P_^X\\07;?0123456789mhltn\x18\x1a\x9b\x9d\x9c\xc3\xa9\xffab \n";
        let mut seed = 0x1234_5678_9abc_def0u64;
        let mut next = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _round in 0..200 {
            let mut s = VtStream::new();
            let mut fed = 0usize;
            while fed < 4096 {
                let n = (next() % 64) as usize + 1;
                let chunk: Vec<u8> = (0..n)
                    .map(|_| alphabet[(next() as usize) % alphabet.len()])
                    .collect();
                fed += chunk.len();
                let report = s.feed(&chunk);
                assert!(report.events.len() <= MAX_EVENTS_PER_FEED);
                assert!(s.pending_bytes() <= MAX_STRING_PENDING + MAX_TEXT_PENDING + 64);
            }
            s.finish();
            assert!(!s.is_pending());
        }
    }

    #[test]
    fn osc_command_saturates() {
        assert_eq!(parse_osc_command(b"52;c;x"), Some(52));
        assert_eq!(parse_osc_command(b"999999999999;x"), Some(u32::MAX));
        assert_eq!(parse_osc_command(b";x"), None);
        assert_eq!(parse_osc_command(b""), None);
    }

    #[test]
    fn summary_is_counts_only() {
        let (_, stats) = feed_all(&[b"\x1b]52;c;c2VjcmV0\x07hello"]);
        let text = summary(&stats);
        assert!(!text.contains("c2VjcmV0"));
        assert!(!text.contains("hello"));
        assert!(text.contains("1 sensitive"));
    }
}
