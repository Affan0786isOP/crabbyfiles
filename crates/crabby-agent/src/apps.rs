//! Adapters plugging each suite app's semantic facade into the
//! bus. Descriptors are derived from the apps' own `actions()`
//! where they exist, so the registry cannot drift from what the
//! app actually enforces; schemas and mutation flags are added
//! here, once.
//!
//! Calculator/clock/clipboard/paint descriptors are derived
//! from each facade's own `actions()` catalog plus a schema /
//! mutation table here; a facade verb missing from the table
//! panics (covered by the completeness tests at the bottom of
//! this file), so the registry cannot silently drift behind a
//! facade again. Office lives in [`crate::office`]; files has
//! no catalog, so its table is hand-kept against
//! `crabby_core::AgentRequest` (undo is `bus.undo`, redo is
//! `files.redo`).
//!
//! Adapter permission stance: the bus gate (grants +
//! confirmation) is the deciding layer, so facades are built
//! with control allowed and confirmation required, and the
//! bus-resolved `confirmed` flag is passed through — both
//! layers audit the same decision. The exceptions are
//! capability restrictions the bus cannot express: clipboard
//! sensitive reads stay off unless the host enables them, and
//! paint export is confined to a host-chosen root (or denied).

use std::path::PathBuf;

use crabby_core::{
    Access, Agent, AgentConflict, AgentEntry, AgentError, AgentPolicy, AgentRequest, AgentResponse,
};

use crate::bus::{
    arg_f64, arg_str, arg_u64, classify, opt_bool, opt_str, opt_u64, schema, ActionDescriptor,
    BusError, CallOutcome, SemanticApp, UndoToken,
};
use crate::json::Json;

fn desc(
    app: &str,
    name: &str,
    description: &str,
    mutates: bool,
    requires_confirmation: bool,
    input_schema: Json,
) -> ActionDescriptor {
    ActionDescriptor {
        id: format!("{app}.{name}"),
        app: app.to_string(),
        name: name.to_string(),
        description: description.to_string(),
        mutates,
        requires_confirmation,
        available: true,
        sensitive: false,
        host_confirmation_only: false,
        input_schema,
    }
}

/// One row of a facade-catalog adapter table: mutation flag +
/// input schema. Confirmation comes from the facade catalog.
struct FacadeVerb {
    name: &'static str,
    mutates: bool,
    schema: Json,
}

fn fv(name: &'static str, mutates: bool, props: &[(&str, &str, bool)]) -> FacadeVerb {
    FacadeVerb {
        name,
        mutates,
        schema: schema(props),
    }
}

/// Build descriptors from a facade `actions()` catalog
/// `(name, description, requires_confirmation)` plus the
/// adapter table. Panics if the table and catalog disagree —
/// a new facade verb must be wired here, never silently
/// dropped from the registry. `sensitive` names are excluded
/// from `readonly` and audit-redacted; `suffix` optionally
/// appends an honest host-state note per verb.
fn facade_descriptors(
    app: &str,
    catalog: Vec<(&str, &str, bool)>,
    table: &[FacadeVerb],
    sensitive: &[&str],
    suffix: &dyn Fn(&str) -> Option<&'static str>,
) -> Vec<ActionDescriptor> {
    assert_eq!(
        table.len(),
        catalog.len(),
        "{app} adapter verb table / facade catalog size mismatch"
    );
    catalog
        .into_iter()
        .map(|(name, description, confirmation)| {
            let row = table
                .iter()
                .find(|v| v.name == name)
                .unwrap_or_else(|| panic!("{app}.{name} missing from adapter verb table"));
            let description = match suffix(name) {
                Some(extra) => format!("{description} {extra}"),
                None => description.to_string(),
            };
            ActionDescriptor {
                id: format!("{app}.{name}"),
                app: app.to_string(),
                name: name.to_string(),
                description,
                mutates: row.mutates,
                requires_confirmation: confirmation,
                available: true,
                sensitive: sensitive.contains(&name),
                host_confirmation_only: false,
                input_schema: row.schema.clone(),
            }
        })
        .collect()
}

fn arg_i64(args: &Json, key: &str) -> Result<i64, BusError> {
    args.get(key)
        .and_then(Json::as_i64)
        .ok_or_else(|| BusError::InvalidInput {
            reason: format!("missing integer argument {key:?}"),
        })
}

fn arg_i32(args: &Json, key: &str) -> Result<i32, BusError> {
    i32::try_from(arg_i64(args, key)?).map_err(|_| BusError::InvalidInput {
        reason: format!("argument {key:?} out of i32 range"),
    })
}

fn arg_bool(args: &Json, key: &str) -> Result<bool, BusError> {
    args.get(key)
        .and_then(Json::as_bool)
        .ok_or_else(|| BusError::InvalidInput {
            reason: format!("missing boolean argument {key:?}"),
        })
}

/// ARGB colour argument: refuse values that would truncate.
fn arg_color(args: &Json, key: &str) -> Result<u32, BusError> {
    let v = arg_u64(args, key)?;
    u32::try_from(v).map_err(|_| BusError::InvalidInput {
        reason: format!("argument {key:?} must be an ARGB integer 0..=4294967295"),
    })
}

fn opt_color(args: &Json, key: &str, default: u32) -> Result<u32, BusError> {
    match args.get(key) {
        None | Some(Json::Null) => Ok(default),
        Some(_) => arg_color(args, key),
    }
}

// ---------------------------------------------------------------- files

/// CrabbyFiles file actions over `crabby_core::agent`. The
/// core policy (granted roots, trash/content grants, caps) is
/// enforced inside the core agent on every call; bus grants
/// decide which verbs a caller may even attempt.
pub struct FilesApp {
    agent: Agent,
}

impl FilesApp {
    pub fn new(actor: &str, policy: AgentPolicy, trash_dir: PathBuf) -> Result<FilesApp, BusError> {
        let agent = Agent::new(actor, policy, trash_dir).map_err(|e| classify(e.to_string()))?;
        Ok(FilesApp { agent })
    }

    fn request(&self, action: &str, args: &Json) -> Result<AgentRequest, BusError> {
        let path =
            |key: &str| -> Result<PathBuf, BusError> { Ok(PathBuf::from(arg_str(args, key)?)) };
        let conflict = match opt_str(args, "conflict").unwrap_or("fail") {
            "fail" => AgentConflict::Fail,
            "skip" => AgentConflict::Skip,
            "rename" => AgentConflict::Rename,
            other => {
                return Err(BusError::InvalidInput {
                    reason: format!("unknown conflict policy {other:?} (fail|skip|rename)"),
                })
            }
        };
        Ok(match action {
            "list" => AgentRequest::List {
                path: path("path")?,
                include_hidden: opt_bool(args, "include_hidden", false),
                limit: opt_u64(args, "limit").map(|n| n as usize),
            },
            "stat" => AgentRequest::Stat {
                path: path("path")?,
            },
            "search" => AgentRequest::Search {
                root: path("root")?,
                query: arg_str(args, "query")?.to_string(),
                include_hidden: opt_bool(args, "include_hidden", false),
                limit: opt_u64(args, "limit").map(|n| n as usize),
            },
            "read_text" => AgentRequest::ReadText {
                path: path("path")?,
                max_bytes: opt_u64(args, "max_bytes").map(|n| n as usize),
            },
            "hash" => AgentRequest::Hash {
                path: path("path")?,
            },
            "usage" => AgentRequest::Usage {
                path: path("path")?,
                include_hidden: opt_bool(args, "include_hidden", false),
            },
            "copy" => AgentRequest::Copy {
                src: path("src")?,
                dest: path("dest")?,
                conflict,
            },
            "move" => AgentRequest::Move {
                src: path("src")?,
                dest: path("dest")?,
                conflict,
            },
            "rename" => AgentRequest::Rename {
                path: path("path")?,
                new_name: arg_str(args, "new_name")?.to_string(),
            },
            "create_dir" => AgentRequest::CreateDir {
                path: path("path")?,
            },
            "trash" => AgentRequest::Trash {
                path: path("path")?,
            },
            "redo" => AgentRequest::Redo,
            other => {
                return Err(BusError::UnknownAction {
                    id: format!("files.{other}"),
                })
            }
        })
    }
}

fn entry_json(e: &AgentEntry) -> Json {
    Json::obj(vec![
        ("name", Json::s(&e.name)),
        ("path", Json::s(e.path.to_string_lossy())),
        ("is_dir", Json::Bool(e.is_dir)),
        ("is_symlink", Json::Bool(e.is_symlink)),
        ("is_hidden", Json::Bool(e.is_hidden)),
        ("size", Json::Num(e.size as f64)),
        ("modified_unix", Json::Num(e.modified_unix as f64)),
        ("kind", Json::s(e.kind)),
        ("extension", Json::s(&e.extension)),
    ])
}

fn response_json(r: &AgentResponse) -> Json {
    let opt_path = |p: &Option<PathBuf>| match p {
        Some(p) => Json::s(p.to_string_lossy()),
        None => Json::Null,
    };
    match r {
        AgentResponse::Listing {
            path,
            entries,
            truncated,
        } => Json::obj(vec![
            ("path", Json::s(path.to_string_lossy())),
            (
                "entries",
                Json::Arr(entries.iter().map(entry_json).collect()),
            ),
            ("truncated", Json::Bool(*truncated)),
        ]),
        AgentResponse::Entry(e) => Json::obj(vec![("entry", entry_json(e))]),
        AgentResponse::SearchResults {
            root,
            entries,
            visited,
            truncated,
        } => Json::obj(vec![
            ("root", Json::s(root.to_string_lossy())),
            (
                "entries",
                Json::Arr(entries.iter().map(entry_json).collect()),
            ),
            ("visited", Json::Num(*visited as f64)),
            ("truncated", Json::Bool(*truncated)),
        ]),
        AgentResponse::Text {
            path,
            text,
            truncated,
        } => Json::obj(vec![
            ("path", Json::s(path.to_string_lossy())),
            ("text", Json::s(text)),
            ("truncated", Json::Bool(*truncated)),
        ]),
        AgentResponse::Hashed {
            path,
            sha256_hex,
            size,
        } => Json::obj(vec![
            ("path", Json::s(path.to_string_lossy())),
            ("sha256", Json::s(sha256_hex)),
            ("size", Json::Num(*size as f64)),
        ]),
        AgentResponse::Usage {
            path,
            files,
            dirs,
            symlinks,
            bytes,
            visited,
            skipped,
            truncated,
        } => Json::obj(vec![
            ("path", Json::s(path.to_string_lossy())),
            ("files", Json::Num(*files as f64)),
            ("dirs", Json::Num(*dirs as f64)),
            ("symlinks", Json::Num(*symlinks as f64)),
            ("bytes", Json::Num(*bytes as f64)),
            ("visited", Json::Num(*visited as f64)),
            ("skipped", Json::Num(*skipped as f64)),
            ("truncated", Json::Bool(*truncated)),
        ]),
        AgentResponse::Copied { src, dest } => Json::obj(vec![
            ("src", Json::s(src.to_string_lossy())),
            ("dest", opt_path(dest)),
        ]),
        AgentResponse::Moved { src, dest } => Json::obj(vec![
            ("src", Json::s(src.to_string_lossy())),
            ("dest", opt_path(dest)),
        ]),
        AgentResponse::Renamed { from, to } => Json::obj(vec![
            ("from", Json::s(from.to_string_lossy())),
            ("to", Json::s(to.to_string_lossy())),
        ]),
        AgentResponse::CreatedDir { path } => {
            Json::obj(vec![("path", Json::s(path.to_string_lossy()))])
        }
        AgentResponse::Trashed { original, trashed } => Json::obj(vec![
            ("original", Json::s(original.to_string_lossy())),
            ("trashed", Json::s(trashed.to_string_lossy())),
        ]),
        AgentResponse::Undone { description } | AgentResponse::Redone { description } => {
            Json::obj(vec![("description", Json::s(description))])
        }
    }
}

