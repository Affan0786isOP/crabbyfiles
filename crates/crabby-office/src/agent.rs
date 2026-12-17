//! Agent-native facade for Crabby Office: typed actions over
//! the Writer / Sheets / Slides models, deny-by-default.
//!
//! An agent session starts [`Capability::ReadOnly`]: summaries,
//! find and cell reads work, every mutation is refused with an
//! honest error (never silently dropped) until the host grants
//! [`Capability::ReadWrite`] explicitly. There is deliberately
//! no file, network or shell action here — opening, saving and
//! exporting stay host/user actions, so an agent cannot exfiltrate
//! a document through this surface. Every attempted action,
//! allowed or refused, is appended to an in-memory audit log the
//! host can show the user. Text inputs are bounded.

use crate::sheet::{CellAddr, Sheet};
use crate::slides::{Deck, Layout};
use crate::writer::{Document, Paragraph};

/// What an agent session may do. Default is read-only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Capability {
    #[default]
    ReadOnly,
    ReadWrite,
}

/// One typed Office action. Reads are always allowed; writes
/// need [`Capability::ReadWrite`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OfficeAction {
    /// Title, word/block counts and headings of the document.
    WriterSummary,
    /// Case-insensitive find: match count + block indexes.
    WriterFind { needle: String },
    /// Append a paragraph (write).
    WriterAppendParagraph { text: String },
    /// Replace all occurrences (write); returns the count.
    WriterReplaceAll { needle: String, replacement: String },
    /// Sheet names, used ranges and the active sheet name.
    SheetsSummary,
    /// Input + displayed value of one cell, e.g. `B2`.
    SheetGetCell { sheet: usize, addr: String },
    /// Set one cell's input (value or `=formula`) (write).
    SheetSetCell {
        sheet: usize,
        addr: String,
        input: String,
    },
    /// Deck title, slide count and slide titles.
    SlidesSummary,
    /// Speaker notes of one slide (read).
    SlideNotes { slide: usize },
    /// Append a Title+Content slide (write).
    SlideAdd { title: String, body: String },
    /// Set speaker notes of one slide (write).
    SlideSetNotes { slide: usize, notes: String },
}

impl OfficeAction {
    pub fn is_write(&self) -> bool {
        matches!(
            self,
            Self::WriterAppendParagraph { .. }
                | Self::WriterReplaceAll { .. }
                | Self::SheetSetCell { .. }
                | Self::SlideAdd { .. }
                | Self::SlideSetNotes { .. }
        )
    }

    fn name(&self) -> &'static str {
        match self {
            Self::WriterSummary => "writer.summary",
            Self::WriterFind { .. } => "writer.find",
            Self::WriterAppendParagraph { .. } => "writer.append_paragraph",
            Self::WriterReplaceAll { .. } => "writer.replace_all",
            Self::SheetsSummary => "sheets.summary",
            Self::SheetGetCell { .. } => "sheets.get_cell",
            Self::SheetSetCell { .. } => "sheets.set_cell",
            Self::SlidesSummary => "slides.summary",
            Self::SlideNotes { .. } => "slides.notes",
            Self::SlideAdd { .. } => "slides.add",
            Self::SlideSetNotes { .. } => "slides.set_notes",
        }
    }
}

/// The three models an action runs against. Sheets are the whole
/// workbook in tab order; the host owns persistence.
pub struct OfficeModels<'a> {
    pub doc: &'a mut Document,
    pub sheets: &'a mut [Sheet],
    pub deck: &'a mut Deck,
}

const MAX_TEXT: usize = 10_000;

fn bounded(text: &str) -> Result<(), String> {
    if text.chars().count() > MAX_TEXT {
        Err(format!("text over the {MAX_TEXT}-character agent limit"))
    } else {
        Ok(())
    }
}

/// One agent session: capability + audit log.
#[derive(Debug, Default)]
pub struct OfficeAgent {
    capability: Capability,
    audit: Vec<String>,
}

impl OfficeAgent {
    /// New deny-by-default (read-only) session.
    pub fn new() -> Self {
        Self::default()
    }

    pub fn capability(&self) -> Capability {
        self.capability
    }

    /// Host-side grant/revoke. Agents cannot call this on
    /// themselves through [`OfficeAction`] — there is no action
    /// for it, by design.
    pub fn set_capability(&mut self, capability: Capability) {
        self.capability = capability;
        self.audit.push(format!("capability -> {capability:?}"));
    }

    /// Every attempted action, allowed or refused, in order.
    pub fn audit_log(&self) -> &[String] {
        &self.audit
    }

    /// Run one action. Returns a human-readable result summary
    /// (never the whole document). Refusals are errors and are
    /// audited exactly like successes.
    pub fn execute(
        &mut self,
        models: &mut OfficeModels<'_>,
        action: OfficeAction,
    ) -> Result<String, String> {
        let name = action.name();
        let result = self.execute_inner(models, &action);
        match &result {
            Ok(summary) => self.audit.push(format!("{name} ok: {summary}")),
            Err(e) => self.audit.push(format!("{name} refused: {e}")),
        }
        result
    }

