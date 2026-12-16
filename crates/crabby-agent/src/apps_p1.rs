//! Adapters for the P1 app facades: browser, mail, calendar,
//! notes, media, pdf, archive, backup, store.
//!
//! Descriptors are derived from each facade's own `actions()`
//! catalog (name, description, confirmation flag, honest
//! availability reason), so the registry cannot drift from what
//! the app enforces; this module adds only the mutation flag and
//! the JSON input schema per verb, in one table per app. A
//! completeness test asserts every catalog verb is registered
//! exactly once (plus the documented extras below).
//!
//! Catalog verbs with no facade method (`browser.start_download`,
//! `mail.delete_permanently`, `notes.purge_note`, …) are still
//! registered, listed `available: false`, and are never
//! grantable (not even by `*`); calling one returns
//! `not_available`. There is no permanent-delete verb anywhere
//! in this registry. Sensitive reads (history, bodies, details,
//! document text, archive contents) are flagged `sensitive`,
//! excluded from `readonly`, and audit-redacted.
//! `mail.send_message` dispatches to the facade, which always
//! refuses (no SMTP transport/credentials in the facade).
//! `store.install` only succeeds against a verified signed
//! manifest under a host-pinned key; with no key pinned the
//! facade refuses every install/manifest load.
//!
//! Permission stance matches `apps`: the bus gate (grants +
//! confirmation) is the deciding layer, so facades are built
//! with read/control allowed and confirmation required, and the
//! bus-resolved `confirmed` flag is passed through. Sensitive
//! surfaces the bus cannot express stay default-off in the
//! facade until the host opts in via [`P1Options`]: browser
//! history, mail bodies + queueing, calendar details, note
//! bodies, PDF text, archive entry contents + overwrite,
//! backup overwrite + prune, media filesystem scan. Archive
//! extract/create destinations are confined to a host-chosen
//! root (none = refused); store installs need a host-pinned key.
//!
//! Extras beyond the facades' catalogs (real facade methods the
//! catalogs omit, registered so the registry is complete):
//! `pdf.add_highlight`, `backup.list_snapshots`, `backup.history`.

use std::path::PathBuf;

use crate::bus::{
    arg_str, arg_u64, classify, opt_bool, opt_str, opt_u64, schema, ActionDescriptor, BusError,
    CallOutcome, SemanticApp, UndoToken,
};
use crate::json::Json;

/// Host opt-ins for the sensitive facade surfaces. Everything
/// defaults off; the bus grant for the action is still required
/// on top of these.
#[derive(Clone, Debug, Default)]
pub struct P1Options {
    pub allow_history: bool,
    pub allow_mail_body: bool,
    pub allow_mail_queue: bool,
    pub allow_calendar_details: bool,
    pub allow_notes_body: bool,
    pub allow_pdf_text: bool,
    pub allow_archive_content: bool,
    pub allow_overwrite: bool,
    pub allow_backup_prune: bool,
    pub allow_media_scan: bool,
    /// Confines archive extract/create; `None` refuses both.
    pub archive_root: Option<PathBuf>,
    /// Host-pinned Ed25519 store signing key; `None` = no installs.
    pub store_pinned_key: Option<[u8; 32]>,
    pub store_channel: String,
}

impl P1Options {
    pub fn new() -> P1Options {
        P1Options {
            store_channel: "stable".into(),
            ..Default::default()
        }
    }
}

/// One row of an adapter's verb table: mutation flag + schema.
/// `force_confirmation` marks destructive/unavailable verbs whose
/// catalog entry does not itself require confirmation.
struct Verb {
    name: &'static str,
    mutates: bool,
    force_confirmation: bool,
    schema: Json,
}

fn verb(name: &'static str, mutates: bool, props: &[(&str, &str, bool)]) -> Verb {
    Verb {
        name,
        mutates,
        force_confirmation: false,
        schema: schema(props),
    }
}

fn destructive(name: &'static str, props: &[(&str, &str, bool)]) -> Verb {
    Verb {
        name,
        mutates: true,
        force_confirmation: true,
        schema: schema(props),
    }
}

/// Build descriptors from a facade catalog + verb table. Panics
/// in debug (and is covered by the completeness test) if the
/// table and catalog disagree.
fn catalog_descriptors(
    app: &str,
    catalog: Vec<(String, String, bool, bool, String)>,
    table: &[Verb],
    extras: Vec<ActionDescriptor>,
) -> Vec<ActionDescriptor> {
    let mut out = Vec::new();
    for (name, description, allowed, confirmation, reason) in &catalog {
        let row = table
            .iter()
            .find(|v| v.name == name)
            .unwrap_or_else(|| panic!("{app}.{name} missing from adapter verb table"));
        // Catalog `allowed` is permission state in this host
        // configuration, not intrinsic availability: a verb the
        // host has not opted into is available but facade-gated.
        // Only verbs with no facade method at all are
        // unavailable (never grantable), matching TTEV.
        let available = !is_unavailable(app, name);
        let description = if available {
            description.clone()
        } else {
            format!("{description} [unavailable: {reason}]")
        };
        let _ = allowed;
        out.push(ActionDescriptor {
            id: format!("{app}.{name}"),
            app: app.to_string(),
            name: name.clone(),
            description,
            mutates: row.mutates,
            requires_confirmation: *confirmation || row.force_confirmation,
            available,
            sensitive: is_sensitive(app, name),
            // Destructive P1 verbs are confirmation-required, so
            // transports gate them behind host-approved tokens;
            // they are not host-confirmation-only in-process
            // (unlike terminal execute/kill), because the facade
            // opt-ins above are the extra gate for the worst.
            host_confirmation_only: false,
            input_schema: row.schema.clone(),
        });
    }
    debug_assert_eq!(
        table.len(),
        catalog.len(),
        "{app} verb table / catalog size mismatch"
    );
    out.extend(extras);
    out
}

fn extra(
    app: &str,
    name: &str,
    description: &str,
    mutates: bool,
    confirmation: bool,
    props: &[(&str, &str, bool)],
) -> ActionDescriptor {
    ActionDescriptor {
        id: format!("{app}.{name}"),
        app: app.to_string(),
        name: name.to_string(),
        description: description.to_string(),
        mutates,
        requires_confirmation: confirmation,
        available: true,
        sensitive: is_sensitive(app, name),
        host_confirmation_only: false,
        input_schema: schema(props),
    }
}

/// Refusal for a catalog verb with no facade method, carrying
/// the facade's own availability reason.
fn unavailable(app: &str, name: &str, reason: &str) -> BusError {
    BusError::Unavailable {
        id: format!("{app}.{name}"),
        reason: reason.to_string(),
    }
}

/// Verbs with no facade method: listed, never grantable.
fn is_unavailable(app: &str, name: &str) -> bool {
    matches!(
        (app, name),
        ("browser", "start_download" | "set_privacy_settings")
            | (
                "mail",
                "send_message" | "delete_permanently" | "sync_account"
            )
            | ("calendar", "import_ics" | "send_invitation")
            | ("notes", "purge_note" | "export_notes")
    )
}

/// Sensitive reads: excluded from `readonly`, audit detail
/// redacted, and facade-gated default-off via [`P1Options`].
fn is_sensitive(app: &str, name: &str) -> bool {
    matches!(
        (app, name),
        ("browser", "search_history" | "top_sites")
            | ("mail", "read_message" | "search_messages")
            | ("calendar", "get_event" | "export_ics" | "search_events")
            | ("notes", "read_note" | "search_notes")
            | ("pdf", "page_text" | "search")
            | ("archive", "read_entry")
    )
}

fn arg_i64(args: &Json, key: &str) -> Result<i64, BusError> {
    args.get(key)
        .and_then(Json::as_i64)
        .ok_or_else(|| BusError::InvalidInput {
            reason: format!("missing integer argument {key:?}"),
        })
}

fn opt_i64(args: &Json, key: &str) -> Option<i64> {
    args.get(key).and_then(Json::as_i64)
}

fn str_arr(args: &Json, key: &str) -> Result<Vec<String>, BusError> {
    match args.get(key) {
        Some(Json::Arr(items)) => items
            .iter()
            .map(|i| {
                i.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| BusError::InvalidInput {
                        reason: format!("{key} must be an array of strings"),
                    })
            })
            .collect(),
        _ => Err(BusError::InvalidInput {
            reason: format!("missing string-array argument {key:?}"),
        }),
    }
}

fn opt_u64_arr(args: &Json, key: &str) -> Option<Vec<usize>> {
    match args.get(key) {
        Some(Json::Arr(items)) => {
            let mut out = Vec::new();
            for i in items {
                out.push(i.as_u64()? as usize);
            }
            Some(out)
        }
        _ => None,
    }
}

fn hex_decode(s: &str) -> Result<Vec<u8>, BusError> {
    let bad = || BusError::InvalidInput {
        reason: "expected even-length hex string".into(),
    };
    if s.len() % 2 != 0 {
        return Err(bad());
    }
    let mut out = Vec::with_capacity(s.len() / 2);
    let bytes = s.as_bytes();
    let nib = |b: u8| -> Result<u8, BusError> {
        match b {
            b'0'..=b'9' => Ok(b - b'0'),
            b'a'..=b'f' => Ok(b - b'a' + 10),
            b'A'..=b'F' => Ok(b - b'A' + 10),
            _ => Err(bad()),
        }
    };
    for pair in bytes.chunks(2) {
        out.push((nib(pair[0])? << 4) | nib(pair[1])?);
    }
    Ok(out)
}

fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn paths_json(paths: &[PathBuf]) -> Json {
    Json::Arr(paths.iter().map(|p| Json::s(p.to_string_lossy())).collect())
}

fn strs_json(items: &[String]) -> Json {
    Json::Arr(items.iter().map(Json::s).collect())
}

fn ok_read(result: Json) -> Result<CallOutcome, BusError> {
    Ok(CallOutcome::read(result))
}

fn ok_mutated(result: Json, note: &str) -> Result<CallOutcome, BusError> {
    Ok(CallOutcome::mutated(result, None, Some(note.to_string())))
}

// ---------------------------------------------------------------- browser

pub struct BrowserApp {
    api: crabby_browser::AgentApi,
}