fn agent_error(e: AgentError) -> BusError {
    match e {
        AgentError::OutsideRoot { .. } | AgentError::PermissionDenied { .. } => {
            BusError::PermissionDenied {
                reason: e.to_string(),
            }
        }
        AgentError::NotFound { .. } => BusError::NotFound {
            reason: e.to_string(),
        },
        AgentError::Conflict { .. } => BusError::Conflict {
            reason: e.to_string(),
        },
        AgentError::InvalidInput { .. } | AgentError::LimitExceeded { .. } => {
            BusError::InvalidInput {
                reason: e.to_string(),
            }
        }
        other => BusError::Failed {
            reason: other.to_string(),
        },
    }
}

impl SemanticApp for FilesApp {
    fn app_id(&self) -> &'static str {
        "files"
    }

    fn descriptors(&self) -> Vec<ActionDescriptor> {
        let p = |extra: &[(&str, &str, bool)]| schema(extra);
        vec![
            desc(
                "files",
                "list",
                "List a directory inside a granted root",
                false,
                false,
                p(&[
                    ("path", "string", true),
                    ("include_hidden", "boolean", false),
                    ("limit", "integer", false),
                ]),
            ),
            desc(
                "files",
                "stat",
                "Metadata for one path inside a granted root",
                false,
                false,
                p(&[("path", "string", true)]),
            ),
            desc(
                "files",
                "search",
                "Recursive name search (ext:pdf, size:>1mb, !draft); content: needs its own grant",
                false,
                false,
                p(&[
                    ("root", "string", true),
                    ("query", "string", true),
                    ("include_hidden", "boolean", false),
                    ("limit", "integer", false),
                ]),
            ),
            desc(
                "files",
                "read_text",
                "Read a text file, capped by policy",
                false,
                false,
                p(&[("path", "string", true), ("max_bytes", "integer", false)]),
            ),
            desc(
                "files",
                "hash",
                "SHA-256 of one regular file inside a granted root (credential-named files denied)",
                false,
                false,
                p(&[("path", "string", true)]),
            ),
            desc(
                "files",
                "usage",
                "Recursive folder totals (files/dirs/symlinks/bytes); denied/sensitive/hidden skipped and counted",
                false,
                false,
                p(&[
                    ("path", "string", true),
                    ("include_hidden", "boolean", false),
                ]),
            ),
            desc(
                "files",
                "copy",
                "Copy a file/folder; never overwrites (conflict: fail|skip|rename)",
                true,
                true,
                p(&[
                    ("src", "string", true),
                    ("dest", "string", true),
                    ("conflict", "string", false),
                ]),
            ),
            desc(
                "files",
                "move",
                "Move a file/folder; never overwrites",
                true,
                true,
                p(&[
                    ("src", "string", true),
                    ("dest", "string", true),
                    ("conflict", "string", false),
                ]),
            ),
            desc(
                "files",
                "rename",
                "Rename in place (bare new name)",
                true,
                true,
                p(&[("path", "string", true), ("new_name", "string", true)]),
            ),
            desc(
                "files",
                "create_dir",
                "Create one directory (parent must exist)",
                true,
                true,
                p(&[("path", "string", true)]),
            ),
            desc(
                "files",
                "trash",
                "Move to agent trash (needs trash grant; undoable, never permanent delete)",
                true,
                true,
                p(&[("path", "string", true)]),
            ),
            desc(
                "files",
                "redo",
                "Redo the most recently undone files mutation (undo via bus.undo)",
                true,
                true,
                p(&[]),
            ),
        ]
    }

    fn plan(&mut self, action: &str, args: &Json) -> Result<String, BusError> {
        let request = self.request(action, args)?;
        let plan = self.agent.plan(&request).map_err(agent_error)?;
        Ok(plan.description)
    }

    fn call(
        &mut self,
        action: &str,
        args: &Json,
        _confirmed: bool,
        _now_unix: i64,
    ) -> Result<CallOutcome, BusError> {
        let request = self.request(action, args)?;
        let mutates = request.is_mutation();
        let response = self.agent.execute(request).map_err(agent_error)?;
        let result = response_json(&response);
        if !mutates {
            return Ok(CallOutcome::read(result));
        }
        // Undo token pins the core agent's top-of-stack record;
        // undo refuses if a later files mutation is on top, so
        // an undo_id can never revert the wrong operation.
        let undo = self.agent.peek_undo().map(|description| UndoToken {
            description: description.clone(),
            payload: Json::obj(vec![("expected", Json::s(description))]),
        });
        let note = if undo.is_none() {
            Some("nothing mutated (skipped); no undo recorded".into())
        } else {
            None
        };
        Ok(CallOutcome::mutated(result, undo, note))
    }

    fn undo(&mut self, token: &UndoToken, _now_unix: i64) -> Result<Json, BusError> {
        let expected = token.payload.get("expected").and_then(Json::as_str);
        if self.agent.peek_undo().as_deref() != expected {
            return Err(BusError::Conflict {
                reason: "a later files mutation is on top of the undo stack; undo it first".into(),
            });
        }
        let response = self
            .agent
            .execute(AgentRequest::Undo)
            .map_err(agent_error)?;
        Ok(response_json(&response))
    }
}

// ------------------------------------------------------------ calculator

pub struct CalculatorApp {
    api: crabby_calculator::AgentApi,
}

impl CalculatorApp {
    pub fn new(calc: crabby_calculator::Calculator) -> CalculatorApp {
        CalculatorApp {
            api: crabby_calculator::AgentApi::new(
                calc,
                crabby_calculator::AgentPermissions {
                    can_control: true,
                    ..crabby_calculator::AgentPermissions::default()
                },
            ),
        }
    }
}