    fn execute_inner(
        &self,
        models: &mut OfficeModels<'_>,
        action: &OfficeAction,
    ) -> Result<String, String> {
        if action.is_write() && self.capability != Capability::ReadWrite {
            return Err("read-only session: host must grant write capability".into());
        }
        match action {
            OfficeAction::WriterSummary => Ok(format!(
                "{}: {} words, {} blocks, headings: {}",
                models.doc.title,
                models.doc.word_count(),
                models.doc.blocks.len(),
                models
                    .doc
                    .headings()
                    .iter()
                    .map(|(_, _, t)| t.as_str())
                    .collect::<Vec<_>>()
                    .join("; ")
            )),
            OfficeAction::WriterFind { needle } => {
                if needle.is_empty() {
                    return Err("empty needle".into());
                }
                let hits = models.doc.find(needle);
                Ok(format!(
                    "{} match(es) in blocks {:?}",
                    hits.len(),
                    hits.iter().map(|h| h.0).collect::<Vec<_>>()
                ))
            }
            OfficeAction::WriterAppendParagraph { text } => {
                bounded(text)?;
                models.doc.append_para(Paragraph::new(text.clone()));
                Ok(format!(
                    "appended paragraph; {} words",
                    models.doc.word_count()
                ))
            }
            OfficeAction::WriterReplaceAll {
                needle,
                replacement,
            } => {
                if needle.is_empty() {
                    return Err("empty needle".into());
                }
                bounded(replacement)?;
                let n = models.doc.replace_all(needle, replacement);
                Ok(format!("replaced {n} occurrence(s)"))
            }
            OfficeAction::SheetsSummary => Ok(models
                .sheets
                .iter()
                .enumerate()
                .map(|(i, sh)| {
                    let used = sh
                        .used_range()
                        .map(|(c, r)| format!("{}x{}", c + 1, r + 1))
                        .unwrap_or_else(|| "empty".into());
                    format!("{i}: {} ({used})", sh.name)
                })
                .collect::<Vec<_>>()
                .join("; ")),
            OfficeAction::SheetGetCell { sheet, addr } => {
                let sh = models
                    .sheets
                    .get(*sheet)
                    .ok_or_else(|| format!("no sheet {sheet}"))?;
                let addr = CellAddr::parse(addr).ok_or_else(|| format!("bad cell {addr:?}"))?;
                Ok(format!(
                    "{}!{} input={:?} value={}",
                    sh.name,
                    addr.name(),
                    sh.input(addr),
                    sh.display(addr)
                ))
            }
            OfficeAction::SheetSetCell { sheet, addr, input } => {
                bounded(input)?;
                let addr = CellAddr::parse(addr).ok_or_else(|| format!("bad cell {addr:?}"))?;
                let sh = models
                    .sheets
                    .get_mut(*sheet)
                    .ok_or_else(|| format!("no sheet {sheet}"))?;
                sh.set(addr, input.clone());
                Ok(format!(
                    "{}!{} = {}",
                    sh.name,
                    addr.name(),
                    sh.display(addr)
                ))
            }
            OfficeAction::SlidesSummary => Ok(format!(
                "{}: {} slide(s): {}",
                models.deck.title,
                models.deck.slides.len(),
                models
                    .deck
                    .slides
                    .iter()
                    .map(|sl| sl.title())
                    .collect::<Vec<_>>()
                    .join("; ")
            )),
            OfficeAction::SlideNotes { slide } => {
                let sl = models
                    .deck
                    .slides
                    .get(*slide)
                    .ok_or_else(|| format!("no slide {slide}"))?;
                Ok(sl.notes.clone())
            }
            OfficeAction::SlideAdd { title, body } => {
                bounded(title)?;
                bounded(body)?;
                let slide = models.deck.make_slide(Layout::TitleContent, title, body);
                models.deck.append_slide(slide);
                Ok(format!("{} slide(s)", models.deck.slides.len()))
            }
            OfficeAction::SlideSetNotes { slide, notes } => {
                bounded(notes)?;
                if models.deck.set_notes(*slide, notes.clone()) {
                    Ok(format!("notes set on slide {}", slide + 1))
                } else {
                    Err(format!("no slide {slide}"))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models<'a>(
        doc: &'a mut Document,
        sheets: &'a mut [Sheet],
        deck: &'a mut Deck,
    ) -> OfficeModels<'a> {
        OfficeModels { doc, sheets, deck }
    }

    #[test]
    fn read_only_by_default_and_audited() {
        let mut doc = Document::demo();
        let mut sheets = vec![Sheet::demo()];
        let mut deck = Deck::demo();
        let mut agent = OfficeAgent::new();
        let summary = agent
            .execute(
                &mut models(&mut doc, &mut sheets, &mut deck),
                OfficeAction::WriterSummary,
            )
            .unwrap();
        assert!(summary.contains("words"), "{summary}");
        let refused = agent.execute(
            &mut models(&mut doc, &mut sheets, &mut deck),
            OfficeAction::SheetSetCell {
                sheet: 0,
                addr: "A1".into(),
                input: "pwned".into(),
            },
        );
        assert!(refused.is_err());
        assert_ne!(sheets[0].display(CellAddr::parse("A1").unwrap()), "pwned");
        assert_eq!(agent.audit_log().len(), 2);
        assert!(agent.audit_log()[1].contains("refused"));

        agent.set_capability(Capability::ReadWrite);
        let ok = agent
            .execute(
                &mut models(&mut doc, &mut sheets, &mut deck),
                OfficeAction::SheetSetCell {
                    sheet: 0,
                    addr: "F1".into(),
                    input: "=1+2".into(),
                },
            )
            .unwrap();
        assert!(ok.contains("= 3"), "{ok}");
        let added = agent
            .execute(
                &mut models(&mut doc, &mut sheets, &mut deck),
                OfficeAction::SlideAdd {
                    title: "Agent slide".into(),
                    body: "Added through the facade".into(),
                },
            )
            .unwrap();
        assert!(added.contains("slide(s)"));
        assert!(agent
            .execute(
                &mut models(&mut doc, &mut sheets, &mut deck),
                OfficeAction::SlideNotes { slide: 999 },
            )
            .is_err());
    }
}