impl BrowserApp {
    pub fn new(
        session: crabby_browser::Session,
        history: crabby_browser::History,
        bookmarks: crabby_browser::Bookmarks,
        downloads: crabby_browser::Downloads,
        privacy: crabby_browser::PrivacySettings,
        allow_history: bool,
    ) -> BrowserApp {
        BrowserApp {
            api: crabby_browser::AgentApi::new(
                session,
                history,
                bookmarks,
                downloads,
                privacy,
                crabby_browser::AgentPermissions {
                    can_read: true,
                    can_read_history: allow_history,
                    can_control: true,
                    require_confirmation: true,
                },
            ),
        }
    }

    fn catalog(&self) -> Vec<(String, String, bool, bool, String)> {
        self.api
            .actions()
            .into_iter()
            .map(|a| {
                (
                    a.name.to_string(),
                    a.description.to_string(),
                    a.allowed,
                    a.requires_confirmation,
                    a.reason,
                )
            })
            .collect()
    }
}

fn tab_json(t: &crabby_browser::TabView) -> Json {
    Json::obj(vec![
        ("index", Json::Num(t.index as f64)),
        ("id", Json::Num(t.id as f64)),
        ("url", Json::s(&t.url)),
        ("title", Json::s(&t.title)),
        ("pinned", Json::Bool(t.pinned)),
        ("active", Json::Bool(t.active)),
        ("load_state", Json::s(t.load_state)),
    ])
}

fn history_json(h: &crabby_browser::HistoryEntry) -> Json {
    Json::obj(vec![
        ("url", Json::s(&h.url)),
        ("title", Json::s(&h.title)),
        ("last_visited", Json::Num(h.last_visited as f64)),
        ("visit_count", Json::Num(h.visit_count as f64)),
    ])
}

impl SemanticApp for BrowserApp {
    fn app_id(&self) -> &'static str {
        "browser"
    }
    fn descriptors(&self) -> Vec<ActionDescriptor> {
        catalog_descriptors(
            "browser",
            self.catalog(),
            &[
                verb("list_tabs", false, &[]),
                verb("list_bookmarks", false, &[("query", "string", false)]),
                verb("list_downloads", false, &[]),
                verb("privacy_settings", false, &[]),
                verb("search_history", false, &[("query", "string", true)]),
                verb("top_sites", false, &[("limit", "integer", false)]),
                verb("open_tab", true, &[("input", "string", true)]),
                verb("navigate_active", true, &[("input", "string", true)]),
                verb("close_tab", true, &[("index", "integer", true)]),
                verb(
                    "add_bookmark",
                    true,
                    &[
                        ("title", "string", true),
                        ("url", "string", true),
                        ("folder", "string", false),
                    ],
                ),
                destructive("remove_bookmark", &[("id", "integer", true)]),
                verb("cancel_download", true, &[("id", "integer", true)]),
                destructive("remove_history_entry", &[("url", "string", true)]),
                destructive(
                    "clear_data",
                    &[
                        ("history", "boolean", false),
                        ("downloads", "boolean", false),
                        ("cookies", "boolean", false),
                        ("cache", "boolean", false),
                    ],
                ),
                destructive("start_download", &[("url", "string", true)]),
                destructive("set_privacy_settings", &[]),
            ],
            vec![],
        )
    }
    fn call(
        &mut self,
        action: &str,
        args: &Json,
        confirmed: bool,
        now: i64,
    ) -> Result<CallOutcome, BusError> {
        match action {
            "list_tabs" => {
                let tabs: Vec<Json> = self
                    .api
                    .list_tabs()
                    .map_err(classify)?
                    .iter()
                    .map(tab_json)
                    .collect();
                ok_read(Json::obj(vec![("tabs", Json::Arr(tabs))]))
            }
            "list_bookmarks" => {
                let items: Vec<Json> = self
                    .api
                    .list_bookmarks(opt_str(args, "query").unwrap_or(""))
                    .map_err(classify)?
                    .iter()
                    .map(|b| {
                        Json::obj(vec![
                            ("id", Json::Num(b.id as f64)),
                            ("title", Json::s(&b.title)),
                            ("url", Json::s(&b.url)),
                            ("folder", Json::s(&b.folder)),
                            ("added", Json::Num(b.added as f64)),
                        ])
                    })
                    .collect();
                ok_read(Json::obj(vec![("bookmarks", Json::Arr(items))]))
            }
            "list_downloads" => {
                let items: Vec<Json> = self
                    .api
                    .list_downloads()
                    .map_err(classify)?
                    .iter()
                    .map(|d| {
                        Json::obj(vec![
                            ("id", Json::Num(d.id as f64)),
                            ("filename", Json::s(&d.filename)),
                            ("source_url", Json::s(&d.source_url)),
                            (
                                "total_bytes",
                                d.total_bytes
                                    .map(|n| Json::Num(n as f64))
                                    .unwrap_or(Json::Null),
                            ),
                            ("received_bytes", Json::Num(d.received_bytes as f64)),
                            ("state", Json::s(d.state.label())),
                            ("started", Json::Num(d.started as f64)),
                            ("error", d.error.as_ref().map(Json::s).unwrap_or(Json::Null)),
                        ])
                    })
                    .collect();
                ok_read(Json::obj(vec![("downloads", Json::Arr(items))]))
            }
            "privacy_settings" => {
                let p = self.api.privacy_settings().map_err(classify)?;
                ok_read(Json::obj(vec![
                    (
                        "tracking_protection",
                        Json::s(format!("{:?}", p.tracking_protection)),
                    ),
                    (
                        "block_third_party_cookies",
                        Json::Bool(p.block_third_party_cookies),
                    ),
                    ("do_not_track", Json::Bool(p.do_not_track)),
                    ("https_only", Json::Bool(p.https_only)),
                    ("clear_on_exit", Json::Bool(p.clear_on_exit)),
                    ("search_engine", Json::s(format!("{:?}", p.search_engine))),
                ]))
            }
            "search_history" => {
                let items: Vec<Json> = self
                    .api
                    .search_history(arg_str(args, "query")?, now)
                    .map_err(classify)?
                    .iter()
                    .map(history_json)
                    .collect();
                ok_read(Json::obj(vec![("history", Json::Arr(items))]))
            }
            "top_sites" => {
                let limit = opt_u64(args, "limit").unwrap_or(20) as usize;
                let items: Vec<Json> = self
                    .api
                    .top_sites(limit, now)
                    .map_err(classify)?
                    .iter()
                    .map(history_json)
                    .collect();
                ok_read(Json::obj(vec![("history", Json::Arr(items))]))
            }
            "open_tab" => {
                let tab = self
                    .api
                    .open_tab(arg_str(args, "input")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![("tab", tab_json(&tab))]),
                    "close the tab to undo",
                )
            }
            "navigate_active" => {
                let tab = self
                    .api
                    .navigate_active(arg_str(args, "input")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![("tab", tab_json(&tab))]),
                    "navigation is recorded, not rendered (no web engine yet)",
                )
            }
            "close_tab" => {
                let url = self
                    .api
                    .close_tab(arg_u64(args, "index")? as usize, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![("closed_url", Json::s(url))]),
                    "reopen the URL to undo",
                )
            }
            "add_bookmark" => {
                let added = self
                    .api
                    .add_bookmark(
                        arg_str(args, "title")?,
                        arg_str(args, "url")?,
                        opt_str(args, "folder").unwrap_or(""),
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![("added", Json::Bool(added))]),
                    "remove the bookmark to undo",
                )
            }
            "remove_bookmark" => {
                self.api
                    .remove_bookmark(arg_u64(args, "id")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![]),
                    "bookmark removal is not undoable via the bus",
                )
            }
            "cancel_download" => {
                self.api
                    .cancel_download(arg_u64(args, "id")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![]),
                    "a cancelled download cannot be resumed by agents",
                )
            }
            "remove_history_entry" => {
                self.api
                    .remove_history_entry(arg_str(args, "url")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(Json::obj(vec![]), "erased history cannot be restored")
            }
            "clear_data" => {
                let selection = crabby_browser::ClearSelection {
                    history: opt_bool(args, "history", false),
                    downloads: opt_bool(args, "downloads", false),
                    cookies: opt_bool(args, "cookies", false),
                    cache: opt_bool(args, "cache", false),
                };
                let report = self
                    .api
                    .clear_data(selection, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![
                        ("history_removed", Json::Num(report.history_removed as f64)),
                        (
                            "downloads_removed",
                            Json::Num(report.downloads_removed as f64),
                        ),
                        ("cookies_removed", Json::Num(report.cookies_removed as f64)),
                        (
                            "cache_bytes_removed",
                            Json::Num(report.cache_bytes_removed as f64),
                        ),
                    ]),
                    "cleared browsing data cannot be restored",
                )
            }
            "start_download" => Err(unavailable(
                "browser",
                action,
                "no web engine or network fetch yet",
            )),
            "set_privacy_settings" => Err(unavailable(
                "browser",
                action,
                "never delegable: permission-changing settings are user-only",
            )),
            other => Err(BusError::UnknownAction {
                id: format!("browser.{other}"),
            }),
        }
    }
    fn undo(&mut self, _token: &UndoToken, _now: i64) -> Result<Json, BusError> {
        Err(BusError::Failed {
            reason: "browser actions return no bus undo tokens".into(),
        })
    }
}

// ------------------------------------------------------------------- mail

pub struct MailApp {
    api: crabby_mail::AgentApi,
}

impl MailApp {
    pub fn new(store: crabby_mail::MailStore, allow_body: bool, allow_queue: bool) -> MailApp {
        MailApp {
            api: crabby_mail::AgentApi::new(
                store,
                crabby_mail::AgentPermissions {
                    can_read: true,
                    can_read_body: allow_body,
                    can_control: true,
                    can_send: allow_queue,
                    require_confirmation: true,
                },
            ),
        }
    }
    fn catalog(&self) -> Vec<(String, String, bool, bool, String)> {
        self.api
            .actions()
            .into_iter()
            .map(|a| {
                (
                    a.name.to_string(),
                    a.description.to_string(),
                    a.allowed,
                    a.requires_confirmation,
                    a.reason,
                )
            })
            .collect()
    }
}