impl SemanticApp for CalculatorApp {
    fn app_id(&self) -> &'static str {
        "calculator"
    }
    fn descriptors(&self) -> Vec<ActionDescriptor> {
        let catalog = self
            .api
            .actions()
            .into_iter()
            .map(|a| (a.name, a.description, a.requires_confirmation))
            .collect();
        facade_descriptors(
            "calculator",
            catalog,
            &[
                fv(
                    "evaluate",
                    false,
                    &[
                        ("expression", "string", true),
                        ("angle_mode", "string", false),
                    ],
                ),
                fv(
                    "convert",
                    false,
                    &[
                        ("category", "string", true),
                        ("value", "number", true),
                        ("from", "string", true),
                        ("to", "string", true),
                    ],
                ),
                fv("history", false, &[]),
                fv("memory", false, &[]),
                fv(
                    "convert_typed",
                    false,
                    &[("text", "string", true), ("to", "string", true)],
                ),
                fv("stats", false, &[("dataset", "string", true)]),
                fv(
                    "graph_roots",
                    false,
                    &[
                        ("expression", "string", true),
                        ("lo", "number", true),
                        ("hi", "number", true),
                    ],
                ),
                fv(
                    "graph_integrate",
                    false,
                    &[
                        ("expression", "string", true),
                        ("lo", "number", true),
                        ("hi", "number", true),
                    ],
                ),
                fv(
                    "date_diff",
                    false,
                    &[("from", "string", true), ("to", "string", true)],
                ),
                fv(
                    "programmer",
                    false,
                    &[
                        ("op", "string", true),
                        ("a", "integer", true),
                        ("b", "integer", false),
                        ("bits", "integer", false),
                    ],
                ),
                fv("clear_history", true, &[]),
                fv("set_memory", true, &[("value", "number", false)]),
            ],
            &[],
            &|_| None,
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
            "evaluate" => {
                let mode = match opt_str(args, "angle_mode").unwrap_or("deg") {
                    "deg" => crabby_calculator::AngleMode::Deg,
                    "rad" => crabby_calculator::AngleMode::Rad,
                    other => {
                        return Err(BusError::InvalidInput {
                            reason: format!("angle_mode must be deg|rad, got {other:?}"),
                        })
                    }
                };
                let v = self
                    .api
                    .evaluate(arg_str(args, "expression")?, mode, now)
                    .map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![("value", Json::Num(v))])))
            }
            "convert" => {
                let v = self
                    .api
                    .convert(
                        arg_str(args, "category")?,
                        arg_f64(args, "value")?,
                        arg_str(args, "from")?,
                        arg_str(args, "to")?,
                        now,
                    )
                    .map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![("value", Json::Num(v))])))
            }
            "history" => {
                let entries: Vec<Json> = self
                    .api
                    .history()
                    .map_err(classify)?
                    .iter()
                    .map(|h| {
                        Json::obj(vec![
                            ("expression", Json::s(&h.expression)),
                            ("result", Json::Num(h.result)),
                        ])
                    })
                    .collect();
                Ok(CallOutcome::read(Json::obj(vec![(
                    "entries",
                    Json::Arr(entries),
                )])))
            }
            "memory" => {
                let v = self.api.memory().map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![(
                    "value",
                    v.map(Json::Num).unwrap_or(Json::Null),
                )])))
            }
            "convert_typed" => {
                let v = self
                    .api
                    .convert_typed(arg_str(args, "text")?, arg_str(args, "to")?, now)
                    .map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![("value", Json::Num(v))])))
            }
            "stats" => {
                let s = self
                    .api
                    .stats(arg_str(args, "dataset")?, now)
                    .map_err(classify)?;
                let opt = |v: Option<f64>| v.map(Json::Num).unwrap_or(Json::Null);
                Ok(CallOutcome::read(Json::obj(vec![
                    ("count", Json::Num(s.count as f64)),
                    ("sum", Json::Num(s.sum)),
                    ("mean", Json::Num(s.mean)),
                    ("median", Json::Num(s.median)),
                    (
                        "modes",
                        Json::Arr(s.modes.iter().map(|m| Json::Num(*m)).collect()),
                    ),
                    ("min", Json::Num(s.min)),
                    ("max", Json::Num(s.max)),
                    ("range", Json::Num(s.range)),
                    ("variance_population", Json::Num(s.variance_population)),
                    ("variance_sample", opt(s.variance_sample)),
                    ("stdev_population", Json::Num(s.stdev_population)),
                    ("stdev_sample", opt(s.stdev_sample)),
                    ("q1", Json::Num(s.q1)),
                    ("q3", Json::Num(s.q3)),
                    ("iqr", Json::Num(s.iqr)),
                ])))
            }
            "graph_roots" => {
                let roots = self
                    .api
                    .graph_roots(
                        arg_str(args, "expression")?,
                        arg_f64(args, "lo")?,
                        arg_f64(args, "hi")?,
                        now,
                    )
                    .map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![(
                    "roots",
                    Json::Arr(roots.iter().map(|r| Json::Num(*r)).collect()),
                )])))
            }
            "graph_integrate" => {
                let v = self
                    .api
                    .graph_integrate(
                        arg_str(args, "expression")?,
                        arg_f64(args, "lo")?,
                        arg_f64(args, "hi")?,
                        now,
                    )
                    .map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![("value", Json::Num(v))])))
            }
            "date_diff" => {
                let parse = |key: &str| -> Result<crabby_calculator::analysis::Date, BusError> {
                    let text = arg_str(args, key)?;
                    let bad = || BusError::InvalidInput {
                        reason: format!("{key} must be a YYYY-MM-DD date, got {text:?}"),
                    };
                    let mut parts = text.split('-');
                    let (Some(y), Some(m), Some(d), None) =
                        (parts.next(), parts.next(), parts.next(), parts.next())
                    else {
                        return Err(bad());
                    };
                    // Strict widths so 2026-1-5 cannot alias a
                    // different stored form; Date::new validates
                    // the calendar day itself.
                    if y.len() != 4 || m.len() != 2 || d.len() != 2 {
                        return Err(bad());
                    }
                    let year: i64 = y.parse().map_err(|_| bad())?;
                    let month: u32 = m.parse().map_err(|_| bad())?;
                    let day: u32 = d.parse().map_err(|_| bad())?;
                    crabby_calculator::analysis::Date::new(year, month, day).ok_or_else(bad)
                };
                let (days, business_days, breakdown) = self
                    .api
                    .date_diff(parse("from")?, parse("to")?, now)
                    .map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![
                    ("days", Json::Num(days as f64)),
                    ("business_days", Json::Num(business_days as f64)),
                    (
                        "breakdown",
                        match breakdown {
                            Some((years, months, rest)) => Json::obj(vec![
                                ("years", Json::Num(years as f64)),
                                ("months", Json::Num(months as f64)),
                                ("days", Json::Num(rest as f64)),
                            ]),
                            None => Json::Null,
                        },
                    ),
                ])))
            }
            "programmer" => {
                let bits = opt_u64(args, "bits").unwrap_or(64);
                let bits = u32::try_from(bits).map_err(|_| BusError::InvalidInput {
                    reason: "bits must be 8, 16, 32 or 64".into(),
                })?;
                let v = self
                    .api
                    .programmer(
                        arg_str(args, "op")?,
                        arg_u64(args, "a")?,
                        opt_u64(args, "b").unwrap_or(0),
                        bits,
                        now,
                    )
                    .map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![
                    ("value", Json::Num(v as f64)),
                    // Exact for 64-bit results f64 cannot hold.
                    ("value_hex", Json::s(format!("{v:#x}"))),
                ])))
            }
            "clear_history" => {
                let snapshot: Vec<Json> = self
                    .api
                    .calc
                    .history
                    .iter()
                    .map(|h| {
                        Json::obj(vec![
                            ("expression", Json::s(&h.expression)),
                            ("result", Json::Num(h.result)),
                        ])
                    })
                    .collect();
                let n = self.api.clear_history(confirmed, now).map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("cleared", Json::Num(n as f64))]),
                    (n > 0).then(|| UndoToken {
                        description: format!("Restore {n} calculator history entries"),
                        payload: Json::obj(vec![
                            ("op", Json::s("restore_history")),
                            ("entries", Json::Arr(snapshot)),
                        ]),
                    }),
                    None,
                ))
            }
            "set_memory" => {
                let before = self.api.memory().map_err(classify)?;
                let value = match args.get("value") {
                    Some(Json::Num(n)) => Some(*n),
                    Some(Json::Null) | None => None,
                    _ => {
                        return Err(BusError::InvalidInput {
                            reason: "value must be a number or null".into(),
                        })
                    }
                };
                self.api
                    .set_memory(value, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("value", value.map(Json::Num).unwrap_or(Json::Null))]),
                    Some(UndoToken {
                        description: format!("Restore memory to {before:?}"),
                        payload: Json::obj(vec![
                            ("op", Json::s("set_memory")),
                            ("value", before.map(Json::Num).unwrap_or(Json::Null)),
                        ]),
                    }),
                    None,
                ))
            }
            other => Err(BusError::UnknownAction {
                id: format!("calculator.{other}"),
            }),
        }
    }
    fn undo(&mut self, token: &UndoToken, now: i64) -> Result<Json, BusError> {
        match token.payload.get("op").and_then(Json::as_str) {
            Some("restore_history") => {
                let entries = token
                    .payload
                    .get("entries")
                    .and_then(Json::as_arr)
                    .map(|a| a.to_vec())
                    .unwrap_or_default();
                let mut restored = 0;
                for entry in entries.iter().rev() {
                    let expression = entry
                        .get("expression")
                        .and_then(Json::as_str)
                        .unwrap_or("")
                        .to_string();
                    if !self
                        .api
                        .calc
                        .history
                        .iter()
                        .any(|h| h.expression == expression)
                    {
                        self.api.calc.history.insert(
                            0,
                            crabby_calculator::HistoryEntry {
                                expression,
                                result: entry.get("result").and_then(Json::as_f64).unwrap_or(0.0),
                            },
                        );
                        restored += 1;
                    }
                }
                Ok(Json::obj(vec![("restored", Json::Num(restored as f64))]))
            }
            _ => {
                let value = token.payload.get("value").and_then(Json::as_f64);
                self.api.set_memory(value, true, now).map_err(classify)?;
                Ok(Json::obj(vec![(
                    "value",
                    value.map(Json::Num).unwrap_or(Json::Null),
                )]))
            }
        }
    }
}

// ----------------------------------------------------------------- clock

pub struct ClockApp {
    api: crabby_clock::AgentApi,
    store: Option<PathBuf>,
}

impl ClockApp {
    pub fn new(
        alarms: Vec<crabby_clock::Alarm>,
        timers: Vec<crabby_clock::CountdownTimer>,
        offset_min: i32,
    ) -> ClockApp {
        ClockApp {
            store: None,
            api: crabby_clock::AgentApi::new(
                alarms,
                timers,
                offset_min,
                crabby_clock::AgentPermissions {
                    can_read: true,
                    can_control: true,
                    require_confirmation: true,
                },
            ),
        }
    }
}

impl ClockApp {
    /// Live hosting: persist alarms to `path` after every
    /// mutation/undo (same file format as Crabby Clock's
    /// `--store` / `CRABBY_CLOCK_STORE`).
    pub fn with_store(mut self, path: PathBuf) -> ClockApp {
        self.store = Some(path);
        self
    }

    /// Host-owned persisted stopwatch (the facade field added
    /// in the Clock whole-app run): assign it instead of the
    /// fresh session stopwatch `new` creates.
    pub fn with_stopwatch(mut self, stopwatch: crabby_clock::Stopwatch) -> ClockApp {
        self.api.stopwatch = stopwatch;
        self
    }

    /// Host-owned persisted focus session, same rationale as
    /// [`ClockApp::with_stopwatch`].
    pub fn with_focus(mut self, focus: crabby_clock::FocusSession) -> ClockApp {
        self.api.focus = focus;
        self
    }
}

fn alarm_json(a: &crabby_clock::Alarm) -> Json {
    Json::obj(vec![
        ("id", Json::Num(a.id as f64)),
        ("label", Json::s(&a.label)),
        ("hour", Json::Num(a.hour as f64)),
        ("minute", Json::Num(a.minute as f64)),
        (
            "days",
            Json::Arr(a.days.iter().map(|d| Json::Bool(*d)).collect()),
        ),
        ("enabled", Json::Bool(a.enabled)),
        (
            "snooze_until_unix",
            a.snooze_until_unix
                .map(|v| Json::Num(v as f64))
                .unwrap_or(Json::Null),
        ),
    ])
}

fn timer_state_label(state: crabby_clock::TimerState) -> &'static str {
    match state {
        crabby_clock::TimerState::Idle => "idle",
        crabby_clock::TimerState::Running => "running",
        crabby_clock::TimerState::Paused => "paused",
        crabby_clock::TimerState::Finished => "finished",
    }
}

fn timer_json(t: &crabby_clock::CountdownTimer, now: i64) -> Json {
    Json::obj(vec![
        ("id", Json::Num(t.id as f64)),
        ("label", Json::s(&t.label)),
        ("duration_ms", Json::Num(t.duration_ms as f64)),
        ("state", Json::s(timer_state_label(t.state))),
        (
            "remaining_ms",
            Json::Num(t.remaining_ms(now.saturating_mul(1000)) as f64),
        ),
        ("cycles_total", Json::Num(t.cycles_total as f64)),
        ("cycles_done", Json::Num(t.cycles_done as f64)),
    ])
}

fn focus_json(f: &crabby_clock::FocusSession, now: i64, offset_min: i32) -> Json {
    let local_day = (now + offset_min as i64 * 60).div_euclid(86_400);
    let (completed_today, focused_ms_today) = f.today_totals(local_day);
    Json::obj(vec![
        ("phase", Json::s(f.phase.key())),
        ("state", Json::s(timer_state_label(f.state))),
        (
            "remaining_ms",
            Json::Num(f.remaining_ms(now.saturating_mul(1000)) as f64),
        ),
        ("focus_minutes", Json::Num(f.focus_minutes as f64)),
        (
            "short_break_minutes",
            Json::Num(f.short_break_minutes as f64),
        ),
        ("long_break_minutes", Json::Num(f.long_break_minutes as f64)),
        ("cycles_before_long", Json::Num(f.cycles_before_long as f64)),
        ("completed_in_set", Json::Num(f.completed_in_set as f64)),
        ("completed_total", Json::Num(f.completed_total as f64)),
        ("focused_ms_total", Json::Num(f.focused_ms_total as f64)),
        ("completed_today", Json::Num(completed_today as f64)),
        ("focused_ms_today", Json::Num(focused_ms_today as f64)),
    ])
}

fn stopwatch_json(sw: &crabby_clock::Stopwatch, now: i64) -> Json {
    Json::obj(vec![
        ("running", Json::Bool(sw.is_running())),
        (
            "elapsed_ms",
            Json::Num(sw.elapsed_ms(now.saturating_mul(1000)) as f64),
        ),
        (
            "laps",
            Json::Arr(
                sw.laps
                    .iter()
                    .map(|lap| {
                        Json::obj(vec![
                            ("index", Json::Num(lap.index as f64)),
                            ("lap_ms", Json::Num(lap.lap_ms as f64)),
                            ("total_ms", Json::Num(lap.total_ms as f64)),
                        ])
                    })
                    .collect(),
            ),
        ),
    ])
}

