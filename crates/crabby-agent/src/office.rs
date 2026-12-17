//! Adapter for the Crabby Office agent facade
//! (`crabby_office::OfficeAgent`): the one core-suite app that
//! had a facade but no bus presence, so its verbs were
//! unreachable for agents while every other app was registered.
//!
//! Permission stance matches [`crate::apps`]: the bus gate
//! (deny-by-default grants + host confirmation) is the deciding
//! layer. The facade session is granted `ReadWrite` here, but
//! every write verb additionally requires the bus-resolved
//! `confirmed` flag in this adapter — an unconfirmed write is
//! refused before the facade runs, so the facade capability
//! alone never authorizes a mutation. Reads return document
//! content (titles, headings, cell values, speaker notes), so
//! they are `sensitive`: excluded from `readonly` and
//! audit-redacted, like note bodies and PDF text. There is no
//! file/open/save/export verb: the facade deliberately has
//! none, and this adapter does not invent one.
//!
//! State honesty: `register_suite` registers fresh empty
//! models (untitled document, one sheet, one-slide deck);
//! mutations affect that adapter session state only. A host
//! owning real Office models registers [`OfficeApp::new`] over
//! them instead. Persistence stays the host's job, exactly as
//! the facade documents.

use crabby_office::{Capability, Deck, Document, OfficeAction, OfficeAgent, OfficeModels, Sheet};

use crate::bus::{
    arg_str, arg_u64, classify, schema, ActionDescriptor, BusError, CallOutcome, SemanticApp,
    UndoToken,
};
use crate::json::Json;

pub struct OfficeApp {
    agent: OfficeAgent,
    doc: Document,
    sheets: Vec<Sheet>,
    deck: Deck,
}

impl OfficeApp {
    /// Adapter over host-owned models.
    pub fn new(doc: Document, sheets: Vec<Sheet>, deck: Deck) -> OfficeApp {
        let mut agent = OfficeAgent::new();
        // Bus gate decides (see module docs); writes still
        // require the bus-resolved confirmation per call.
        agent.set_capability(Capability::ReadWrite);
        OfficeApp {
            agent,
            doc,
            sheets,
            deck,
        }
    }

    /// Fresh empty session models, as `register_suite` hosts.
    pub fn empty() -> OfficeApp {
        OfficeApp::new(
            Document::new("Untitled"),
            vec![Sheet::new("Sheet1")],
            Deck::new("Untitled deck"),
        )
    }

    fn execute(&mut self, action: OfficeAction) -> Result<String, BusError> {
        let mut models = OfficeModels {
            doc: &mut self.doc,
            sheets: &mut self.sheets,
            deck: &mut self.deck,
        };
        self.agent.execute(&mut models, action).map_err(classify)
    }
}

fn desc(
    name: &str,
    description: &str,
    mutates: bool,
    sensitive: bool,
    props: &[(&str, &str, bool)],
) -> ActionDescriptor {
    ActionDescriptor {
        id: format!("office.{name}"),
        app: "office".to_string(),
        name: name.to_string(),
        description: format!(
            "{description} (adapter session models unless the host registers its own)"
        ),
        mutates,
        // Writes are confirmation-gated; sensitive reads are
        // grant-gated but need no confirmation.
        requires_confirmation: mutates,
        available: true,
        sensitive,
        host_confirmation_only: false,
        input_schema: schema(props),
    }
}