fn summary_json(m: &crabby_mail::MessageSummary) -> Json {
    Json::obj(vec![
        ("id", Json::s(&m.id)),
        ("folder_id", Json::s(&m.folder_id)),
        ("from", Json::s(&m.from)),
        ("to", strs_json(&m.to)),
        ("subject", Json::s(&m.subject)),
        ("date_unix", Json::Num(m.date_unix as f64)),
        ("unread", Json::Bool(m.unread)),
        ("flagged", Json::Bool(m.flagged)),
        ("has_attachment", Json::Bool(m.has_attachment)),
        ("labels", strs_json(&m.labels)),
        ("snippet", Json::s(&m.snippet)),
    ])
}

fn address_json(a: &crabby_mail::Address) -> Json {
    Json::obj(vec![
        ("name", a.name.as_ref().map(Json::s).unwrap_or(Json::Null)),
        ("email", Json::s(&a.email)),
    ])
}

impl SemanticApp for MailApp {
    fn app_id(&self) -> &'static str {
        "mail"
    }
    fn descriptors(&self) -> Vec<ActionDescriptor> {
        catalog_descriptors(
            "mail",
            self.catalog(),
            &[
                verb("list_folders", false, &[]),
                verb("list_messages", false, &[("folder_id", "string", true)]),
                verb(
                    "search_messages",
                    false,
                    &[
                        ("text", "string", true),
                        ("folder_id", "string", false),
                        ("unread_only", "boolean", false),
                    ],
                ),
                verb("read_message", false, &[("id", "string", true)]),
                verb(
                    "mark_read",
                    true,
                    &[("id", "string", true), ("read", "boolean", true)],
                ),
                verb(
                    "set_flagged",
                    true,
                    &[("id", "string", true), ("flagged", "boolean", true)],
                ),
                verb(
                    "move_message",
                    true,
                    &[("id", "string", true), ("folder_id", "string", true)],
                ),
                destructive("trash_message", &[("id", "string", true)]),
                verb(
                    "create_draft",
                    true,
                    &[
                        ("account_id", "string", true),
                        ("to", "array", true),
                        ("subject", "string", true),
                        ("body", "string", true),
                    ],
                ),
                destructive("queue_draft", &[("draft_id", "string", true)]),
                destructive("send_message", &[("draft_id", "string", true)]),
                destructive("delete_permanently", &[("id", "string", true)]),
                destructive("sync_account", &[("account_id", "string", false)]),
            ],
            vec![],
        )
    }
    fn call(
        &mut self,
        action: &str,
        args: &Json,
        confirmed: bool,
        now: i64,
    ) -> Result<CallOutcome, BusError> {
        match action {
            "list_folders" => {
                let items: Vec<Json> = self
                    .api
                    .list_folders()
                    .map_err(classify)?
                    .iter()
                    .map(|f| {
                        Json::obj(vec![
                            ("id", Json::s(&f.id)),
                            ("account_id", Json::s(&f.account_id)),
                            ("name", Json::s(&f.name)),
                            ("kind", Json::s(f.kind)),
                            ("unread_count", Json::Num(f.unread_count as f64)),
                            ("message_count", Json::Num(f.message_count as f64)),
                        ])
                    })
                    .collect();
                ok_read(Json::obj(vec![("folders", Json::Arr(items))]))
            }
            "list_messages" => {
                let items: Vec<Json> = self
                    .api
                    .list_messages(arg_str(args, "folder_id")?)
                    .map_err(classify)?
                    .iter()
                    .map(summary_json)
                    .collect();
                ok_read(Json::obj(vec![("messages", Json::Arr(items))]))
            }
            "search_messages" => {
                let items: Vec<Json> = self
                    .api
                    .search_messages(
                        arg_str(args, "text")?,
                        opt_str(args, "folder_id"),
                        opt_bool(args, "unread_only", false),
                        now,
                    )
                    .map_err(classify)?
                    .iter()
                    .map(summary_json)
                    .collect();
                ok_read(Json::obj(vec![("messages", Json::Arr(items))]))
            }
            "read_message" => {
                let m = self
                    .api
                    .read_message(arg_str(args, "id")?, now)
                    .map_err(classify)?;
                ok_read(Json::obj(vec![(
                    "message",
                    Json::obj(vec![
                        ("id", Json::s(&m.id)),
                        ("folder_id", Json::s(&m.folder_id)),
                        ("from", address_json(&m.from)),
                        ("to", Json::Arr(m.to.iter().map(address_json).collect())),
                        ("cc", Json::Arr(m.cc.iter().map(address_json).collect())),
                        ("subject", Json::s(&m.subject)),
                        ("date_unix", Json::Num(m.date_unix as f64)),
                        ("body_text", Json::s(&m.body_text)),
                        ("unread", Json::Bool(m.unread)),
                        ("flagged", Json::Bool(m.flagged)),
                        (
                            "attachments",
                            Json::Arr(
                                m.attachments
                                    .iter()
                                    .map(|a| {
                                        Json::obj(vec![
                                            ("filename", Json::s(&a.filename)),
                                            ("content_type", Json::s(&a.content_type)),
                                            ("size_bytes", Json::Num(a.size_bytes as f64)),
                                        ])
                                    })
                                    .collect(),
                            ),
                        ),
                        ("labels", strs_json(&m.labels)),
                    ]),
                )]))
            }
            "mark_read" => {
                let id = arg_str(args, "id")?.to_string();
                let read = opt_bool(args, "read", true);
                self.api
                    .mark_read(&id, read, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("id", Json::s(&id)), ("read", Json::Bool(read))]),
                    Some(UndoToken {
                        description: format!("Restore read={} on {id}", !read),
                        payload: Json::obj(vec![
                            ("op", Json::s("mark_read")),
                            ("id", Json::s(id)),
                            ("read", Json::Bool(!read)),
                        ]),
                    }),
                    None,
                ))
            }
            "set_flagged" => {
                let id = arg_str(args, "id")?.to_string();
                let flagged = opt_bool(args, "flagged", true);
                self.api
                    .set_flagged(&id, flagged, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("id", Json::s(&id)), ("flagged", Json::Bool(flagged))]),
                    Some(UndoToken {
                        description: format!("Restore flagged={} on {id}", !flagged),
                        payload: Json::obj(vec![
                            ("op", Json::s("set_flagged")),
                            ("id", Json::s(id)),
                            ("flagged", Json::Bool(!flagged)),
                        ]),
                    }),
                    None,
                ))
            }
            "move_message" => {
                self.api
                    .move_message(
                        arg_str(args, "id")?,
                        arg_str(args, "folder_id")?,
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                ok_mutated(Json::obj(vec![]), "move the message back to undo")
            }
            "trash_message" => {
                self.api
                    .trash_message(arg_str(args, "id")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![]),
                    "trashed mail is recoverable in the GUI; agents have no permanent-delete verb",
                )
            }
            "create_draft" => {
                let id = self
                    .api
                    .create_draft(
                        arg_str(args, "account_id")?,
                        str_arr(args, "to")?,
                        arg_str(args, "subject")?,
                        arg_str(args, "body")?,
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![("draft_id", Json::s(id))]),
                    "trash the draft to undo; nothing was sent",
                )
            }
            "queue_draft" => {
                let entry = self
                    .api
                    .queue_draft(arg_str(args, "draft_id")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![
                        ("draft_id", Json::s(&entry.draft_id)),
                        ("queued_unix", Json::Num(entry.queued_unix as f64)),
                        ("state", Json::s(format!("{:?}", entry.state))),
                    ]),
                    "queued to the Outbox only; this facade never sends",
                )
            }
            // Always refuses in the facade (no SMTP transport);
            // dispatch anyway so the refusal is facade-audited.
            "send_message" => {
                self.api
                    .send_message(arg_str(args, "draft_id")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(Json::obj(vec![]), "unreachable: facade refuses sends")
            }
            "delete_permanently" => Err(unavailable(
                "mail",
                action,
                "trash only; permanent deletion is user-only",
            )),
            "sync_account" => Err(unavailable(
                "mail",
                action,
                "no IMAP transport/credentials in the agent facade",
            )),
            other => Err(BusError::UnknownAction {
                id: format!("mail.{other}"),
            }),
        }
    }
    fn undo(&mut self, token: &UndoToken, now: i64) -> Result<Json, BusError> {
        let id = token
            .payload
            .get("id")
            .and_then(Json::as_str)
            .unwrap_or("")
            .to_string();
        match token.payload.get("op").and_then(Json::as_str) {
            Some("mark_read") => {
                let read = token
                    .payload
                    .get("read")
                    .and_then(Json::as_bool)
                    .unwrap_or(false);
                self.api.mark_read(&id, read, true, now).map_err(classify)?;
                Ok(Json::obj(vec![
                    ("id", Json::s(id)),
                    ("read", Json::Bool(read)),
                ]))
            }
            Some("set_flagged") => {
                let flagged = token
                    .payload
                    .get("flagged")
                    .and_then(Json::as_bool)
                    .unwrap_or(false);
                self.api
                    .set_flagged(&id, flagged, true, now)
                    .map_err(classify)?;
                Ok(Json::obj(vec![
                    ("id", Json::s(id)),
                    ("flagged", Json::Bool(flagged)),
                ]))
            }
            _ => Err(BusError::Failed {
                reason: "unknown mail undo token".into(),
            }),
        }
    }
}

// --------------------------------------------------------------- calendar

pub struct CalendarApp {
    api: crabby_calendar::AgentApi,
}

impl CalendarApp {
    pub fn new(store: crabby_calendar::CalendarStore, allow_details: bool) -> CalendarApp {
        CalendarApp {
            api: crabby_calendar::AgentApi::new(
                store,
                crabby_calendar::AgentPermissions {
                    can_read: true,
                    can_read_details: allow_details,
                    can_control: true,
                    require_confirmation: true,
                },
            ),
        }
    }
    fn catalog(&self) -> Vec<(String, String, bool, bool, String)> {
        self.api
            .actions()
            .into_iter()
            .map(|a| {
                (
                    a.name.to_string(),
                    a.description.to_string(),
                    a.allowed,
                    a.requires_confirmation,
                    a.reason,
                )
            })
            .collect()
    }
}

fn dt_json(dt: crabby_calendar::DateTime) -> Json {
    Json::obj(vec![
        ("unix", Json::Num(dt.epoch_seconds_as_utc() as f64)),
        ("display", Json::s(dt.to_string())),
    ])
}

fn dt_arg(args: &Json, key: &str) -> Result<crabby_calendar::DateTime, BusError> {
    Ok(crabby_calendar::DateTime::from_epoch_seconds_utc(arg_i64(
        args, key,
    )?))
}