/// Parse the optional `days[7]` (Sun..Sat) argument shared by
/// add/update alarm. `None` when absent.
fn arg_days(args: &Json) -> Result<Option<[bool; 7]>, BusError> {
    match args.get("days") {
        None | Some(Json::Null) => Ok(None),
        Some(v) => {
            let arr = v.as_arr().ok_or_else(|| BusError::InvalidInput {
                reason: "days must be an array of 7 booleans (Sun..Sat)".into(),
            })?;
            if arr.len() != 7 {
                return Err(BusError::InvalidInput {
                    reason: "days must have 7 entries (Sun..Sat)".into(),
                });
            }
            let mut days = [false; 7];
            for (i, d) in arr.iter().enumerate() {
                days[i] = d.as_bool().ok_or_else(|| BusError::InvalidInput {
                    reason: "days entries must be booleans".into(),
                })?;
            }
            Ok(Some(days))
        }
    }
}

impl SemanticApp for ClockApp {
    fn app_id(&self) -> &'static str {
        "clock"
    }
    fn descriptors(&self) -> Vec<ActionDescriptor> {
        let catalog = self
            .api
            .actions()
            .into_iter()
            .map(|a| (a.name, a.description, a.requires_confirmation))
            .collect();
        facade_descriptors(
            "clock",
            catalog,
            &[
                fv("list_alarms", false, &[]),
                fv("list_timers", false, &[]),
                fv("next_alarm", false, &[]),
                fv("world_clock", false, &[]),
                fv("focus_state", false, &[]),
                fv("stopwatch_state", false, &[]),
                fv("next_timer", false, &[]),
                fv("search_world_cities", false, &[("query", "string", true)]),
                fv("city_detail", false, &[("name", "string", true)]),
                fv(
                    "add_alarm",
                    true,
                    &[
                        ("label", "string", true),
                        ("hour", "integer", true),
                        ("minute", "integer", true),
                        ("days", "array", false),
                    ],
                ),
                fv(
                    "update_alarm",
                    true,
                    &[
                        ("id", "integer", true),
                        ("label", "string", true),
                        ("hour", "integer", true),
                        ("minute", "integer", true),
                        ("days", "array", false),
                    ],
                ),
                fv(
                    "set_alarm_enabled",
                    true,
                    &[("id", "integer", true), ("enabled", "boolean", true)],
                ),
                fv(
                    "snooze_alarm",
                    true,
                    &[("id", "integer", true), ("minutes", "integer", true)],
                ),
                fv("delete_alarm", true, &[("id", "integer", true)]),
                fv(
                    "add_timer",
                    true,
                    &[("label", "string", true), ("duration_ms", "integer", true)],
                ),
                fv("start_timer", true, &[("id", "integer", true)]),
                fv("pause_timer", true, &[("id", "integer", true)]),
                fv("reset_timer", true, &[("id", "integer", true)]),
                fv("delete_timer", true, &[("id", "integer", true)]),
                fv(
                    "extend_timer",
                    true,
                    &[("id", "integer", true), ("extra_ms", "integer", true)],
                ),
                fv(
                    "set_timer_cycles",
                    true,
                    &[("id", "integer", true), ("cycles", "integer", true)],
                ),
                fv("start_focus", true, &[]),
                fv("pause_focus", true, &[]),
                fv("reset_focus", true, &[]),
                fv("skip_focus", true, &[]),
                fv(
                    "configure_focus",
                    true,
                    &[
                        ("focus_minutes", "integer", true),
                        ("short_break_minutes", "integer", true),
                        ("long_break_minutes", "integer", true),
                        ("cycles", "integer", true),
                    ],
                ),
                fv("start_stopwatch", true, &[]),
                fv("pause_stopwatch", true, &[]),
                fv("lap_stopwatch", true, &[]),
                fv("reset_stopwatch", true, &[]),
            ],
            &[],
            // Honest host-state note: the live store persists
            // alarms only; timers/focus/stopwatch are adapter
            // session state unless the host assigns its own
            // persisted focus/stopwatch (with_focus/with_stopwatch).
            &|name| match name {
                "list_timers" | "next_timer" | "focus_state" | "stopwatch_state" | "add_timer"
                | "start_timer" | "pause_timer" | "reset_timer" | "delete_timer"
                | "extend_timer" | "set_timer_cycles" | "start_focus" | "pause_focus"
                | "reset_focus" | "skip_focus" | "configure_focus" | "start_stopwatch"
                | "pause_stopwatch" | "lap_stopwatch" | "reset_stopwatch" => {
                    Some("(adapter session state; the live store persists alarms only)")
                }
                _ => None,
            },
        )
    }
    fn call(
        &mut self,
        action: &str,
        args: &Json,
        confirmed: bool,
        now: i64,
    ) -> Result<CallOutcome, BusError> {
        // Undo token for a simple inverse facade verb.
        let inverse = |op: &str, description: String| {
            Some(UndoToken {
                description,
                payload: Json::obj(vec![("op", Json::s(op))]),
            })
        };
        let inverse_id = |op: &str, id: u64, description: String| {
            Some(UndoToken {
                description,
                payload: Json::obj(vec![("op", Json::s(op)), ("id", Json::Num(id as f64))]),
            })
        };
        match action {
            "list_alarms" => {
                let alarms: Vec<Json> = self
                    .api
                    .list_alarms()
                    .map_err(classify)?
                    .iter()
                    .map(alarm_json)
                    .collect();
                Ok(CallOutcome::read(Json::obj(vec![(
                    "alarms",
                    Json::Arr(alarms),
                )])))
            }
            "list_timers" => {
                let timers: Vec<Json> = self
                    .api
                    .list_timers()
                    .map_err(classify)?
                    .iter()
                    .map(|t| timer_json(t, now))
                    .collect();
                Ok(CallOutcome::read(Json::obj(vec![(
                    "timers",
                    Json::Arr(timers),
                )])))
            }
            "next_alarm" => {
                let next = self.api.next_alarm(now).map_err(classify)?;
                Ok(CallOutcome::read(match next {
                    Some((id, at)) => Json::obj(vec![
                        ("id", Json::Num(id as f64)),
                        ("at_unix", Json::Num(at as f64)),
                    ]),
                    None => Json::obj(vec![("id", Json::Null), ("at_unix", Json::Null)]),
                }))
            }
            "world_clock" => {
                let cities: Vec<Json> = self
                    .api
                    .world_clock(now)
                    .map_err(classify)?
                    .into_iter()
                    .map(|(name, offset_min, is_dst)| {
                        Json::obj(vec![
                            ("name", Json::s(name)),
                            ("offset_min", Json::Num(offset_min as f64)),
                            ("is_dst", Json::Bool(is_dst)),
                        ])
                    })
                    .collect();
                Ok(CallOutcome::read(Json::obj(vec![(
                    "cities",
                    Json::Arr(cities),
                )])))
            }
            "focus_state" => {
                let focus = self.api.focus_state().map_err(classify)?;
                Ok(CallOutcome::read(focus_json(
                    focus,
                    now,
                    self.api.offset_min,
                )))
            }
            "stopwatch_state" => {
                let sw = self.api.stopwatch_state().map_err(classify)?;
                Ok(CallOutcome::read(stopwatch_json(sw, now)))
            }
            "next_timer" => {
                let next = self.api.next_timer(now).map_err(classify)?;
                Ok(CallOutcome::read(match next {
                    Some((id, ends_at)) => Json::obj(vec![
                        ("id", Json::Num(id as f64)),
                        ("ends_at_unix", Json::Num(ends_at as f64)),
                    ]),
                    None => Json::obj(vec![("id", Json::Null), ("ends_at_unix", Json::Null)]),
                }))
            }
            "search_world_cities" => {
                let cities: Vec<Json> = self
                    .api
                    .search_world_cities(arg_str(args, "query")?, now)
                    .map_err(classify)?
                    .into_iter()
                    .map(|(name, country, offset_min, is_dst)| {
                        Json::obj(vec![
                            ("name", Json::s(name)),
                            ("country", Json::s(country)),
                            ("offset_min", Json::Num(offset_min as f64)),
                            ("is_dst", Json::Bool(is_dst)),
                        ])
                    })
                    .collect();
                Ok(CallOutcome::read(Json::obj(vec![(
                    "cities",
                    Json::Arr(cities),
                )])))
            }
            "city_detail" => {
                let detail = self
                    .api
                    .city_detail(arg_str(args, "name")?, now)
                    .map_err(classify)?;
                Ok(CallOutcome::read(match detail {
                    Some(d) => Json::obj(vec![
                        ("found", Json::Bool(true)),
                        ("name", Json::s(d.name)),
                        ("country", Json::s(d.country)),
                        ("offset_min", Json::Num(d.offset_min as f64)),
                        ("is_dst", Json::Bool(d.is_dst)),
                        ("local_hour", Json::Num(d.local_hour as f64)),
                        ("local_minute", Json::Num(d.local_minute as f64)),
                        (
                            "next_transition",
                            match d.next_transition {
                                Some((at, to_dst)) => Json::obj(vec![
                                    ("at_unix", Json::Num(at as f64)),
                                    ("to_dst", Json::Bool(to_dst)),
                                ]),
                                None => Json::Null,
                            },
                        ),
                        (
                            "sunrise_min",
                            d.sunrise_min.map(Json::Num).unwrap_or(Json::Null),
                        ),
                        (
                            "sunset_min",
                            d.sunset_min.map(Json::Num).unwrap_or(Json::Null),
                        ),
                    ]),
                    None => Json::obj(vec![("found", Json::Bool(false))]),
                }))
            }
            "add_alarm" => {
                let days = arg_days(args)?.unwrap_or([false; 7]);
                let id = self
                    .api
                    .add_alarm(
                        arg_str(args, "label")?,
                        arg_u64(args, "hour")? as u32,
                        arg_u64(args, "minute")? as u32,
                        days,
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("id", Json::Num(id as f64))]),
                    inverse_id("delete_alarm", id, format!("Delete alarm {id}")),
                    None,
                ))
            }
            "update_alarm" => {
                let id = arg_u64(args, "id")?;
                let before = self.api.alarms.iter().find(|a| a.id == id).map(alarm_json);
                // Absent days keeps the alarm's current repeat
                // days (the facade takes the full set).
                let days = match arg_days(args)? {
                    Some(days) => days,
                    None => self
                        .api
                        .alarms
                        .iter()
                        .find(|a| a.id == id)
                        .map(|a| a.days)
                        .unwrap_or([false; 7]),
                };
                self.api
                    .update_alarm(
                        id,
                        arg_str(args, "label")?,
                        arg_u64(args, "hour")? as u32,
                        arg_u64(args, "minute")? as u32,
                        days,
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("id", Json::Num(id as f64))]),
                    before.map(|snap| UndoToken {
                        description: format!("Restore alarm {id} label/time/days"),
                        payload: Json::obj(vec![
                            ("op", Json::s("restore_alarm_fields")),
                            ("alarm", snap),
                        ]),
                    }),
                    None,
                ))
            }
            "set_alarm_enabled" => {
                let id = arg_u64(args, "id")?;
                let enabled = arg_bool(args, "enabled")?;
                let before = self
                    .api
                    .alarms
                    .iter()
                    .find(|a| a.id == id)
                    .map(|a| a.enabled);
                self.api
                    .set_alarm_enabled(id, enabled, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![
                        ("id", Json::Num(id as f64)),
                        ("enabled", Json::Bool(enabled)),
                    ]),
                    before.map(|b| UndoToken {
                        description: format!("Set alarm {id} enabled={b}"),
                        payload: Json::obj(vec![
                            ("op", Json::s("set_alarm_enabled")),
                            ("id", Json::Num(id as f64)),
                            ("enabled", Json::Bool(b)),
                        ]),
                    }),
                    None,
                ))
            }
            "snooze_alarm" => {
                let id = arg_u64(args, "id")?;
                let minutes = arg_i64(args, "minutes")?;
                let before = self
                    .api
                    .alarms
                    .iter()
                    .find(|a| a.id == id)
                    .map(|a| a.snooze_until_unix);
                self.api
                    .snooze_alarm(id, minutes, confirmed, now)
                    .map_err(classify)?;
                let until = self
                    .api
                    .alarms
                    .iter()
                    .find(|a| a.id == id)
                    .and_then(|a| a.snooze_until_unix);
                // Undo can clear a snooze this call set, but
                // cannot restore a previous snooze instant
                // exactly (the facade takes relative minutes).
                let (undo, note) = match before {
                    Some(None) => (
                        inverse_id("clear_snooze", id, format!("Clear snooze on alarm {id}")),
                        None,
                    ),
                    _ => (
                        None,
                        Some(
                            "previous snooze instant is not restorable via the facade".to_string(),
                        ),
                    ),
                };
                Ok(CallOutcome::mutated(
                    Json::obj(vec![
                        ("id", Json::Num(id as f64)),
                        (
                            "snooze_until_unix",
                            until.map(|v| Json::Num(v as f64)).unwrap_or(Json::Null),
                        ),
                    ]),
                    undo,
                    note,
                ))
            }
            "delete_alarm" => {
                let id = arg_u64(args, "id")?;
                let snapshot = self.api.alarms.iter().find(|a| a.id == id).map(alarm_json);
                let had_snooze = self
                    .api
                    .alarms
                    .iter()
                    .find(|a| a.id == id)
                    .is_some_and(|a| a.snooze_until_unix.is_some());
                self.api
                    .delete_alarm(id, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("deleted", Json::Num(id as f64))]),
                    snapshot.map(|snap| UndoToken {
                        description: format!("Recreate alarm {id} (new id)"),
                        payload: Json::obj(vec![
                            ("op", Json::s("recreate_alarm")),
                            ("alarm", snap),
                        ]),
                    }),
                    had_snooze.then(|| "undo recreates the alarm without its snooze".to_string()),
                ))
            }
            "add_timer" => {
                let id = self
                    .api
                    .add_timer(
                        arg_str(args, "label")?,
                        arg_i64(args, "duration_ms")?,
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("id", Json::Num(id as f64))]),
                    inverse_id("delete_timer", id, format!("Delete timer {id}")),
                    None,
                ))
            }
            "start_timer" | "pause_timer" | "reset_timer" => {
                let id = arg_u64(args, "id")?;
                let (undo, note) = match action {
                    "start_timer" => (
                        inverse_id("pause_timer", id, format!("Pause timer {id}")),
                        None,
                    ),
                    "pause_timer" => (
                        inverse_id("start_timer", id, format!("Resume timer {id}")),
                        None,
                    ),
                    _ => (
                        None,
                        Some("reset is not undoable; start the timer to run it again".into()),
                    ),
                };
                match action {
                    "start_timer" => self.api.start_timer(id, confirmed, now),
                    "pause_timer" => self.api.pause_timer(id, confirmed, now),
                    _ => self.api.reset_timer(id, confirmed, now),
                }
                .map_err(classify)?;
                let timer = self.api.timers.iter().find(|t| t.id == id);
                Ok(CallOutcome::mutated(
                    timer.map(|t| timer_json(t, now)).unwrap_or(Json::Null),
                    undo,
                    note,
                ))
            }
            "delete_timer" => {
                let id = arg_u64(args, "id")?;
                let snapshot = self
                    .api
                    .timers
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| timer_json(t, now));
                self.api
                    .delete_timer(id, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("deleted", Json::Num(id as f64))]),
                    snapshot.map(|snap| UndoToken {
                        description: format!("Recreate timer {id} (new id, idle)"),
                        payload: Json::obj(vec![
                            ("op", Json::s("recreate_timer")),
                            ("timer", snap),
                        ]),
                    }),
                    Some("undo recreates the timer idle; run state is not restored".into()),
                ))
            }
            "extend_timer" => {
                let id = arg_u64(args, "id")?;
                let remaining = self
                    .api
                    .extend_timer(id, arg_i64(args, "extra_ms")?, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![
                        ("id", Json::Num(id as f64)),
                        ("remaining_ms", Json::Num(remaining as f64)),
                    ]),
                    None,
                    Some("extension is not directly undoable; reset the timer instead".into()),
                ))
            }
            "set_timer_cycles" => {
                let id = arg_u64(args, "id")?;
                let cycles = arg_u64(args, "cycles")?;
                let before = self
                    .api
                    .timers
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.cycles_total);
                self.api
                    .set_timer_cycles(
                        id,
                        u32::try_from(cycles).map_err(|_| BusError::InvalidInput {
                            reason: "cycles must be 1..=999".into(),
                        })?,
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![
                        ("id", Json::Num(id as f64)),
                        ("cycles", Json::Num(cycles as f64)),
                    ]),
                    before.map(|b| UndoToken {
                        description: format!("Set timer {id} cycles back to {b}"),
                        payload: Json::obj(vec![
                            ("op", Json::s("set_timer_cycles")),
                            ("id", Json::Num(id as f64)),
                            ("cycles", Json::Num(b as f64)),
                        ]),
                    }),
                    None,
                ))
            }
            "start_focus" | "pause_focus" | "reset_focus" | "skip_focus" => {
                let (undo, note) = match action {
                    "start_focus" => (inverse("pause_focus", "Pause focus".into()), None),
                    "pause_focus" => (inverse("start_focus", "Resume focus".into()), None),
                    "reset_focus" => (
                        None,
                        Some("reset is not undoable (lifetime totals are kept)".into()),
                    ),
                    _ => (None, Some("skip is not undoable".into())),
                };
                match action {
                    "start_focus" => self.api.start_focus(confirmed, now),
                    "pause_focus" => self.api.pause_focus(confirmed, now),
                    "reset_focus" => self.api.reset_focus(confirmed, now),
                    _ => self.api.skip_focus(confirmed, now),
                }
                .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    focus_json(&self.api.focus, now, self.api.offset_min),
                    undo,
                    note,
                ))
            }
            "configure_focus" => {
                let before = (
                    self.api.focus.focus_minutes,
                    self.api.focus.short_break_minutes,
                    self.api.focus.long_break_minutes,
                    self.api.focus.cycles_before_long,
                );
                self.api
                    .configure_focus(
                        arg_i64(args, "focus_minutes")?,
                        arg_i64(args, "short_break_minutes")?,
                        arg_i64(args, "long_break_minutes")?,
                        u32::try_from(arg_u64(args, "cycles")?).map_err(|_| {
                            BusError::InvalidInput {
                                reason: "cycles must be 1..=12".into(),
                            }
                        })?,
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    focus_json(&self.api.focus, now, self.api.offset_min),
                    Some(UndoToken {
                        description: "Restore previous focus configuration".into(),
                        payload: Json::obj(vec![
                            ("op", Json::s("configure_focus")),
                            ("focus_minutes", Json::Num(before.0 as f64)),
                            ("short_break_minutes", Json::Num(before.1 as f64)),
                            ("long_break_minutes", Json::Num(before.2 as f64)),
                            ("cycles", Json::Num(before.3 as f64)),
                        ]),
                    }),
                    None,
                ))
            }
            "start_stopwatch" | "pause_stopwatch" | "lap_stopwatch" | "reset_stopwatch" => {
                let (undo, note) = match action {
                    "start_stopwatch" => {
                        (inverse("pause_stopwatch", "Pause stopwatch".into()), None)
                    }
                    "pause_stopwatch" => {
                        (inverse("start_stopwatch", "Resume stopwatch".into()), None)
                    }
                    "lap_stopwatch" => (
                        None,
                        Some("laps are cleared only by reset_stopwatch".into()),
                    ),
                    _ => (None, Some("reset is not undoable".into())),
                };
                let lap = match action {
                    "start_stopwatch" => self.api.start_stopwatch(confirmed, now).map(|_| None),
                    "pause_stopwatch" => self.api.pause_stopwatch(confirmed, now).map(|_| None),
                    "lap_stopwatch" => self.api.lap_stopwatch(confirmed, now).map(Some),
                    _ => self.api.reset_stopwatch(confirmed, now).map(|_| None),
                }
                .map_err(classify)?;
                let mut result = stopwatch_json(&self.api.stopwatch, now);
                if let (Some(index), Json::Obj(map)) = (lap, &mut result) {
                    map.insert("lap_index".into(), Json::Num(index as f64));
                }
                Ok(CallOutcome::mutated(result, undo, note))
            }
            other => Err(BusError::UnknownAction {
                id: format!("clock.{other}"),
            }),
        }
    }
    fn persist(&mut self) -> Result<(), String> {
        match &self.store {
            None => Ok(()),
            Some(path) => {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent)
                            .map_err(|e| format!("create {}: {e}", parent.display()))?;
                    }
                }
                crabby_clock::save_alarms(&self.api.alarms, path)
            }
        }
    }
    fn undo(&mut self, token: &UndoToken, now: i64) -> Result<Json, BusError> {
        // Every inverse goes back through the facade (gate +
        // audit), never direct field edits — except recreating
        // a timer, which is add_timer + set_timer_cycles.
        match token.payload.get("op").and_then(Json::as_str) {
            Some("delete_timer") => {
                let id = arg_u64(&token.payload, "id")?;
                self.api.delete_timer(id, true, now).map_err(classify)?;
                Ok(Json::obj(vec![("deleted", Json::Num(id as f64))]))
            }
            Some("recreate_timer") => {
                let snap = token.payload.get("timer").cloned().unwrap_or(Json::Null);
                let id = self
                    .api
                    .add_timer(
                        snap.get("label").and_then(Json::as_str).unwrap_or("Timer"),
                        snap.get("duration_ms").and_then(Json::as_i64).unwrap_or(0),
                        true,
                        now,
                    )
                    .map_err(classify)?;
                let cycles = snap.get("cycles_total").and_then(Json::as_u64).unwrap_or(1);
                if cycles > 1 {
                    self.api
                        .set_timer_cycles(id, cycles as u32, true, now)
                        .map_err(classify)?;
                }
                Ok(Json::obj(vec![("id", Json::Num(id as f64))]))
            }
            Some("start_timer") => {
                let id = arg_u64(&token.payload, "id")?;
                self.api.start_timer(id, true, now).map_err(classify)?;
                Ok(Json::obj(vec![("id", Json::Num(id as f64))]))
            }
            Some("pause_timer") => {
                let id = arg_u64(&token.payload, "id")?;
                self.api.pause_timer(id, true, now).map_err(classify)?;
                Ok(Json::obj(vec![("id", Json::Num(id as f64))]))
            }
            Some("set_timer_cycles") => {
                let id = arg_u64(&token.payload, "id")?;
                let cycles = arg_u64(&token.payload, "cycles")? as u32;
                self.api
                    .set_timer_cycles(id, cycles, true, now)
                    .map_err(classify)?;
                Ok(Json::obj(vec![
                    ("id", Json::Num(id as f64)),
                    ("cycles", Json::Num(cycles as f64)),
                ]))
            }
            Some("delete_alarm") => {
                let id = arg_u64(&token.payload, "id")?;
                self.api.delete_alarm(id, true, now).map_err(classify)?;
                Ok(Json::obj(vec![("deleted", Json::Num(id as f64))]))
            }
            Some("set_alarm_enabled") => {
                let id = arg_u64(&token.payload, "id")?;
                let enabled = opt_bool(&token.payload, "enabled", true);
                self.api
                    .set_alarm_enabled(id, enabled, true, now)
                    .map_err(classify)?;
                Ok(Json::obj(vec![
                    ("id", Json::Num(id as f64)),
                    ("enabled", Json::Bool(enabled)),
                ]))
            }
            Some("clear_snooze") => {
                let id = arg_u64(&token.payload, "id")?;
                self.api.snooze_alarm(id, 0, true, now).map_err(classify)?;
                Ok(Json::obj(vec![("id", Json::Num(id as f64))]))
            }
            Some("restore_alarm_fields") => {
                let snap = token.payload.get("alarm").cloned().unwrap_or(Json::Null);
                let id = snap.get("id").and_then(Json::as_u64).unwrap_or(0);
                let days = arg_days(&snap)?.unwrap_or([false; 7]);
                self.api
                    .update_alarm(
                        id,
                        snap.get("label").and_then(Json::as_str).unwrap_or("Alarm"),
                        snap.get("hour").and_then(Json::as_u64).unwrap_or(0) as u32,
                        snap.get("minute").and_then(Json::as_u64).unwrap_or(0) as u32,
                        days,
                        true,
                        now,
                    )
                    .map_err(classify)?;
                Ok(Json::obj(vec![("id", Json::Num(id as f64))]))
            }
            Some("recreate_alarm") => {
                let snap = token.payload.get("alarm").cloned().unwrap_or(Json::Null);
                let days = arg_days(&snap)?.unwrap_or([false; 7]);
                let id = self
                    .api
                    .add_alarm(
                        snap.get("label").and_then(Json::as_str).unwrap_or("Alarm"),
                        snap.get("hour").and_then(Json::as_u64).unwrap_or(0) as u32,
                        snap.get("minute").and_then(Json::as_u64).unwrap_or(0) as u32,
                        days,
                        true,
                        now,
                    )
                    .map_err(classify)?;
                if !opt_bool(&snap, "enabled", true) {
                    self.api
                        .set_alarm_enabled(id, false, true, now)
                        .map_err(classify)?;
                }
                Ok(Json::obj(vec![("id", Json::Num(id as f64))]))
            }
            Some("start_focus") => {
                self.api.start_focus(true, now).map_err(classify)?;
                Ok(focus_json(&self.api.focus, now, self.api.offset_min))
            }
            Some("pause_focus") => {
                self.api.pause_focus(true, now).map_err(classify)?;
                Ok(focus_json(&self.api.focus, now, self.api.offset_min))
            }
            Some("configure_focus") => {
                self.api
                    .configure_focus(
                        arg_i64(&token.payload, "focus_minutes")?,
                        arg_i64(&token.payload, "short_break_minutes")?,
                        arg_i64(&token.payload, "long_break_minutes")?,
                        arg_u64(&token.payload, "cycles")? as u32,
                        true,
                        now,
                    )
                    .map_err(classify)?;
                Ok(focus_json(&self.api.focus, now, self.api.offset_min))
            }
            Some("start_stopwatch") => {
                self.api.start_stopwatch(true, now).map_err(classify)?;
                Ok(stopwatch_json(&self.api.stopwatch, now))
            }
            Some("pause_stopwatch") => {
                self.api.pause_stopwatch(true, now).map_err(classify)?;
                Ok(stopwatch_json(&self.api.stopwatch, now))
            }
            _ => Err(BusError::Failed {
                reason: "unknown clock undo token".into(),
            }),
        }
    }
}