impl SemanticApp for OfficeApp {
    fn app_id(&self) -> &'static str {
        "office"
    }

    fn descriptors(&self) -> Vec<ActionDescriptor> {
        // One descriptor per OfficeAction variant; the
        // completeness test below pins this list so a new
        // facade action cannot silently stay unregistered.
        vec![
            desc(
                "writer_summary",
                "Document title, word/block counts and headings",
                false,
                true,
                &[],
            ),
            desc(
                "writer_find",
                "Case-insensitive find: match count and block indexes",
                false,
                true,
                &[("needle", "string", true)],
            ),
            desc(
                "writer_append_paragraph",
                "Append a paragraph to the document",
                true,
                false,
                &[("text", "string", true)],
            ),
            desc(
                "writer_replace_all",
                "Replace all occurrences in the document",
                true,
                false,
                &[("needle", "string", true), ("replacement", "string", true)],
            ),
            desc(
                "sheets_summary",
                "Sheet names, used ranges and active sheet",
                false,
                true,
                &[],
            ),
            desc(
                "sheets_get_cell",
                "Input and displayed value of one cell (e.g. B2)",
                false,
                true,
                &[("sheet", "integer", true), ("addr", "string", true)],
            ),
            desc(
                "sheets_set_cell",
                "Set one cell's input (value or =formula)",
                true,
                false,
                &[
                    ("sheet", "integer", true),
                    ("addr", "string", true),
                    ("input", "string", true),
                ],
            ),
            desc(
                "slides_summary",
                "Deck title, slide count and slide titles",
                false,
                true,
                &[],
            ),
            desc(
                "slides_notes",
                "Speaker notes of one slide",
                false,
                true,
                &[("slide", "integer", true)],
            ),
            desc(
                "slides_add",
                "Append a Title+Content slide",
                true,
                false,
                &[("title", "string", true), ("body", "string", true)],
            ),
            desc(
                "slides_set_notes",
                "Set speaker notes of one slide",
                true,
                false,
                &[("slide", "integer", true), ("notes", "string", true)],
            ),
        ]
    }

    fn call(
        &mut self,
        action: &str,
        args: &Json,
        confirmed: bool,
        _now: i64,
    ) -> Result<CallOutcome, BusError> {
        let is_write = matches!(
            action,
            "writer_append_paragraph"
                | "writer_replace_all"
                | "sheets_set_cell"
                | "slides_add"
                | "slides_set_notes"
        );
        if is_write && !confirmed {
            return Err(BusError::NeedsConfirmation { plan: None });
        }
        let read = |summary: String| {
            Ok(CallOutcome::read(Json::obj(vec![(
                "result",
                Json::s(summary),
            )])))
        };
        match action {
            "writer_summary" => read(self.execute(OfficeAction::WriterSummary)?),
            "writer_find" => read(self.execute(OfficeAction::WriterFind {
                needle: arg_str(args, "needle")?.to_string(),
            })?),
            "sheets_summary" => read(self.execute(OfficeAction::SheetsSummary)?),
            "sheets_get_cell" => read(self.execute(OfficeAction::SheetGetCell {
                sheet: arg_u64(args, "sheet")? as usize,
                addr: arg_str(args, "addr")?.to_string(),
            })?),
            "slides_summary" => read(self.execute(OfficeAction::SlidesSummary)?),
            "slides_notes" => read(self.execute(OfficeAction::SlideNotes {
                slide: arg_u64(args, "slide")? as usize,
            })?),
            "writer_append_paragraph" => {
                let text = arg_str(args, "text")?.to_string();
                let summary = self.execute(OfficeAction::WriterAppendParagraph {
                    text: text.clone(),
                })?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("result", Json::s(summary))]),
                    Some(UndoToken {
                        description: "Remove the appended paragraph".into(),
                        payload: Json::obj(vec![
                            ("op", Json::s("remove_appended_paragraph")),
                            ("text", Json::s(text)),
                            ("blocks", Json::Num(self.doc.blocks.len() as f64)),
                        ]),
                    }),
                    None,
                ))
            }
            "writer_replace_all" => {
                let summary = self.execute(OfficeAction::WriterReplaceAll {
                    needle: arg_str(args, "needle")?.to_string(),
                    replacement: arg_str(args, "replacement")?.to_string(),
                })?;
                // No bus undo token: an inverse replace would
                // also rewrite pre-existing occurrences of the
                // replacement text, and a document snapshot in
                // the token would retain document content.
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("result", Json::s(summary))]),
                    None,
                    Some(
                        "not undoable via the bus; use document undo in the GUI".into(),
                    ),
                ))
            }
            "sheets_set_cell" => {
                let sheet = arg_u64(args, "sheet")? as usize;
                let addr = arg_str(args, "addr")?.to_string();
                let input = arg_str(args, "input")?.to_string();
                // Capture the previous input for undo (cell
                // inputs are what the caller is replacing; the
                // token retains only that one cell).
                let before = crabby_office::CellAddr::parse(&addr).and_then(|parsed| {
                    self.sheets
                        .get(sheet)
                        .map(|sh| sh.input(parsed).to_string())
                });
                let summary = self.execute(OfficeAction::SheetSetCell {
                    sheet,
                    addr: addr.clone(),
                    input: input.clone(),
                })?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("result", Json::s(summary))]),
                    before.map(|old| UndoToken {
                        description: format!("Restore cell {addr} to its previous input"),
                        payload: Json::obj(vec![
                            ("op", Json::s("restore_cell")),
                            ("sheet", Json::Num(sheet as f64)),
                            ("addr", Json::s(addr)),
                            ("input", Json::s(old)),
                            ("expected", Json::s(input)),
                        ]),
                    }),
                    None,
                ))
            }
            "slides_add" => {
                let title = arg_str(args, "title")?.to_string();
                let summary = self.execute(OfficeAction::SlideAdd {
                    title: title.clone(),
                    body: arg_str(args, "body")?.to_string(),
                })?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("result", Json::s(summary))]),
                    Some(UndoToken {
                        description: "Remove the added slide".into(),
                        payload: Json::obj(vec![
                            ("op", Json::s("remove_added_slide")),
                            ("title", Json::s(title)),
                            ("slides", Json::Num(self.deck.slides.len() as f64)),
                        ]),
                    }),
                    None,
                ))
            }
            "slides_set_notes" => {
                let slide = arg_u64(args, "slide")? as usize;
                let notes = arg_str(args, "notes")?.to_string();
                let before = self.deck.slides.get(slide).map(|sl| sl.notes.clone());
                let summary = self.execute(OfficeAction::SlideSetNotes {
                    slide,
                    notes: notes.clone(),
                })?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("result", Json::s(summary))]),
                    before.map(|old| UndoToken {
                        description: format!("Restore notes of slide {}", slide + 1),
                        payload: Json::obj(vec![
                            ("op", Json::s("restore_notes")),
                            ("slide", Json::Num(slide as f64)),
                            ("notes", Json::s(old)),
                            ("expected", Json::s(notes)),
                        ]),
                    }),
                    None,
                ))
            }
            other => Err(BusError::UnknownAction {
                id: format!("office.{other}"),
            }),
        }
    }

    fn undo(&mut self, token: &UndoToken, _now: i64) -> Result<Json, BusError> {
        // Inverses refuse when the state has moved on, so a
        // token can never revert a later edit instead.
        match token.payload.get("op").and_then(Json::as_str) {
            Some("remove_appended_paragraph") => {
                let text = arg_str(&token.payload, "text")?;
                let blocks = arg_u64(&token.payload, "blocks")? as usize;
                let last_matches = self.doc.blocks.len() == blocks
                    && self
                        .doc
                        .blocks
                        .last()
                        .is_some_and(|b| b.plain_text() == text);
                if !last_matches || !self.doc.remove_block(blocks - 1) {
                    return Err(BusError::Conflict {
                        reason: "document changed since the paragraph was appended".into(),
                    });
                }
                Ok(Json::obj(vec![("removed", Json::Bool(true))]))
            }
            Some("restore_cell") => {
                let sheet = arg_u64(&token.payload, "sheet")? as usize;
                let addr = arg_str(&token.payload, "addr")?.to_string();
                let expected = arg_str(&token.payload, "expected")?;
                let current = crabby_office::CellAddr::parse(&addr).and_then(|parsed| {
                    self.sheets
                        .get(sheet)
                        .map(|sh| sh.input(parsed).to_string())
                });
                if current.as_deref() != Some(expected) {
                    return Err(BusError::Conflict {
                        reason: "cell changed since it was set".into(),
                    });
                }
                let summary = self.execute(OfficeAction::SheetSetCell {
                    sheet,
                    addr,
                    input: arg_str(&token.payload, "input")?.to_string(),
                })?;
                Ok(Json::obj(vec![("result", Json::s(summary))]))
            }
            Some("remove_added_slide") => {
                let title = arg_str(&token.payload, "title")?;
                let slides = arg_u64(&token.payload, "slides")? as usize;
                let last_matches = self.deck.slides.len() == slides
                    && self
                        .deck
                        .slides
                        .last()
                        .is_some_and(|sl| sl.title() == title);
                if !last_matches {
                    return Err(BusError::Conflict {
                        reason: "deck changed since the slide was added".into(),
                    });
                }
                self.deck.slides.pop();
                self.deck.dirty = true;
                if self.deck.current >= self.deck.slides.len() && !self.deck.slides.is_empty() {
                    self.deck.current = self.deck.slides.len() - 1;
                }
                Ok(Json::obj(vec![("removed", Json::Bool(true))]))
            }
            Some("restore_notes") => {
                let slide = arg_u64(&token.payload, "slide")? as usize;
                let expected = arg_str(&token.payload, "expected")?;
                let current = self.deck.slides.get(slide).map(|sl| sl.notes.as_str());
                if current != Some(expected) {
                    return Err(BusError::Conflict {
                        reason: "slide notes changed since they were set".into(),
                    });
                }
                let summary = self.execute(OfficeAction::SlideSetNotes {
                    slide,
                    notes: arg_str(&token.payload, "notes")?.to_string(),
                })?;
                Ok(Json::obj(vec![("result", Json::s(summary))]))
            }
            _ => Err(BusError::Failed {
                reason: "unknown office undo token".into(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptors_cover_every_office_action() {
        let app = OfficeApp::empty();
        let names: Vec<String> = app
            .descriptors()
            .into_iter()
            .map(|d| d.name)
            .collect();
        // One per OfficeAction variant (writer/sheets/slides).
        assert_eq!(
            names,
            [
                "writer_summary",
                "writer_find",
                "writer_append_paragraph",
                "writer_replace_all",
                "sheets_summary",
                "sheets_get_cell",
                "sheets_set_cell",
                "slides_summary",
                "slides_notes",
                "slides_add",
                "slides_set_notes",
            ]
        );
        for d in app.descriptors() {
            assert_eq!(d.requires_confirmation, d.mutates, "{}", d.id);
            assert_eq!(d.sensitive, !d.mutates, "{}", d.id);
            assert!(d.available, "{}", d.id);
        }
    }

    #[test]
    fn writes_need_confirmation_and_undo_refuses_moved_state() {
        let mut app = OfficeApp::empty();
        let args = Json::obj(vec![
            ("sheet", Json::Num(0.0)),
            ("addr", Json::s("A1")),
            ("input", Json::s("=1+2")),
        ]);
        // Unconfirmed write refused before the facade runs.
        assert!(matches!(
            app.call("sheets_set_cell", &args, false, 0),
            Err(BusError::NeedsConfirmation { .. })
        ));
        let outcome = app.call("sheets_set_cell", &args, true, 0).unwrap();
        let token = outcome.undo.expect("undo token");
        // A later edit to the same cell makes the token refuse.
        let args2 = Json::obj(vec![
            ("sheet", Json::Num(0.0)),
            ("addr", Json::s("A1")),
            ("input", Json::s("9")),
        ]);
        app.call("sheets_set_cell", &args2, true, 0).unwrap();
        assert!(matches!(
            app.undo(&token, 0),
            Err(BusError::Conflict { .. })
        ));
    }
}