impl SemanticApp for CalendarApp {
    fn app_id(&self) -> &'static str {
        "calendar"
    }
    fn descriptors(&self) -> Vec<ActionDescriptor> {
        catalog_descriptors(
            "calendar",
            self.catalog(),
            &[
                verb("list_calendars", false, &[]),
                verb(
                    "occurrences_between",
                    false,
                    &[
                        ("start_unix", "integer", true),
                        ("end_unix", "integer", true),
                    ],
                ),
                verb(
                    "search_events",
                    false,
                    &[("query", "string", true), ("from_unix", "integer", false)],
                ),
                verb("get_event", false, &[("id", "string", true)]),
                verb(
                    "export_ics",
                    false,
                    &[
                        ("calendar_id", "string", true),
                        ("dtstamp_unix", "integer", false),
                    ],
                ),
                verb(
                    "create_event",
                    true,
                    &[
                        ("calendar_id", "string", true),
                        ("title", "string", true),
                        ("start_unix", "integer", true),
                        ("end_unix", "integer", true),
                        ("location", "string", false),
                        ("description", "string", false),
                    ],
                ),
                verb(
                    "update_event",
                    true,
                    &[
                        ("id", "string", true),
                        ("title", "string", false),
                        ("location", "string", false),
                        ("description", "string", false),
                        ("start_unix", "integer", false),
                        ("end_unix", "integer", false),
                    ],
                ),
                destructive("delete_event", &[("id", "string", true)]),
                destructive("import_ics", &[("path", "string", false)]),
                destructive("send_invitation", &[("id", "string", false)]),
            ],
            vec![],
        )
    }
    fn call(
        &mut self,
        action: &str,
        args: &Json,
        confirmed: bool,
        now: i64,
    ) -> Result<CallOutcome, BusError> {
        match action {
            "list_calendars" => {
                let items: Vec<Json> = self
                    .api
                    .list_calendars()
                    .map_err(classify)?
                    .iter()
                    .map(|c| {
                        Json::obj(vec![
                            ("id", Json::s(&c.id)),
                            ("name", Json::s(&c.name)),
                            ("color_hex", Json::s(&c.color_hex)),
                            ("visible", Json::Bool(c.visible)),
                            (
                                "default_reminder_minutes",
                                c.default_reminder_minutes
                                    .map(|n| Json::Num(n as f64))
                                    .unwrap_or(Json::Null),
                            ),
                        ])
                    })
                    .collect();
                ok_read(Json::obj(vec![("calendars", Json::Arr(items))]))
            }
            "occurrences_between" => {
                let items: Vec<Json> = self
                    .api
                    .occurrences_between(dt_arg(args, "start_unix")?, dt_arg(args, "end_unix")?)
                    .map_err(classify)?
                    .iter()
                    .map(|o| {
                        Json::obj(vec![
                            ("event_id", Json::s(&o.event_id)),
                            ("calendar_id", Json::s(&o.calendar_id)),
                            ("title", Json::s(&o.title)),
                            ("location", Json::s(&o.location)),
                            ("start", dt_json(o.start)),
                            ("end", dt_json(o.end)),
                            ("all_day", Json::Bool(o.all_day)),
                            ("is_recurring", Json::Bool(o.is_recurring)),
                            ("status", Json::s(format!("{:?}", o.status))),
                        ])
                    })
                    .collect();
                ok_read(Json::obj(vec![("occurrences", Json::Arr(items))]))
            }
            "search_events" => {
                let from = match opt_i64(args, "from_unix") {
                    Some(secs) => crabby_calendar::DateTime::from_epoch_seconds_utc(secs),
                    None => crabby_calendar::DateTime::from_epoch_seconds_utc(now),
                };
                let items: Vec<Json> = self
                    .api
                    .search_events(arg_str(args, "query")?, from, now)
                    .map_err(classify)?
                    .iter()
                    .map(|e| {
                        Json::obj(vec![
                            ("id", Json::s(&e.id)),
                            ("calendar_id", Json::s(&e.calendar_id)),
                            ("title", Json::s(&e.title)),
                            ("location", Json::s(&e.location)),
                            ("start", dt_json(e.start)),
                            ("end", dt_json(e.end)),
                            ("all_day", Json::Bool(e.all_day)),
                            ("recurring", Json::Bool(e.recurring)),
                            (
                                "recurrence",
                                e.recurrence.as_ref().map(Json::s).unwrap_or(Json::Null),
                            ),
                        ])
                    })
                    .collect();
                ok_read(Json::obj(vec![("events", Json::Arr(items))]))
            }
            "get_event" => {
                let e = self
                    .api
                    .get_event(arg_str(args, "id")?, now)
                    .map_err(classify)?;
                ok_read(Json::obj(vec![(
                    "event",
                    Json::obj(vec![
                        ("id", Json::s(&e.id)),
                        ("calendar_id", Json::s(&e.calendar_id)),
                        ("title", Json::s(&e.title)),
                        ("description", Json::s(&e.description)),
                        ("location", Json::s(&e.location)),
                        ("start", dt_json(e.start)),
                        ("end", dt_json(e.end)),
                        ("all_day", Json::Bool(e.all_day)),
                        ("timezone", Json::s(format!("{:?}", e.timezone))),
                        ("status", Json::s(format!("{:?}", e.status))),
                        ("attendees", strs_json(&e.attendees)),
                    ]),
                )]))
            }
            "export_ics" => {
                let stamp = match opt_i64(args, "dtstamp_unix") {
                    Some(secs) => crabby_calendar::DateTime::from_epoch_seconds_utc(secs),
                    None => crabby_calendar::DateTime::from_epoch_seconds_utc(now),
                };
                let ics = self
                    .api
                    .export_ics(arg_str(args, "calendar_id")?, stamp, now)
                    .map_err(classify)?;
                ok_read(Json::obj(vec![("ics", Json::s(ics))]))
            }
            "create_event" => {
                let id = self
                    .api
                    .create_event(
                        arg_str(args, "calendar_id")?,
                        arg_str(args, "title")?,
                        dt_arg(args, "start_unix")?,
                        dt_arg(args, "end_unix")?,
                        opt_str(args, "location").unwrap_or(""),
                        opt_str(args, "description").unwrap_or(""),
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![("id", Json::s(id))]),
                    "delete the event to undo",
                )
            }
            "update_event" => {
                self.api
                    .update_event(
                        arg_str(args, "id")?,
                        opt_str(args, "title"),
                        opt_str(args, "location"),
                        opt_str(args, "description"),
                        opt_i64(args, "start_unix")
                            .map(crabby_calendar::DateTime::from_epoch_seconds_utc),
                        opt_i64(args, "end_unix")
                            .map(crabby_calendar::DateTime::from_epoch_seconds_utc),
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![]),
                    "event updates are not undoable via the bus",
                )
            }
            "delete_event" => {
                self.api
                    .delete_event(arg_str(args, "id")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![]),
                    "a deleted event series cannot be restored via the bus",
                )
            }
            "import_ics" => Err(unavailable(
                "calendar",
                action,
                "bulk state replacement is user-only",
            )),
            "send_invitation" => Err(unavailable(
                "calendar",
                action,
                "no invitation machinery exists",
            )),
            other => Err(BusError::UnknownAction {
                id: format!("calendar.{other}"),
            }),
        }
    }
    fn undo(&mut self, _token: &UndoToken, _now: i64) -> Result<Json, BusError> {
        Err(BusError::Failed {
            reason: "calendar actions return no bus undo tokens".into(),
        })
    }
}

// ------------------------------------------------------------------ notes

pub struct NotesApp {
    api: crabby_notes::AgentApi,
}

impl NotesApp {
    pub fn new(store: crabby_notes::Store, allow_body: bool) -> NotesApp {
        NotesApp {
            api: crabby_notes::AgentApi::new(
                store,
                crabby_notes::AgentPermissions {
                    can_read: true,
                    can_read_sensitive: allow_body,
                    can_control: true,
                    require_confirmation: true,
                },
            ),
        }
    }
    fn catalog(&self) -> Vec<(String, String, bool, bool, String)> {
        self.api
            .actions()
            .into_iter()
            .map(|a| {
                (
                    a.name.to_string(),
                    a.description.to_string(),
                    a.allowed,
                    a.requires_confirmation,
                    a.reason,
                )
            })
            .collect()
    }
}

fn note_summary_json(n: &crabby_notes::NoteSummary) -> Json {
    Json::obj(vec![
        ("id", Json::Num(n.id as f64)),
        ("title", Json::s(&n.title)),
        (
            "notebook_id",
            n.notebook_id
                .map(|i| Json::Num(i as f64))
                .unwrap_or(Json::Null),
        ),
        ("tags", strs_json(&n.tags)),
        ("pinned", Json::Bool(n.pinned)),
        ("archived", Json::Bool(n.archived)),
        ("trashed", Json::Bool(n.trashed)),
        ("updated_at", Json::Num(n.updated_at as f64)),
        ("word_count", Json::Num(n.word_count as f64)),
        ("excerpt", Json::s(&n.excerpt)),
    ])
}