// ------------------------------------------------------------- clipboard

pub struct ClipboardApp {
    api: crabby_clipboard::AgentApi,
    store: Option<PathBuf>,
    /// History shared with `image_viewer.copy_to_clipboard`;
    /// synced in before and out after every call/undo so both
    /// adapters always see the same entries.
    shared: Option<crate::ttev::SharedClipboardHistory>,
}

impl ClipboardApp {
    /// Sensitive reads are off unless `can_read_sensitive` is
    /// explicitly enabled by the host.
    pub fn new(history: crabby_clipboard::History, can_read_sensitive: bool) -> ClipboardApp {
        ClipboardApp {
            store: None,
            shared: None,
            api: crabby_clipboard::AgentApi::new(
                history,
                crabby_clipboard::AgentPermissions {
                    can_read: true,
                    can_read_sensitive,
                    can_control: true,
                    require_confirmation: true,
                },
            ),
        }
    }
}

impl ClipboardApp {
    /// Live hosting: persist history to `path` after every
    /// mutation/undo (same format as Crabby Clipboard's
    /// `--store`; sensitive entries are withheld by the
    /// serializer, exactly as in the GUI app).
    pub fn with_store(mut self, path: PathBuf) -> ClipboardApp {
        self.store = Some(path);
        self
    }

    /// Share the history with the image viewer's
    /// `copy_to_clipboard` (see `ttev::SharedClipboardHistory`).
    /// The shared history wins at wiring time.
    pub fn with_shared(mut self, shared: crate::ttev::SharedClipboardHistory) -> ClipboardApp {
        if let Ok(history) = shared.lock() {
            self.api.history = history.clone();
        }
        self.shared = Some(shared);
        self
    }

    fn sync_in(&mut self) {
        if let Some(shared) = &self.shared {
            if let Ok(history) = shared.lock() {
                self.api.history = history.clone();
            }
        }
    }

    fn sync_out(&mut self) {
        if let Some(shared) = &self.shared {
            if let Ok(mut history) = shared.lock() {
                *history = self.api.history.clone();
            }
        }
    }
}

fn entry_view_json(v: &crabby_clipboard::EntryView) -> Json {
    Json::obj(vec![
        ("id", Json::Num(v.id as f64)),
        ("kind", Json::s(&v.kind)),
        ("pinned", Json::Bool(v.pinned)),
        ("sensitive", Json::Bool(v.sensitive)),
        ("created_unix", Json::Num(v.created_unix as f64)),
        ("text", Json::s(&v.text)),
    ])
}

impl SemanticApp for ClipboardApp {
    fn app_id(&self) -> &'static str {
        "clipboard"
    }
    fn descriptors(&self) -> Vec<ActionDescriptor> {
        let catalog = self
            .api
            .actions()
            .into_iter()
            .map(|a| (a.name, a.description, a.requires_confirmation))
            .collect();
        facade_descriptors(
            "clipboard",
            catalog,
            &[
                fv("list", false, &[("query", "string", false)]),
                fv("get", false, &[("id", "integer", true)]),
                fv("add", true, &[("text", "string", true)]),
                fv("delete", true, &[("id", "integer", true)]),
                fv("clear_unpinned", true, &[]),
            ],
            // Clipboard contents are personal data: listing /
            // reading them must not be a `readonly` capability.
            &["list", "get"],
            &|_| None,
        )
    }
    fn call(
        &mut self,
        action: &str,
        args: &Json,
        confirmed: bool,
        now: i64,
    ) -> Result<CallOutcome, BusError> {
        self.sync_in();
        let result = self.call_inner(action, args, confirmed, now);
        self.sync_out();
        result
    }
    fn persist(&mut self) -> Result<(), String> {
        self.sync_in();
        match &self.store {
            None => Ok(()),
            Some(path) => {
                if let Some(parent) = path.parent() {
                    if !parent.as_os_str().is_empty() {
                        std::fs::create_dir_all(parent)
                            .map_err(|e| format!("create {}: {e}", parent.display()))?;
                    }
                }
                crabby_clipboard::save_history(&self.api.history, path).map(|_| ())
            }
        }
    }
    fn undo(&mut self, token: &UndoToken, now: i64) -> Result<Json, BusError> {
        self.sync_in();
        let result = self.undo_inner(token, now);
        self.sync_out();
        result
    }
}