impl SemanticApp for NotesApp {
    fn app_id(&self) -> &'static str {
        "notes"
    }
    fn descriptors(&self) -> Vec<ActionDescriptor> {
        catalog_descriptors(
            "notes",
            self.catalog(),
            &[
                verb("list_notebooks", false, &[]),
                verb("list_notes", false, &[("view", "string", false)]),
                verb("search_notes", false, &[("query", "string", true)]),
                verb("read_note", false, &[("id", "integer", true)]),
                verb(
                    "create_note",
                    true,
                    &[
                        ("title", "string", true),
                        ("body", "string", false),
                        ("notebook_id", "integer", false),
                    ],
                ),
                verb(
                    "update_note",
                    true,
                    &[
                        ("id", "integer", true),
                        ("title", "string", false),
                        ("body", "string", false),
                    ],
                ),
                verb(
                    "add_tag",
                    true,
                    &[("id", "integer", true), ("tag", "string", true)],
                ),
                verb(
                    "remove_tag",
                    true,
                    &[("id", "integer", true), ("tag", "string", true)],
                ),
                verb(
                    "set_pinned",
                    true,
                    &[("id", "integer", true), ("pinned", "boolean", true)],
                ),
                verb(
                    "set_archived",
                    true,
                    &[("id", "integer", true), ("archived", "boolean", true)],
                ),
                destructive("trash_note", &[("id", "integer", true)]),
                verb("restore_note", true, &[("id", "integer", true)]),
                verb("create_notebook", true, &[("name", "string", true)]),
                verb(
                    "rename_notebook",
                    true,
                    &[("id", "integer", true), ("name", "string", true)],
                ),
                destructive("purge_note", &[("id", "integer", true)]),
                destructive("export_notes", &[]),
            ],
            vec![],
        )
    }
    fn call(
        &mut self,
        action: &str,
        args: &Json,
        confirmed: bool,
        now: i64,
    ) -> Result<CallOutcome, BusError> {
        match action {
            "list_notebooks" => {
                let items: Vec<Json> = self
                    .api
                    .list_notebooks()
                    .map_err(classify)?
                    .iter()
                    .map(|n| {
                        Json::obj(vec![
                            ("id", Json::Num(n.id as f64)),
                            ("name", Json::s(&n.name)),
                            ("color_rgb", Json::Num(n.color_rgb as f64)),
                        ])
                    })
                    .collect();
                ok_read(Json::obj(vec![("notebooks", Json::Arr(items))]))
            }
            "list_notes" => {
                let items: Vec<Json> = self
                    .api
                    .list_notes(opt_str(args, "view").unwrap_or("all"))
                    .map_err(classify)?
                    .iter()
                    .map(note_summary_json)
                    .collect();
                ok_read(Json::obj(vec![("notes", Json::Arr(items))]))
            }
            "search_notes" => {
                let items: Vec<Json> = self
                    .api
                    .search_notes(arg_str(args, "query")?, now)
                    .map_err(classify)?
                    .iter()
                    .map(|h| {
                        Json::obj(vec![
                            ("note", note_summary_json(&h.summary)),
                            ("snippet", Json::s(&h.snippet)),
                        ])
                    })
                    .collect();
                ok_read(Json::obj(vec![("hits", Json::Arr(items))]))
            }
            "read_note" => {
                let n = self
                    .api
                    .read_note(arg_u64(args, "id")?, now)
                    .map_err(classify)?;
                ok_read(Json::obj(vec![(
                    "note",
                    Json::obj(vec![
                        ("id", Json::Num(n.id as f64)),
                        ("title", Json::s(&n.title)),
                        ("body", Json::s(&n.body)),
                        (
                            "notebook_id",
                            n.notebook_id
                                .map(|i| Json::Num(i as f64))
                                .unwrap_or(Json::Null),
                        ),
                        ("tags", strs_json(&n.tags)),
                        ("pinned", Json::Bool(n.pinned)),
                        ("archived", Json::Bool(n.archived)),
                        ("trashed", Json::Bool(n.trashed)),
                        ("created_at", Json::Num(n.created_at as f64)),
                        ("updated_at", Json::Num(n.updated_at as f64)),
                        (
                            "attachments",
                            Json::Arr(
                                n.attachments
                                    .iter()
                                    .map(|a| {
                                        Json::obj(vec![
                                            ("id", Json::Num(a.id as f64)),
                                            ("file_name", Json::s(&a.file_name)),
                                            ("mime", Json::s(&a.mime)),
                                            ("size_bytes", Json::Num(a.size_bytes as f64)),
                                        ])
                                    })
                                    .collect(),
                            ),
                        ),
                    ]),
                )]))
            }
            "create_note" => {
                let id = self
                    .api
                    .create_note(
                        arg_str(args, "title")?,
                        opt_str(args, "body").unwrap_or(""),
                        opt_u64(args, "notebook_id"),
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![("id", Json::Num(id as f64))]),
                    "trash the note to undo",
                )
            }
            "update_note" => {
                self.api
                    .update_note(
                        arg_u64(args, "id")?,
                        opt_str(args, "title"),
                        opt_str(args, "body"),
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![]),
                    "note updates are not undoable via the bus",
                )
            }
            "add_tag" => {
                self.api
                    .add_tag(arg_u64(args, "id")?, arg_str(args, "tag")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(Json::obj(vec![]), "remove the tag to undo")
            }
            "remove_tag" => {
                self.api
                    .remove_tag(arg_u64(args, "id")?, arg_str(args, "tag")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(Json::obj(vec![]), "add the tag back to undo")
            }
            "set_pinned" => {
                let id = arg_u64(args, "id")?;
                let pinned = opt_bool(args, "pinned", true);
                self.api
                    .set_pinned(id, pinned, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![
                        ("id", Json::Num(id as f64)),
                        ("pinned", Json::Bool(pinned)),
                    ]),
                    Some(UndoToken {
                        description: format!("Restore pinned={} on note {id}", !pinned),
                        payload: Json::obj(vec![
                            ("op", Json::s("set_pinned")),
                            ("id", Json::Num(id as f64)),
                            ("value", Json::Bool(!pinned)),
                        ]),
                    }),
                    None,
                ))
            }
            "set_archived" => {
                let id = arg_u64(args, "id")?;
                let archived = opt_bool(args, "archived", true);
                self.api
                    .set_archived(id, archived, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![
                        ("id", Json::Num(id as f64)),
                        ("archived", Json::Bool(archived)),
                    ]),
                    Some(UndoToken {
                        description: format!("Restore archived={} on note {id}", !archived),
                        payload: Json::obj(vec![
                            ("op", Json::s("set_archived")),
                            ("id", Json::Num(id as f64)),
                            ("value", Json::Bool(!archived)),
                        ]),
                    }),
                    None,
                ))
            }
            "trash_note" => {
                let id = arg_u64(args, "id")?;
                self.api.trash_note(id, confirmed, now).map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("id", Json::Num(id as f64))]),
                    Some(UndoToken {
                        description: format!("Restore note {id} from Trash"),
                        payload: Json::obj(vec![
                            ("op", Json::s("restore_note")),
                            ("id", Json::Num(id as f64)),
                        ]),
                    }),
                    None,
                ))
            }
            "restore_note" => {
                let id = arg_u64(args, "id")?;
                self.api
                    .restore_note(id, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("id", Json::Num(id as f64))]),
                    Some(UndoToken {
                        description: format!("Trash note {id} again"),
                        payload: Json::obj(vec![
                            ("op", Json::s("trash_note")),
                            ("id", Json::Num(id as f64)),
                        ]),
                    }),
                    None,
                ))
            }
            "create_notebook" => {
                let id = self
                    .api
                    .create_notebook(arg_str(args, "name")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![("id", Json::Num(id as f64))]),
                    "notebooks cannot be deleted via the bus",
                )
            }
            "rename_notebook" => {
                self.api
                    .rename_notebook(arg_u64(args, "id")?, arg_str(args, "name")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(Json::obj(vec![]), "rename back to undo")
            }
            "purge_note" => Err(unavailable(
                "notes",
                action,
                "trash only; permanent deletion is user-only",
            )),
            "export_notes" => Err(unavailable(
                "notes",
                action,
                "filesystem access is user-only",
            )),
            other => Err(BusError::UnknownAction {
                id: format!("notes.{other}"),
            }),
        }
    }
    fn undo(&mut self, token: &UndoToken, now: i64) -> Result<Json, BusError> {
        let id = token.payload.get("id").and_then(Json::as_u64).unwrap_or(0);
        let value = token
            .payload
            .get("value")
            .and_then(Json::as_bool)
            .unwrap_or(false);
        match token.payload.get("op").and_then(Json::as_str) {
            Some("set_pinned") => {
                self.api
                    .set_pinned(id, value, true, now)
                    .map_err(classify)?;
            }
            Some("set_archived") => {
                self.api
                    .set_archived(id, value, true, now)
                    .map_err(classify)?;
            }
            Some("restore_note") => {
                self.api.restore_note(id, true, now).map_err(classify)?;
            }
            Some("trash_note") => {
                self.api.trash_note(id, true, now).map_err(classify)?;
            }
            _ => {
                return Err(BusError::Failed {
                    reason: "unknown notes undo token".into(),
                })
            }
        }
        Ok(Json::obj(vec![("id", Json::Num(id as f64))]))
    }
}

// ------------------------------------------------------------------ media

pub struct MediaApp {
    api: crabby_media::AgentApi,
}

impl MediaApp {
    pub fn new(library: crabby_media::Library, allow_scan: bool) -> MediaApp {
        MediaApp {
            api: crabby_media::AgentApi::new(
                library,
                crabby_media::AgentPermissions {
                    can_read: true,
                    can_control: true,
                    can_scan: allow_scan,
                    require_confirmation: true,
                },
            ),
        }
    }
    fn catalog(&self) -> Vec<(String, String, bool, bool, String)> {
        self.api
            .actions()
            .into_iter()
            .map(|a| {
                (
                    a.name.to_string(),
                    a.description.to_string(),
                    a.allowed,
                    a.requires_confirmation,
                    a.reason,
                )
            })
            .collect()
    }
}