impl ClipboardApp {
    fn call_inner(
        &mut self,
        action: &str,
        args: &Json,
        confirmed: bool,
        now: i64,
    ) -> Result<CallOutcome, BusError> {
        match action {
            "list" => {
                let views = self
                    .api
                    .list(opt_str(args, "query").unwrap_or(""))
                    .map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![(
                    "entries",
                    Json::Arr(views.iter().map(entry_view_json).collect()),
                )])))
            }
            "get" => {
                let view = self.api.get(arg_u64(args, "id")?, now).map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![(
                    "entry",
                    entry_view_json(&view),
                )])))
            }
            "add" => {
                let id = self
                    .api
                    .add(arg_str(args, "text")?, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("id", Json::Num(id as f64))]),
                    Some(UndoToken {
                        description: format!("Delete clipboard entry {id}"),
                        payload: Json::obj(vec![
                            ("op", Json::s("delete")),
                            ("id", Json::Num(id as f64)),
                        ]),
                    }),
                    None,
                ))
            }
            "delete" => {
                let id = arg_u64(args, "id")?;
                // Capture for undo — but never retain sensitive
                // text in an undo token.
                let captured = self
                    .api
                    .history
                    .get(id)
                    .filter(|e| !e.sensitive)
                    .map(|e| e.text.clone());
                let sensitive = self.api.history.get(id).is_some_and(|e| e.sensitive);
                self.api.delete(id, confirmed, now).map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("deleted", Json::Num(id as f64))]),
                    captured.map(|text| UndoToken {
                        description: format!("Restore clipboard entry {id} (new id)"),
                        payload: Json::obj(vec![
                            ("op", Json::s("restore")),
                            ("texts", Json::Arr(vec![Json::s(text)])),
                        ]),
                    }),
                    sensitive.then(|| "sensitive entry deleted; not retained for undo".to_string()),
                ))
            }
            "clear_unpinned" => {
                let captured: Vec<Json> = self
                    .api
                    .history
                    .entries
                    .iter()
                    .filter(|e| !e.pinned && !e.sensitive)
                    .map(|e| Json::s(&e.text))
                    .collect();
                let skipped_sensitive = self
                    .api
                    .history
                    .entries
                    .iter()
                    .any(|e| !e.pinned && e.sensitive);
                let removed = self.api.clear_unpinned(confirmed, now).map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("removed", Json::Num(removed as f64))]),
                    (!captured.is_empty()).then(|| UndoToken {
                        description: format!(
                            "Restore {} clipboard entries (new ids)",
                            captured.len()
                        ),
                        payload: Json::obj(vec![
                            ("op", Json::s("restore")),
                            ("texts", Json::Arr(captured)),
                        ]),
                    }),
                    skipped_sensitive
                        .then(|| "sensitive entries were not retained for undo".to_string()),
                ))
            }
            other => Err(BusError::UnknownAction {
                id: format!("clipboard.{other}"),
            }),
        }
    }
    fn undo_inner(&mut self, token: &UndoToken, now: i64) -> Result<Json, BusError> {
        match token.payload.get("op").and_then(Json::as_str) {
            Some("delete") => {
                let id = arg_u64(&token.payload, "id")?;
                self.api.delete(id, true, now).map_err(classify)?;
                Ok(Json::obj(vec![("deleted", Json::Num(id as f64))]))
            }
            Some("restore") => {
                let mut ids = Vec::new();
                if let Some(texts) = token.payload.get("texts").and_then(Json::as_arr) {
                    for text in texts {
                        if let Some(text) = text.as_str() {
                            ids.push(Json::Num(self.api.add(text, now).map_err(classify)? as f64));
                        }
                    }
                }
                Ok(Json::obj(vec![("restored_ids", Json::Arr(ids))]))
            }
            _ => Err(BusError::Failed {
                reason: "unknown clipboard undo token".into(),
            }),
        }
    }
}

// ----------------------------------------------------------------- paint

pub struct PaintApp {
    api: crabby_paint::AgentApi,
    /// Export confinement: `None` denies export entirely.
    export_root: Option<PathBuf>,
}

impl PaintApp {
    pub fn new(canvas: crabby_paint::Canvas, export_root: Option<PathBuf>) -> PaintApp {
        PaintApp {
            api: crabby_paint::AgentApi::new(
                canvas,
                crabby_paint::AgentPermissions {
                    can_read: true,
                    can_control: true,
                    require_confirmation: true,
                },
            ),
            export_root,
        }
    }
}

impl SemanticApp for PaintApp {
    fn app_id(&self) -> &'static str {
        "paint"
    }
    fn descriptors(&self) -> Vec<ActionDescriptor> {
        let catalog = self
            .api
            .actions()
            .into_iter()
            .map(|a| (a.name, a.description, a.requires_confirmation))
            .collect();
        facade_descriptors(
            "paint",
            catalog,
            &[
                fv("info", false, &[]),
                fv(
                    "pick",
                    false,
                    &[("x", "integer", true), ("y", "integer", true)],
                ),
                fv("export", true, &[("path", "string", true)]),
                fv("clear", true, &[("color", "integer", true)]),
                fv("undo", true, &[]),
                fv("redo", true, &[]),
                fv(
                    "draw_rect",
                    true,
                    &[
                        ("x0", "integer", true),
                        ("y0", "integer", true),
                        ("x1", "integer", true),
                        ("y1", "integer", true),
                        ("color", "integer", true),
                        ("filled", "boolean", false),
                    ],
                ),
                fv(
                    "draw_line",
                    true,
                    &[
                        ("x0", "integer", true),
                        ("y0", "integer", true),
                        ("x1", "integer", true),
                        ("y1", "integer", true),
                        ("color", "integer", true),
                        ("width", "number", false),
                    ],
                ),
                fv(
                    "flood_fill",
                    true,
                    &[
                        ("x", "integer", true),
                        ("y", "integer", true),
                        ("color", "integer", true),
                        ("tolerance", "integer", false),
                    ],
                ),
                fv(
                    "resize",
                    true,
                    &[
                        ("width", "integer", true),
                        ("height", "integer", true),
                        ("centre", "boolean", false),
                        ("background", "integer", false),
                    ],
                ),
                fv("apply_filter", true, &[("name", "string", true)]),
            ],
            &[],
            &|name| {
                match name {
                "export" => Some(
                    "(inside the host-granted export root only; never overwrites)",
                ),
                "draw_rect" => Some("(filled defaults to true; color is ARGB)"),
                "draw_line" => Some("(width defaults to 1; color is ARGB)"),
                "flood_fill" => Some("(tolerance defaults to 0; color is ARGB)"),
                "resize" => {
                    Some("(centre defaults to false, background to white ARGB)")
                }
                "apply_filter" => Some(
                    "(invert|grayscale|sepia|blur|sharpen|flip-horizontal|flip-vertical|rotate-90|rotate-90-ccw)",
                ),
                _ => None,
            }
            },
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
                Ok(CallOutcome::read(Json::obj(vec![
                    ("width", Json::Num(info.width as f64)),
                    ("height", Json::Num(info.height as f64)),
                    ("undo_depth", Json::Num(info.undo_depth as f64)),
                    ("can_undo", Json::Bool(info.can_undo)),
                    ("can_redo", Json::Bool(info.can_redo)),
                ])))
            }
            "pick" => {
                let x = arg_i32(args, "x")?;
                let y = arg_i32(args, "y")?;
                let color = self.api.pick(x, y).map_err(classify)?;
                Ok(CallOutcome::read(Json::obj(vec![(
                    "color",
                    Json::Num(color as f64),
                )])))
            }
            "export" => {
                let Some(root) = &self.export_root else {
                    return Err(BusError::PermissionDenied {
                        reason: "paint export is not granted (no export root configured)".into(),
                    });
                };
                let dest = PathBuf::from(arg_str(args, "path")?);
                let parent = dest
                    .parent()
                    .filter(|p| !p.as_os_str().is_empty())
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| PathBuf::from("."));
                let canonical_root = std::fs::canonicalize(root).map_err(|e| BusError::Failed {
                    reason: format!("export root: {e}"),
                })?;
                let canonical_parent =
                    std::fs::canonicalize(&parent).map_err(|_| BusError::NotFound {
                        reason: format!("export parent {}", parent.display()),
                    })?;
                if !canonical_parent.starts_with(&canonical_root) {
                    return Err(BusError::PermissionDenied {
                        reason: format!(
                            "export path {} is outside the granted export root",
                            dest.display()
                        ),
                    });
                }
                let resolved = canonical_parent.join(dest.file_name().ok_or_else(|| {
                    BusError::InvalidInput {
                        reason: "export path has no file name".into(),
                    }
                })?);
                if resolved.exists() {
                    return Err(BusError::Conflict {
                        reason: format!(
                            "{} already exists; export never overwrites",
                            resolved.display()
                        ),
                    });
                }
                let bytes = self
                    .api
                    .export(&resolved, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![
                        ("path", Json::s(resolved.to_string_lossy())),
                        ("bytes", Json::Num(bytes as f64)),
                    ]),
                    None,
                    Some(
                        "exported file is left in place; delete it via files.trash to undo".into(),
                    ),
                ))
            }
            "clear" => {
                let color = arg_color(args, "color")?;
                self.api.clear(color, confirmed, now).map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("color", Json::Num(color as f64))]),
                    Some(UndoToken {
                        description: "Restore canvas before clear".into(),
                        payload: Json::obj(vec![("op", Json::s("canvas_undo"))]),
                    }),
                    None,
                ))
            }
            "apply_filter" => {
                let name = arg_str(args, "name")?.to_string();
                self.api
                    .apply_filter(&name, confirmed, now)
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("filter", Json::s(&name))]),
                    Some(UndoToken {
                        description: format!("Restore canvas before {name}"),
                        payload: Json::obj(vec![("op", Json::s("canvas_undo"))]),
                    }),
                    None,
                ))
            }
            "undo" | "redo" => {
                // Facade verbs, gated + audited there; the bus
                // undo token for an undo is a redo and vice versa.
                if action == "undo" {
                    self.api.undo(confirmed, now).map_err(classify)?;
                } else {
                    self.api.redo(confirmed, now).map_err(classify)?;
                }
                let info = self.api.info().map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![
                        ("width", Json::Num(info.width as f64)),
                        ("height", Json::Num(info.height as f64)),
                        ("can_undo", Json::Bool(info.can_undo)),
                        ("can_redo", Json::Bool(info.can_redo)),
                    ]),
                    Some(UndoToken {
                        description: if action == "undo" {
                            "Redo the undone canvas change".into()
                        } else {
                            "Undo the redone canvas change".into()
                        },
                        payload: Json::obj(vec![(
                            "op",
                            Json::s(if action == "undo" {
                                "canvas_redo"
                            } else {
                                "canvas_undo"
                            }),
                        )]),
                    }),
                    None,
                ))
            }
            "draw_rect" => {
                self.api
                    .draw_rect(
                        arg_i32(args, "x0")?,
                        arg_i32(args, "y0")?,
                        arg_i32(args, "x1")?,
                        arg_i32(args, "y1")?,
                        arg_color(args, "color")?,
                        opt_bool(args, "filled", true),
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("drawn", Json::s("rect"))]),
                    Some(UndoToken {
                        description: "Restore canvas before draw_rect".into(),
                        payload: Json::obj(vec![("op", Json::s("canvas_undo"))]),
                    }),
                    None,
                ))
            }
            "draw_line" => {
                let width = match args.get("width") {
                    None | Some(Json::Null) => 1.0f32,
                    Some(v) => v.as_f64().ok_or_else(|| BusError::InvalidInput {
                        reason: "width must be a number".into(),
                    })? as f32,
                };
                self.api
                    .draw_line(
                        arg_i32(args, "x0")?,
                        arg_i32(args, "y0")?,
                        arg_i32(args, "x1")?,
                        arg_i32(args, "y1")?,
                        width,
                        arg_color(args, "color")?,
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("drawn", Json::s("line"))]),
                    Some(UndoToken {
                        description: "Restore canvas before draw_line".into(),
                        payload: Json::obj(vec![("op", Json::s("canvas_undo"))]),
                    }),
                    None,
                ))
            }
            "flood_fill" => {
                let tolerance = opt_u64(args, "tolerance").unwrap_or(0);
                let tolerance = u8::try_from(tolerance).map_err(|_| BusError::InvalidInput {
                    reason: "tolerance must be 0..=255".into(),
                })?;
                let changed = self
                    .api
                    .flood_fill(
                        arg_i32(args, "x")?,
                        arg_i32(args, "y")?,
                        arg_color(args, "color")?,
                        tolerance,
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                // A no-op fill pushes no facade undo step, so
                // no bus token either (it would undo an earlier
                // change instead).
                Ok(CallOutcome::mutated(
                    Json::obj(vec![("changed", Json::Num(changed as f64))]),
                    (changed > 0).then(|| UndoToken {
                        description: "Restore canvas before flood_fill".into(),
                        payload: Json::obj(vec![("op", Json::s("canvas_undo"))]),
                    }),
                    (changed == 0).then(|| "fill changed no pixels; nothing to undo".to_string()),
                ))
            }
            "resize" => {
                let width =
                    u32::try_from(arg_u64(args, "width")?).map_err(|_| BusError::InvalidInput {
                        reason: "width out of range".into(),
                    })?;
                let height = u32::try_from(arg_u64(args, "height")?).map_err(|_| {
                    BusError::InvalidInput {
                        reason: "height out of range".into(),
                    }
                })?;
                self.api
                    .resize(
                        width,
                        height,
                        opt_bool(args, "centre", false),
                        opt_color(args, "background", 0xFFFF_FFFF)?,
                        confirmed,
                        now,
                    )
                    .map_err(classify)?;
                Ok(CallOutcome::mutated(
                    Json::obj(vec![
                        ("width", Json::Num(width as f64)),
                        ("height", Json::Num(height as f64)),
                    ]),
                    Some(UndoToken {
                        description: "Restore canvas before resize".into(),
                        payload: Json::obj(vec![("op", Json::s("canvas_undo"))]),
                    }),
                    None,
                ))
            }
            other => Err(BusError::UnknownAction {
                id: format!("paint.{other}"),
            }),
        }
    }
    fn undo(&mut self, token: &UndoToken, now: i64) -> Result<Json, BusError> {
        // Through the facade (gate + audit), never the public
        // history/canvas fields directly.
        match token.payload.get("op").and_then(Json::as_str) {
            Some("canvas_undo") => {
                self.api.host_undo(now).map_err(classify)?;
                Ok(Json::obj(vec![("canvas_restored", Json::Bool(true))]))
            }
            Some("canvas_redo") => {
                self.api.redo(true, now).map_err(classify)?;
                Ok(Json::obj(vec![("canvas_redone", Json::Bool(true))]))
            }
            _ => Err(BusError::Failed {
                reason: "unknown paint undo token".into(),
            }),
        }
    }
}

/// Host-supplied options for registering the full suite: the
/// ONE options struct every facade family reads from (files
/// policy/roots, TTEV capabilities, P1 opt-ins), so adding a
/// facade family extends this struct instead of growing
/// `register_suite` parameters. Everything sensitive defaults
/// off in the nested options; bus grants are applied separately
/// by the host and remain deny-by-default.
pub struct SuiteHostOptions {
    /// Actor name recorded by the files facade audit.
    pub actor: String,
    /// Core file policy (granted roots, trash/content grants).
    pub policy: AgentPolicy,
    pub trash_dir: PathBuf,
    /// Confines `paint.export`; `None` refuses exports.
    pub export_root: Option<PathBuf>,
    /// Terminal/task-manager/editor/viewer capabilities.
    pub ttev: crate::ttev::SuiteCapabilities,
    /// Browser/mail/calendar/notes/media/pdf/archive/backup/
    /// store opt-ins.
    pub p1: crate::apps_p1::P1Options,
    /// Host-wired auth/login/lock status provider; `None`
    /// registers those adapters unwired (`*.status` is
    /// `not_available`, never fabricated).
    pub auth_status: Option<crate::auth_status::SharedAuthStatusProvider>,
    pub now_unix: i64,
}

/// Convenience: register every suite app with demo/empty state
/// plus files bound to `options.policy`, gated by the nested
/// facade options (all capabilities default off). Hosts that
/// own real app state should register adapters directly instead.
pub fn register_suite(
    registry: &mut crate::bus::Registry,
    options: SuiteHostOptions,
) -> Result<(), BusError> {
    registry.register(Box::new(FilesApp::new(
        &options.actor,
        options.policy,
        options.trash_dir,
    )?));
    registry.register(Box::new(CalculatorApp::new(
        crabby_calculator::Calculator::new(),
    )));
    registry.register(Box::new(ClockApp::new(Vec::new(), Vec::new(), 0)));
    // One clipboard history shared by the clipboard adapter and
    // the image viewer's copy_to_clipboard. A host-provided
    // shared history (options.ttev.clipboard) wins.
    let shared_clipboard = options.ttev.clipboard.clone().unwrap_or_else(|| {
        std::sync::Arc::new(std::sync::Mutex::new(crabby_clipboard::History::new(200)))
    });
    registry.register(Box::new(
        ClipboardApp::new(crabby_clipboard::History::new(200), false)
            .with_shared(shared_clipboard.clone()),
    ));
    registry.register(Box::new(PaintApp::new(
        crabby_paint::Canvas::new(800, 600, 0xFFFF_FFFF),
        options.export_root,
    )));
    let mut ttev = options.ttev.clone();
    ttev.clipboard = Some(shared_clipboard);
    registry.register(Box::new(crate::office::OfficeApp::empty()));
    crate::ttev::register_ttev(registry, &ttev);
    crate::apps_p1::register_p1(registry, &options.p1);
    crate::shell_apps::register_shell_suite(registry, &options.actor);
    match options.auth_status {
        Some(provider) => crate::auth_status::register_auth_status(registry, provider),
        None => crate::auth_status::register_auth_status_unavailable(registry),
    }
    let _ = options.now_unix;
    Ok(())
}

/// Read-only files policy helper for hosts/tests.
pub fn read_only_policy(root: PathBuf) -> AgentPolicy {
    AgentPolicy::default().grant(root, Access::ReadOnly)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(descriptors: Vec<ActionDescriptor>) -> Vec<String> {
        descriptors.into_iter().map(|d| d.name).collect()
    }

    /// Every facade catalog verb is registered exactly once,
    /// in catalog order, for the hand-table adapters. This is
    /// the test that would have caught the Calculator/Clock/
    /// Paint drift (facade verbs with no adapter wiring).
    #[test]
    fn adapter_descriptors_match_facade_catalogs() {
        let calc = CalculatorApp::new(crabby_calculator::Calculator::new());
        let catalog: Vec<String> = calc
            .api
            .actions()
            .into_iter()
            .map(|a| a.name.to_string())
            .collect();
        assert_eq!(names(calc.descriptors()), catalog);
        assert_eq!(catalog.len(), 12);

        let clock = ClockApp::new(Vec::new(), Vec::new(), 0);
        let catalog: Vec<String> = clock
            .api
            .actions()
            .into_iter()
            .map(|a| a.name.to_string())
            .collect();
        assert_eq!(names(clock.descriptors()), catalog);
        assert_eq!(catalog.len(), 30);

        let paint = PaintApp::new(crabby_paint::Canvas::new(4, 4, 0xFFFF_FFFF), None);
        let catalog: Vec<String> = paint
            .api
            .actions()
            .into_iter()
            .map(|a| a.name.to_string())
            .collect();
        assert_eq!(names(paint.descriptors()), catalog);
        assert_eq!(catalog.len(), 11);

        let clipboard = ClipboardApp::new(crabby_clipboard::History::new(10), false);
        let catalog: Vec<String> = clipboard
            .api
            .actions()
            .into_iter()
            .map(|a| a.name.to_string())
            .collect();
        let descriptors = clipboard.descriptors();
        assert_eq!(names(descriptors.clone()), catalog);
        // Sensitive reads stay sensitive (not readonly).
        for d in &descriptors {
            assert_eq!(
                d.sensitive,
                matches!(d.name.as_str(), "list" | "get"),
                "{}",
                d.id
            );
        }
    }

    /// Mutation/confirmation sanity across the wired verbs:
    /// every mutating verb except clipboard.add (facade:
    /// audited, sensitive-looking text refused) requires
    /// confirmation; no read verb mutates.
    #[test]
    fn wired_verbs_confirmation_matrix() {
        let apps: Vec<Vec<ActionDescriptor>> = vec![
            CalculatorApp::new(crabby_calculator::Calculator::new()).descriptors(),
            ClockApp::new(Vec::new(), Vec::new(), 0).descriptors(),
            PaintApp::new(crabby_paint::Canvas::new(4, 4, 0xFFFF_FFFF), None).descriptors(),
            ClipboardApp::new(crabby_clipboard::History::new(10), false).descriptors(),
            crate::office::OfficeApp::empty().descriptors(),
        ];
        for descriptors in apps {
            for d in descriptors {
                if d.mutates && d.id != "clipboard.add" {
                    assert!(d.requires_confirmation, "{} mutates unconfirmed", d.id);
                }
                if d.requires_confirmation {
                    assert!(d.mutates, "{} confirms but does not mutate", d.id);
                }
            }
        }
    }

    /// The full suite registry contains every core-suite app,
    /// Office included, with no duplicate action ids.
    #[test]
    fn register_suite_covers_all_core_apps() {
        let mut registry = crate::bus::Registry::new();
        register_suite(
            &mut registry,
            SuiteHostOptions {
                actor: "test".into(),
                policy: AgentPolicy::default(),
                trash_dir: std::env::temp_dir().join("crabby-agent-test-trash"),
                export_root: None,
                ttev: crate::ttev::SuiteCapabilities::default(),
                p1: crate::apps_p1::P1Options::new(),
                auth_status: None,
                now_unix: 0,
            },
        )
        .unwrap();
        let descriptors = registry.descriptors();
        let mut ids: Vec<&str> = descriptors.iter().map(|(d, _, _)| d.id.as_str()).collect();
        let total = ids.len();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), total, "duplicate action ids in registry");
        for app in [
            "files",
            "browser",
            "mail",
            "calendar",
            "backup",
            "office",
            "store",
            "media",
            "pdf",
            "archive",
            "notes",
            "image_viewer",
            "task_manager",
            "paint",
            "text_editor",
            "terminal",
            "calculator",
            "clock",
            "clipboard",
        ] {
            assert!(
                descriptors.iter().any(|(d, _, _)| d.app == app),
                "core app {app} missing from registry"
            );
        }
        // Spot-check the verbs this wiring added.
        for id in [
            "calculator.convert_typed",
            "calculator.programmer",
            "clock.start_stopwatch",
            "clock.city_detail",
            "clock.configure_focus",
            "paint.draw_rect",
            "paint.flood_fill",
            "paint.resize",
            "paint.undo",
            "office.writer_summary",
            "office.sheets_set_cell",
            "files.redo",
        ] {
            assert!(ids.contains(&id), "{id} missing from registry");
        }
    }
}