impl SemanticApp for MediaApp {
    fn app_id(&self) -> &'static str {
        "media"
    }
    fn descriptors(&self) -> Vec<ActionDescriptor> {
        catalog_descriptors(
            "media",
            self.catalog(),
            &[
                verb(
                    "search",
                    false,
                    &[("text", "string", false), ("limit", "integer", false)],
                ),
                verb("player_info", false, &[]),
                verb("play", true, &[("id", "integer", true)]),
                verb("pause", true, &[]),
                verb(
                    "enqueue",
                    true,
                    &[("id", "integer", true), ("play_next", "boolean", false)],
                ),
                destructive("clear_queue", &[]),
                destructive("clear_playlist", &[("name", "string", true)]),
                destructive("remove_from_library", &[("id", "integer", true)]),
                destructive("scan", &[("roots", "array", true)]),
            ],
            vec![],
        )
    }
    fn call(
        &mut self,
        action: &str,
        args: &Json,
        confirmed: bool,
        now: i64,
    ) -> Result<CallOutcome, BusError> {
        match action {
            "search" => {
                let limit = opt_u64(args, "limit").unwrap_or(50) as usize;
                let items: Vec<Json> = self
                    .api
                    .search(opt_str(args, "text").unwrap_or(""), limit)
                    .map_err(classify)?
                    .iter()
                    .map(|t| {
                        Json::obj(vec![
                            ("id", Json::Num(t.id as f64)),
                            ("title", Json::s(&t.title)),
                            ("artist", Json::s(&t.artist)),
                            ("album", Json::s(&t.album)),
                            ("kind", Json::s(&t.kind)),
                            (
                                "duration_secs",
                                t.duration_secs.map(Json::Num).unwrap_or(Json::Null),
                            ),
                        ])
                    })
                    .collect();
                ok_read(Json::obj(vec![("tracks", Json::Arr(items))]))
            }
            "player_info" => {
                let p = self.api.player_info().map_err(classify)?;
                ok_read(Json::obj(vec![
                    ("state", Json::s(&p.state)),
                    (
                        "current_id",
                        p.current_id
                            .map(|i| Json::Num(i as f64))
                            .unwrap_or(Json::Null),
                    ),
                    ("queue_len", Json::Num(p.queue_len as f64)),
                    ("position_secs", Json::Num(p.position_secs)),
                    ("volume", Json::Num(p.volume as f64)),
                    ("muted", Json::Bool(p.muted)),
                ]))
            }
            "play" => {
                self.api.play(arg_u64(args, "id")?, now).map_err(classify)?;
                ok_mutated(Json::obj(vec![]), "pause to undo")
            }
            "pause" => {
                self.api.pause(now).map_err(classify)?;
                ok_mutated(Json::obj(vec![]), "play to undo")
            }
            "enqueue" => {
                self.api
                    .enqueue(
                        arg_u64(args, "id")?,
                        opt_bool(args, "play_next", false),
                        now,
                    )
                    .map_err(classify)?;
                ok_mutated(Json::obj(vec![]), "clear the queue to undo")
            }
            "clear_queue" => {
                self.api.clear_queue(confirmed, now).map_err(classify)?;
                ok_mutated(Json::obj(vec![]), "a cleared queue cannot be restored")
            }
            "clear_playlist" => {
                let removed = self
                    .api
                    .clear_playlist(arg_str(args, "name")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![("removed", Json::Num(removed as f64))]),
                    "a cleared playlist cannot be restored via the bus",
                )
            }
            "remove_from_library" => {
                self.api
                    .remove_from_library(arg_u64(args, "id")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![]),
                    "catalog entry dropped; the file is untouched, rescan to restore",
                )
            }
            "scan" => {
                let roots: Vec<PathBuf> = str_arr(args, "roots")?
                    .into_iter()
                    .map(PathBuf::from)
                    .collect();
                let report = self.api.scan(&roots, confirmed, now).map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![
                        ("audio", Json::Num(report.audio as f64)),
                        ("video", Json::Num(report.video as f64)),
                        (
                            "skipped_non_media",
                            Json::Num(report.skipped_non_media as f64),
                        ),
                        ("errors", Json::Num(report.errors as f64)),
                        ("duplicates", Json::Num(report.duplicates as f64)),
                        ("truncated", Json::Bool(report.truncated)),
                    ]),
                    "scan only adds catalog entries",
                )
            }
            other => Err(BusError::UnknownAction {
                id: format!("media.{other}"),
            }),
        }
    }
    fn undo(&mut self, _token: &UndoToken, _now: i64) -> Result<Json, BusError> {
        Err(BusError::Failed {
            reason: "media actions return no bus undo tokens".into(),
        })
    }
}

// -------------------------------------------------------------------- pdf

pub struct PdfApp {
    api: crabby_pdf::AgentApi,
}

impl PdfApp {
    pub fn new(
        document: crabby_pdf::Document,
        annotations: crabby_pdf::AnnotationStore,
        sidecar: Option<PathBuf>,
        allow_text: bool,
    ) -> PdfApp {
        PdfApp {
            api: crabby_pdf::AgentApi::new(
                document,
                annotations,
                sidecar,
                crabby_pdf::AgentPermissions {
                    can_read: true,
                    can_read_text: allow_text,
                    can_control: true,
                    require_confirmation: true,
                },
            ),
        }
    }
    fn catalog(&self) -> Vec<(String, String, bool, bool, String)> {
        self.api
            .actions()
            .into_iter()
            .map(|a| {
                (
                    a.name.to_string(),
                    a.description.to_string(),
                    a.allowed,
                    a.requires_confirmation,
                    a.reason,
                )
            })
            .collect()
    }
}

impl SemanticApp for PdfApp {
    fn app_id(&self) -> &'static str {
        "pdf"
    }
    fn descriptors(&self) -> Vec<ActionDescriptor> {
        catalog_descriptors(
            "pdf",
            self.catalog(),
            &[
                verb("info", false, &[]),
                verb("search", false, &[("query", "string", true)]),
                verb("page_text", false, &[("page", "integer", true)]),
                verb("goto_page", true, &[("page", "integer", true)]),
                verb(
                    "add_note",
                    true,
                    &[("page", "integer", true), ("text", "string", true)],
                ),
                destructive("remove_annotation", &[("id", "integer", true)]),
                destructive("clear_annotations", &[]),
                destructive("save_annotations", &[]),
            ],
            vec![extra(
                "pdf",
                "add_highlight",
                "Add a highlight annotation (facade method omitted from its catalog)",
                true,
                false,
                &[
                    ("page", "integer", true),
                    ("x", "number", true),
                    ("y", "number", true),
                    ("w", "number", true),
                    ("h", "number", true),
                ],
            )],
        )
    }
    fn call(
        &mut self,
        action: &str,
        args: &Json,
        confirmed: bool,
        now: i64,
    ) -> Result<CallOutcome, BusError> {
        match action {
            "info" => {
                let info = self.api.info().map_err(classify)?;
                ok_read(Json::obj(vec![
                    ("title", Json::s(&info.title)),
                    (
                        "author",
                        info.author.as_ref().map(Json::s).unwrap_or(Json::Null),
                    ),
                    ("page_count", Json::Num(info.page_count as f64)),
                    ("current_page", Json::Num(info.current_page as f64)),
                    ("summary", Json::s(&info.summary)),
                    ("searchable_pages", Json::Num(info.searchable_pages as f64)),
                    ("annotation_count", Json::Num(info.annotation_count as f64)),
                ]))
            }
            "search" => {
                let items: Vec<Json> = self
                    .api
                    .search(arg_str(args, "query")?, now)
                    .map_err(classify)?
                    .iter()
                    .map(|h| {
                        Json::obj(vec![
                            ("page", Json::Num(h.page as f64)),
                            ("offset", Json::Num(h.offset as f64)),
                            ("len", Json::Num(h.len as f64)),
                            ("snippet", Json::s(&h.snippet)),
                        ])
                    })
                    .collect();
                ok_read(Json::obj(vec![("hits", Json::Arr(items))]))
            }
            "page_text" => {
                let text = self
                    .api
                    .page_text(arg_u64(args, "page")? as usize, now)
                    .map_err(classify)?;
                ok_read(Json::obj(vec![("text", Json::s(text))]))
            }
            "goto_page" => {
                self.api
                    .goto_page(arg_u64(args, "page")? as usize, now)
                    .map_err(classify)?;
                ok_mutated(Json::obj(vec![]), "navigate back to undo")
            }
            "add_note" => {
                let id = self
                    .api
                    .add_note(arg_u64(args, "page")? as usize, arg_str(args, "text")?, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![("id", Json::Num(id as f64))]),
                    "remove the annotation to undo",
                )
            }
            "add_highlight" => {
                let num = |key: &str| -> Result<f32, BusError> {
                    args.get(key)
                        .and_then(Json::as_f64)
                        .map(|n| n as f32)
                        .ok_or_else(|| BusError::InvalidInput {
                            reason: format!("missing number argument {key:?}"),
                        })
                };
                let rect = crabby_pdf::PageRect {
                    x: num("x")?,
                    y: num("y")?,
                    w: num("w")?,
                    h: num("h")?,
                };
                let id = self
                    .api
                    .add_highlight(arg_u64(args, "page")? as usize, rect, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![("id", Json::Num(id as f64))]),
                    "remove the annotation to undo",
                )
            }
            "remove_annotation" => {
                self.api
                    .remove_annotation(arg_u64(args, "id")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![]),
                    "a removed annotation cannot be restored via the bus",
                )
            }
            "clear_annotations" => {
                let removed = self
                    .api
                    .clear_annotations(confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![("removed", Json::Num(removed as f64))]),
                    "cleared annotations cannot be restored via the bus",
                )
            }
            "save_annotations" => {
                let path = self
                    .api
                    .save_annotations(confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![("path", Json::s(path.to_string_lossy()))]),
                    "the sidecar file was written; delete it to undo",
                )
            }
            other => Err(BusError::UnknownAction {
                id: format!("pdf.{other}"),
            }),
        }
    }
    fn undo(&mut self, _token: &UndoToken, _now: i64) -> Result<Json, BusError> {
        Err(BusError::Failed {
            reason: "pdf actions return no bus undo tokens".into(),
        })
    }
}

// ---------------------------------------------------------------- archive

pub struct ArchiveApp {
    api: crabby_archive::agent::AgentApi,
}

impl ArchiveApp {
    pub fn new(
        doc: crabby_archive::ArchiveDoc,
        allowed_root: Option<PathBuf>,
        allow_content: bool,
        allow_overwrite: bool,
    ) -> ArchiveApp {
        ArchiveApp {
            api: crabby_archive::agent::AgentApi::new(
                doc,
                allowed_root,
                crabby_archive::agent::AgentPermissions {
                    can_read: true,
                    can_read_content: allow_content,
                    can_control: true,
                    can_overwrite: allow_overwrite,
                    require_confirmation: true,
                },
            ),
        }
    }
    fn catalog(&self) -> Vec<(String, String, bool, bool, String)> {
        self.api
            .actions()
            .into_iter()
            .map(|a| {
                (
                    a.name.to_string(),
                    a.description.to_string(),
                    a.allowed,
                    a.requires_confirmation,
                    a.reason,
                )
            })
            .collect()
    }
}

impl SemanticApp for ArchiveApp {
    fn app_id(&self) -> &'static str {
        "archive"
    }
    fn descriptors(&self) -> Vec<ActionDescriptor> {
        catalog_descriptors(
            "archive",
            self.catalog(),
            &[
                verb("list", false, &[("query", "string", false)]),
                verb("test_integrity", false, &[]),
                verb("read_entry", false, &[("index", "integer", true)]),
                destructive(
                    "extract",
                    &[
                        ("dest", "string", true),
                        ("indices", "array", false),
                        ("overwrite", "string", false),
                    ],
                ),
                destructive(
                    "extract_replace",
                    &[("dest", "string", true), ("indices", "array", false)],
                ),
                destructive(
                    "create_archive",
                    &[
                        ("paths", "array", true),
                        ("out", "string", true),
                        ("format", "string", false),
                        ("level", "string", false),
                    ],
                ),
            ],
            vec![],
        )
    }
    fn call(
        &mut self,
        action: &str,
        args: &Json,
        confirmed: bool,
        now: i64,
    ) -> Result<CallOutcome, BusError> {
        match action {
            "list" => {
                let items: Vec<Json> = self
                    .api
                    .list(opt_str(args, "query").unwrap_or(""))
                    .map_err(classify)?
                    .iter()
                    .map(|e| {
                        Json::obj(vec![
                            ("index", Json::Num(e.index as f64)),
                            ("name", Json::s(&e.name)),
                            ("size", Json::Num(e.size as f64)),
                            (
                                "packed_size",
                                e.packed_size
                                    .map(|n| Json::Num(n as f64))
                                    .unwrap_or(Json::Null),
                            ),
                            ("is_dir", Json::Bool(e.is_dir)),
                            (
                                "modified_unix",
                                e.modified_unix
                                    .map(|n| Json::Num(n as f64))
                                    .unwrap_or(Json::Null),
                            ),
                            ("method", Json::s(&e.method)),
                            ("encryption", Json::s(e.encryption.label())),
                            ("is_link", Json::Bool(e.is_link)),
                        ])
                    })
                    .collect();
                ok_read(Json::obj(vec![("entries", Json::Arr(items))]))
            }
            "test_integrity" => {
                let report = self.api.test_integrity().map_err(classify)?;
                let results: Vec<Json> = report
                    .results
                    .iter()
                    .map(|(name, status)| {
                        Json::obj(vec![
                            ("name", Json::s(name)),
                            ("status", Json::s(format!("{status:?}"))),
                        ])
                    })
                    .collect();
                ok_read(Json::obj(vec![
                    ("ok_count", Json::Num(report.ok_count() as f64)),
                    ("results", Json::Arr(results)),
                ]))
            }
            "read_entry" => {
                let bytes = self
                    .api
                    .read_entry(arg_u64(args, "index")? as usize, now)
                    .map_err(classify)?;
                let mut pairs = vec![("bytes", Json::Num(bytes.len() as f64))];
                match std::str::from_utf8(&bytes) {
                    Ok(text) => pairs.push(("text", Json::s(text))),
                    Err(_) => pairs.push(("hex", Json::s(hex_encode(&bytes)))),
                }
                ok_read(Json::obj(pairs))
            }
            "extract" | "extract_replace" => {
                let overwrite = if action == "extract_replace" {
                    crabby_archive::Overwrite::Replace
                } else {
                    match opt_str(args, "overwrite").unwrap_or("skip") {
                        "skip" => crabby_archive::Overwrite::Skip,
                        "fail" => crabby_archive::Overwrite::Fail,
                        // Replace is its own verb so the grant
                        // and confirmation are explicit.
                        other => {
                            return Err(BusError::InvalidInput {
                                reason: format!(
                                    "overwrite must be skip|fail here (got {other:?}); use archive.extract_replace to replace"
                                ),
                            })
                        }
                    }
                };
                let indices = opt_u64_arr(args, "indices");
                let dest = PathBuf::from(arg_str(args, "dest")?);
                let report = self
                    .api
                    .extract(indices.as_deref(), &dest, overwrite, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![
                        ("written", paths_json(&report.written)),
                        ("skipped", paths_json(&report.skipped)),
                        ("bytes_written", Json::Num(report.bytes_written as f64)),
                    ]),
                    "delete the extracted files to undo; replaced files cannot be restored",
                )
            }
            "create_archive" => {
                let format = match opt_str(args, "format").unwrap_or("zip") {
                    "zip" => crabby_archive::CreateFormat::Zip,
                    "tar" => crabby_archive::CreateFormat::Tar,
                    "tar_gz" | "targz" => crabby_archive::CreateFormat::TarGz,
                    other => {
                        return Err(BusError::InvalidInput {
                            reason: format!("format must be zip|tar|tar_gz, got {other:?}"),
                        })
                    }
                };
                let level = match opt_str(args, "level").unwrap_or("normal") {
                    "store" => crabby_archive::CompressionLevel::Store,
                    "fast" => crabby_archive::CompressionLevel::Fast,
                    "normal" => crabby_archive::CompressionLevel::Normal,
                    "maximum" => crabby_archive::CompressionLevel::Maximum,
                    other => {
                        return Err(BusError::InvalidInput {
                            reason: format!(
                                "level must be store|fast|normal|maximum, got {other:?}"
                            ),
                        })
                    }
                };
                let paths: Vec<PathBuf> = str_arr(args, "paths")?
                    .into_iter()
                    .map(PathBuf::from)
                    .collect();
                let out = PathBuf::from(arg_str(args, "out")?);
                let bytes = self
                    .api
                    .create_archive(
                        &paths,
                        &out,
                        crabby_archive::CreateSpec { format, level },
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![
                        ("out", Json::s(out.to_string_lossy())),
                        ("bytes", Json::Num(bytes as f64)),
                    ]),
                    "delete the created archive to undo",
                )
            }
            other => Err(BusError::UnknownAction {
                id: format!("archive.{other}"),
            }),
        }
    }
    fn undo(&mut self, _token: &UndoToken, _now: i64) -> Result<Json, BusError> {
        Err(BusError::Failed {
            reason: "archive actions return no bus undo tokens".into(),
        })
    }
}

// ----------------------------------------------------------------- backup

pub struct BackupApp {
    api: crabby_backup::agent::AgentApi,
}

impl BackupApp {
    pub fn new(
        jobs: Vec<crabby_backup::BackupJob>,
        allow_overwrite: bool,
        allow_prune: bool,
    ) -> BackupApp {
        BackupApp {
            api: crabby_backup::agent::AgentApi::new(
                jobs,
                crabby_backup::agent::AgentPermissions {
                    can_read: true,
                    can_control: true,
                    can_overwrite: allow_overwrite,
                    can_prune: allow_prune,
                    require_confirmation: true,
                },
            ),
        }
    }
    fn catalog(&self) -> Vec<(String, String, bool, bool, String)> {
        self.api
            .actions()
            .into_iter()
            .map(|a| {
                (
                    a.name.to_string(),
                    a.description.to_string(),
                    a.allowed,
                    a.requires_confirmation,
                    a.reason,
                )
            })
            .collect()
    }
}

impl SemanticApp for BackupApp {
    fn app_id(&self) -> &'static str {
        "backup"
    }
    fn descriptors(&self) -> Vec<ActionDescriptor> {
        catalog_descriptors(
            "backup",
            self.catalog(),
            &[
                verb("list_jobs", false, &[]),
                verb(
                    "verify",
                    false,
                    &[("job_id", "string", true), ("snapshot_id", "string", true)],
                ),
                verb(
                    "plan_restore",
                    false,
                    &[
                        ("job_id", "string", true),
                        ("snapshot_id", "string", true),
                        ("target_root", "string", true),
                        ("policy", "string", false),
                    ],
                ),
                destructive("run_backup", &[("job_id", "string", true)]),
                destructive("execute_restore", &[]),
                destructive("execute_restore_overwrite", &[]),
                destructive("apply_retention", &[("job_id", "string", true)]),
            ],
            vec![
                extra(
                    "backup",
                    "list_snapshots",
                    "Snapshots of one job (facade method omitted from its catalog)",
                    false,
                    false,
                    &[("job_id", "string", true)],
                ),
                extra(
                    "backup",
                    "history",
                    "Backup history of one job (facade method omitted from its catalog)",
                    false,
                    false,
                    &[("job_id", "string", true)],
                ),
            ],
        )
    }
    fn call(
        &mut self,
        action: &str,
        args: &Json,
        confirmed: bool,
        now: i64,
    ) -> Result<CallOutcome, BusError> {
        match action {
            "list_jobs" => {
                let items: Vec<Json> = self
                    .api
                    .list_jobs()
                    .map_err(classify)?
                    .iter()
                    .map(|j| {
                        Json::obj(vec![
                            ("id", Json::s(&j.id)),
                            ("name", Json::s(&j.name)),
                            ("sources", paths_json(&j.sources)),
                            ("destination", Json::s(j.destination.to_string_lossy())),
                            ("enabled", Json::Bool(j.enabled)),
                            ("snapshot_count", Json::Num(j.snapshot_count as f64)),
                        ])
                    })
                    .collect();
                ok_read(Json::obj(vec![("jobs", Json::Arr(items))]))
            }
            "list_snapshots" => {
                let items: Vec<Json> = self
                    .api
                    .list_snapshots(arg_str(args, "job_id")?)
                    .map_err(classify)?
                    .iter()
                    .map(|s| {
                        Json::obj(vec![
                            ("id", Json::s(&s.id)),
                            ("created_unix", Json::Num(s.created_unix as f64)),
                            ("files", Json::Num(s.files as f64)),
                            ("bytes", Json::Num(s.bytes as f64)),
                        ])
                    })
                    .collect();
                ok_read(Json::obj(vec![("snapshots", Json::Arr(items))]))
            }
            "history" => {
                let items: Vec<Json> = self
                    .api
                    .history(arg_str(args, "job_id")?)
                    .map_err(classify)?
                    .iter()
                    .map(|h| {
                        Json::obj(vec![
                            ("unix", Json::Num(h.unix as f64)),
                            ("job_id", Json::s(&h.job_id)),
                            ("event", Json::s(format!("{:?}", h.event))),
                            ("snapshot_id", Json::s(&h.snapshot_id)),
                            ("files", Json::Num(h.files as f64)),
                            ("bytes", Json::Num(h.bytes as f64)),
                            ("message", Json::s(&h.message)),
                        ])
                    })
                    .collect();
                ok_read(Json::obj(vec![("history", Json::Arr(items))]))
            }
            "verify" => {
                let report = self
                    .api
                    .verify(arg_str(args, "job_id")?, arg_str(args, "snapshot_id")?, now)
                    .map_err(classify)?;
                ok_read(Json::obj(vec![
                    ("snapshot_id", Json::s(&report.snapshot_id)),
                    ("checked", Json::Num(report.checked as f64)),
                    ("ok", Json::Num(report.ok as f64)),
                    ("missing", strs_json(&report.missing)),
                    ("corrupt", strs_json(&report.corrupt)),
                ]))
            }
            "plan_restore" => {
                let policy = match opt_str(args, "policy").unwrap_or("skip_existing") {
                    "skip_existing" => crabby_backup::ConflictPolicy::SkipExisting,
                    "keep_both" => crabby_backup::ConflictPolicy::KeepBoth,
                    "fail_on_conflict" => crabby_backup::ConflictPolicy::FailOnConflict,
                    // Overwrite plans are plannable here; the
                    // execute verb + can_overwrite gate them.
                    "overwrite" => crabby_backup::ConflictPolicy::Overwrite,
                    other => {
                        return Err(BusError::InvalidInput {
                            reason: format!(
                                "policy must be skip_existing|keep_both|fail_on_conflict|overwrite, got {other:?}"
                            ),
                        })
                    }
                };
                let target = PathBuf::from(arg_str(args, "target_root")?);
                let plan = self
                    .api
                    .plan_restore(
                        arg_str(args, "job_id")?,
                        arg_str(args, "snapshot_id")?,
                        &target,
                        policy,
                        now,
                    )
                    .map_err(classify)?;
                ok_read(Json::obj(vec![
                    ("snapshot_id", Json::s(&plan.snapshot_id)),
                    ("target_root", Json::s(plan.target_root.to_string_lossy())),
                    ("policy", Json::s(format!("{:?}", plan.policy))),
                    ("summary", Json::s(&plan.summary)),
                    ("conflicts", Json::Num(plan.conflicts as f64)),
                    ("writable_bytes", Json::Num(plan.writable_bytes as f64)),
                    (
                        "note",
                        Json::s(
                            "plan only, nothing written; execute_restore runs the pending plan",
                        ),
                    ),
                ]))
            }
            "run_backup" => {
                let report = self
                    .api
                    .run_backup(arg_str(args, "job_id")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![
                        ("snapshot_id", Json::s(&report.snapshot_id)),
                        (
                            "snapshot_dir",
                            Json::s(report.snapshot_dir.to_string_lossy()),
                        ),
                        ("copied_files", Json::Num(report.copied_files as f64)),
                        ("copied_bytes", Json::Num(report.copied_bytes as f64)),
                        (
                            "hardlinked_files",
                            Json::Num(report.hardlinked_files as f64),
                        ),
                        (
                            "skipped_symlinks",
                            Json::Num(report.skipped_symlinks as f64),
                        ),
                        (
                            "skipped_excluded",
                            Json::Num(report.skipped_excluded as f64),
                        ),
                    ]),
                    "the snapshot stays until retention prunes it",
                )
            }
            // Both verbs run the pending plan; the facade itself
            // refuses an Overwrite-policy plan without
            // can_overwrite, whichever verb was granted.
            "execute_restore" | "execute_restore_overwrite" => {
                let report = self.api.execute_restore(confirmed, now).map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![
                        ("copied", Json::Num(report.copied as f64)),
                        ("overwritten", Json::Num(report.overwritten as f64)),
                        ("renamed", Json::Num(report.renamed as f64)),
                        ("skipped", Json::Num(report.skipped as f64)),
                        ("bytes", Json::Num(report.bytes as f64)),
                    ]),
                    "restored files are not undoable via the bus",
                )
            }
            "apply_retention" => {
                let pruned = self
                    .api
                    .apply_retention(arg_str(args, "job_id")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![("pruned", strs_json(&pruned))]),
                    "pruned snapshots are deleted and cannot be restored",
                )
            }
            other => Err(BusError::UnknownAction {
                id: format!("backup.{other}"),
            }),
        }
    }
    fn undo(&mut self, _token: &UndoToken, _now: i64) -> Result<Json, BusError> {
        Err(BusError::Failed {
            reason: "backup actions return no bus undo tokens".into(),
        })
    }
}

// ------------------------------------------------------------------ store

pub struct StoreApp {
    api: crabby_store::agent::AgentApi,
}

impl StoreApp {
    pub fn new(pinned_key: Option<[u8; 32]>, channel: &str) -> StoreApp {
        StoreApp {
            api: crabby_store::agent::AgentApi::new(
                pinned_key,
                channel,
                crabby_store::agent::AgentPermissions {
                    can_read: true,
                    can_control: true,
                    require_confirmation: true,
                },
            ),
        }
    }
    fn catalog(&self) -> Vec<(String, String, bool, bool, String)> {
        self.api
            .actions()
            .into_iter()
            .map(|a| {
                (
                    a.name.to_string(),
                    a.description.to_string(),
                    a.allowed,
                    a.requires_confirmation,
                    a.reason,
                )
            })
            .collect()
    }
}

impl SemanticApp for StoreApp {
    fn app_id(&self) -> &'static str {
        "store"
    }
    fn descriptors(&self) -> Vec<ActionDescriptor> {
        catalog_descriptors(
            "store",
            self.catalog(),
            &[
                verb("search", false, &[("query", "string", false)]),
                verb("installed", false, &[]),
                verb("update_offers", false, &[]),
                destructive("load_manifest", &[("path", "string", true)]),
                destructive(
                    "install",
                    &[("app_id", "string", true), ("artifact_hex", "string", true)],
                ),
                destructive("uninstall", &[("app_id", "string", true)]),
            ],
            vec![],
        )
    }
    fn call(
        &mut self,
        action: &str,
        args: &Json,
        confirmed: bool,
        now: i64,
    ) -> Result<CallOutcome, BusError> {
        match action {
            "search" => {
                let items: Vec<Json> = self
                    .api
                    .search(opt_str(args, "query").unwrap_or(""))
                    .map_err(classify)?
                    .iter()
                    .map(|a| {
                        Json::obj(vec![
                            ("id", Json::s(&a.id)),
                            ("name", Json::s(&a.name)),
                            (
                                "version",
                                a.version.as_ref().map(Json::s).unwrap_or(Json::Null),
                            ),
                            ("installable", Json::Bool(a.installable)),
                            ("state", Json::s(&a.state)),
                        ])
                    })
                    .collect();
                ok_read(Json::obj(vec![("apps", Json::Arr(items))]))
            }
            "installed" => {
                let items: Vec<Json> = self
                    .api
                    .installed()
                    .map_err(classify)?
                    .iter()
                    .map(|(id, version)| {
                        Json::obj(vec![("id", Json::s(id)), ("version", Json::s(version))])
                    })
                    .collect();
                ok_read(Json::obj(vec![("installed", Json::Arr(items))]))
            }
            "update_offers" => {
                let items: Vec<Json> = self
                    .api
                    .update_offers()
                    .map_err(classify)?
                    .iter()
                    .map(|o| {
                        Json::obj(vec![
                            ("app_id", Json::s(&o.app_id)),
                            ("installed", Json::s(o.installed.to_string())),
                            ("available", Json::s(o.available.to_string())),
                            ("size_bytes", Json::Num(o.size_bytes as f64)),
                            ("release_notes", Json::s(&o.release_notes)),
                        ])
                    })
                    .collect();
                ok_read(Json::obj(vec![("offers", Json::Arr(items))]))
            }
            "load_manifest" => {
                let path = PathBuf::from(arg_str(args, "path")?);
                let entries = self
                    .api
                    .load_manifest(&path, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![("entries", Json::Num(entries as f64))]),
                    "manifest verified against the host-pinned key; nothing installed yet",
                )
            }
            "install" => {
                let artifact = hex_decode(arg_str(args, "artifact_hex")?)?;
                let state = self
                    .api
                    .install(arg_str(args, "app_id")?, &artifact, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![("state", Json::s(state.chip_label()))]),
                    "uninstall to undo; install required a verified signed manifest",
                )
            }
            "uninstall" => {
                let state = self
                    .api
                    .uninstall(arg_str(args, "app_id")?, confirmed, now)
                    .map_err(classify)?;
                ok_mutated(
                    Json::obj(vec![("state", Json::s(state.chip_label()))]),
                    "reinstall from a verified manifest to undo",
                )
            }
            other => Err(BusError::UnknownAction {
                id: format!("store.{other}"),
            }),
        }
    }
    fn undo(&mut self, _token: &UndoToken, _now: i64) -> Result<Json, BusError> {
        Err(BusError::Failed {
            reason: "store actions return no bus undo tokens".into(),
        })
    }
}

/// Register the nine P1 apps with session-local empty/sample
/// state (hosts owning real app state register adapters
/// directly). PDF/archive use their built-in sample documents,
/// since there is no empty-document constructor; everything
/// else starts empty. Sensitive surfaces follow `opts`.
pub fn register_p1(registry: &mut crate::bus::Registry, opts: &P1Options) {
    registry.register(Box::new(BrowserApp::new(
        crabby_browser::Session::new(),
        crabby_browser::History::new(),
        crabby_browser::Bookmarks::new(),
        crabby_browser::Downloads::new(),
        crabby_browser::PrivacySettings::default(),
        opts.allow_history,
    )));
    registry.register(Box::new(MailApp::new(
        crabby_mail::MailStore::new(),
        opts.allow_mail_body,
        opts.allow_mail_queue,
    )));
    registry.register(Box::new(CalendarApp::new(
        crabby_calendar::CalendarStore::new(),
        opts.allow_calendar_details,
    )));
    registry.register(Box::new(NotesApp::new(
        crabby_notes::Store::new(),
        opts.allow_notes_body,
    )));
    registry.register(Box::new(MediaApp::new(
        crabby_media::Library::new(),
        opts.allow_media_scan,
    )));
    registry.register(Box::new(PdfApp::new(
        crabby_pdf::Document::sample(),
        crabby_pdf::AnnotationStore::new(),
        None,
        opts.allow_pdf_text,
    )));
    registry.register(Box::new(ArchiveApp::new(
        crabby_archive::sample_archive(),
        opts.archive_root.clone(),
        opts.allow_archive_content,
        opts.allow_overwrite,
    )));
    registry.register(Box::new(BackupApp::new(
        Vec::new(),
        opts.allow_overwrite,
        opts.allow_backup_prune,
    )));
    registry.register(Box::new(StoreApp::new(
        opts.store_pinned_key,
        &opts.store_channel,
    )));
}
