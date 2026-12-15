//! Crabby Mail — three-pane mail UI on the Crabby UI engine (own
//! platform/render/text/theme crates, no frameworks, no new
//! dependencies, no emojis: icons are drawn vector shapes).
//!
//! Local-first and honest about it: IMAP sync and SMTP sending
//! are implemented in the core crate over TLS with a persistent
//! offline Outbox queue, but until an account is configured the
//! mailbox is labeled demo data persisted as JSON under the app
//! data dir, and composed mail is never shown as sent before the
//! server accepts it.
//!
//!   crabby-mail [--theme light|dark|glass] [--view inbox|compose]
//!   crabby-mail --render out.png   (headless screenshot, demo data)
//!   crabby-mail --once             (text summary, then exit)

use std::cell::RefCell;
use std::collections::HashMap;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crabby_mail::*;
use crabby_text::{AlphaBitmap, Font};
use foundation::{Color, Point, Rect};
use platform::{create_window, Event, Key, MouseButton, WindowConfig};
use render::{Framebuffer, Painter};
use ui::{Theme, ThemeKind};

const BRAND: Color = Color::rgb(0xf0, 0x64, 0x23);
const NAVY: Color = Color::rgb(0x12, 0x22, 0x38);
const NAVY_DEEP: Color = Color::rgb(0x0d, 0x1a, 0x2c);
const NAVY_TEXT: Color = Color::rgb(0xe8, 0xef, 0xf7);
const NAVY_MUTED: Color = Color::rgb(0xa8, 0xbd, 0xd6);
const HEADER_H: f32 = 60.0;
const FOOTER_H: f32 = 30.0;
const SIDEBAR_W: f32 = 248.0;
const LIST_W: f32 = 376.0;
const ROW_H: f32 = 78.0;

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

// ---------- text (same glyph-cache approach as the explorer/shell) ----------
struct Text {
    font: Option<Font>,
    cache: RefCell<HashMap<(char, u32), (AlphaBitmap, f32)>>,
}

impl Text {
    fn load() -> Self {
        Self {
            font: crabby_text::load_ui_font(),
            cache: RefCell::new(HashMap::new()),
        }
    }
    fn width(&self, s: &str, size: f32) -> f32 {
        self.font
            .as_ref()
            .map(|f| f.measure(s, size))
            .unwrap_or(s.len() as f32 * size * 0.55)
    }
    fn draw(&self, p: &mut Painter, s: &str, x: f32, baseline: f32, size: f32, color: Color) {
        let Some(font) = &self.font else { return };
        let k = p.scale();
        let ds = size * k;
        let mut pen = x;
        for ch in s.chars() {
            if ch == '\n' {
                continue;
            }
            let key = (ch, (ds * 16.0).round() as u32);
            let mut cache = self.cache.borrow_mut();
            if !cache.contains_key(&key) {
                let gid = font.glyph_id(ch);
                let adv = font.advance(gid) * size / font.units_per_em() as f32;
                cache.insert(key, (font.rasterize(gid, ds), adv));
            }
            let (bmp, adv) = &cache[&key];
            let adv = *adv;
            p.glyph_at(
                bmp,
                pen + bmp.left as f32 / k,
                baseline - bmp.top as f32 / k,
                color,
            );
            drop(cache);
            pen += adv;
        }
    }
    /// The UI font ships one weight; a 0.45px double-strike reads
    /// as semibold for unread rows and headings.
    fn draw_bold(&self, p: &mut Painter, s: &str, x: f32, baseline: f32, size: f32, color: Color) {
        self.draw(p, s, x, baseline, size, color);
        self.draw(p, s, x + 0.45, baseline, size, color);
    }
    fn draw_right(
        &self,
        p: &mut Painter,
        s: &str,
        right: f32,
        baseline: f32,
        size: f32,
        color: Color,
    ) {
        self.draw(p, s, right - self.width(s, size), baseline, size, color);
    }
    fn draw_center(
        &self,
        p: &mut Painter,
        s: &str,
        cx: f32,
        baseline: f32,
        size: f32,
        color: Color,
    ) {
        self.draw(p, s, cx - self.width(s, size) / 2.0, baseline, size, color);
    }
    fn fit(&self, s: &str, size: f32, max: f32) -> String {
        if max <= 0.0 {
            return String::new();
        }
        if self.width(s, size) <= max {
            return s.into();
        }
        let mut out = String::new();
        for ch in s.chars() {
            if self.width(&out, size) + self.width("…", size) > max {
                break;
            }
            out.push(ch);
        }
        out.push('…');
        out
    }
    /// Word-wrap preserving explicit newlines (blank lines kept).
    fn wrap(&self, s: &str, size: f32, max: f32) -> Vec<String> {
        let mut lines = Vec::new();
        for para in s.split('\n') {
            if para.trim().is_empty() {
                lines.push(String::new());
                continue;
            }
            let mut cur = String::new();
            for word in para.split_whitespace() {
                let cand = if cur.is_empty() {
                    word.to_string()
                } else {
                    format!("{cur} {word}")
                };
                if self.width(&cand, size) <= max || cur.is_empty() {
                    cur = cand;
                } else {
                    lines.push(std::mem::take(&mut cur));
                    cur = word.to_string();
                }
            }
            if !cur.is_empty() {
                lines.push(cur);
            }
        }
        lines
    }
}

// ---------- app state ----------
#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Unread,
    Flagged,
}

struct ComposeState {
    draft: ComposeDraft,
    /// 0 = To, 1 = Cc, 2 = Subject, 3 = Body.
    field: usize,
}

struct App {
    theme: Theme,
    store: MailStore,
    account_id: String,
    folder_id: String,
    selected: Option<String>,
    filter: Filter,
    query: String,
    search_focused: bool,
    hover: Point,
    status: String,
    compose: Option<ComposeState>,
    /// Persist mutations to the JSON store (off for --render).
    persist: bool,
}

impl App {
    fn new(theme: Theme, store: MailStore, persist: bool) -> Self {
        let account_id = store
            .accounts
            .first()
            .map(|a| a.id.clone())
            .unwrap_or_default();
        let folder_id = store
            .system_folder(&account_id, FolderKind::Inbox)
            .map(|f| f.id.clone())
            .unwrap_or_default();
        let selected = store
            .folder_messages(&folder_id)
            .first()
            .map(|m| m.id.clone());
        Self {
            theme,
            store,
            account_id,
            folder_id,
            selected,
            filter: Filter::All,
            query: String::new(),
            search_focused: false,
            hover: Point::new(-100.0, -100.0),
            status: String::new(),
            compose: None,
            persist,
        }
    }

    fn save(&self) {
        if self.persist {
            let path = store_path_in(&app_data_dir());
            if let Err(e) = self.store.save_to_path(&path) {
                eprintln!("crabby-mail: could not save store: {e}");
            }
        }
    }

    fn account(&self) -> Option<&Account> {
        self.store.account(&self.account_id)
    }

    /// Folders in display order: Inbox, custom, Sent, Drafts,
    /// Outbox, Archive, Spam, Trash.
    fn display_folders(&self) -> Vec<&Folder> {
        let rank = |f: &Folder| match f.kind {
            FolderKind::Inbox => 0,
            FolderKind::Custom => 1,
            FolderKind::Sent => 2,
            FolderKind::Drafts => 3,
            FolderKind::Outbox => 4,
            FolderKind::Archive => 5,
            FolderKind::Spam => 6,
            FolderKind::Trash => 7,
        };
        let mut folders = self.store.account_folders(&self.account_id);
        folders.sort_by_key(|f| rank(f));
        folders
    }

    fn visible_ids(&self) -> Vec<String> {
        self.store
            .search(&SearchQuery {
                text: self.query.clone(),
                folder_id: Some(self.folder_id.clone()),
                unread_only: self.filter == Filter::Unread,
                flagged_only: self.filter == Filter::Flagged,
                ..SearchQuery::default()
            })
            .iter()
            .map(|m| m.id.clone())
            .collect()
    }

    fn selected_message(&self) -> Option<&Message> {
        self.selected.as_ref().and_then(|id| self.store.message(id))
    }

    fn select_folder(&mut self, folder_id: &str) {
        self.folder_id = folder_id.to_string();
        self.filter = Filter::All;
        self.query.clear();
        self.search_focused = false;
        self.selected = self
            .store
            .folder_messages(folder_id)
            .first()
            .map(|m| m.id.clone());
    }

    fn select_message(&mut self, id: &str, mark_read: bool) {
        self.selected = Some(id.to_string());
        if mark_read {
            self.store.mark_read(id, true);
            self.save();
        }
    }

    fn move_selection(&mut self, delta: i32) {
        let ids = self.visible_ids();
        if ids.is_empty() {
            return;
        }
        let cur = self
            .selected
            .as_ref()
            .and_then(|id| ids.iter().position(|x| x == id))
            .unwrap_or(0) as i32;
        let next = (cur + delta).clamp(0, ids.len() as i32 - 1) as usize;
        let id = ids[next].clone();
        self.select_message(&id, true);
    }

    fn trash_selected(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        let subject = self
            .store
            .message(&id)
            .map(|m| m.subject_display().to_string())
            .unwrap_or_default();
        if self.store.trash_message(&id) {
            self.status = format!("Moved to Trash: {subject}");
            self.selected = self.visible_ids().first().cloned();
            self.save();
        } else if self.store.delete_permanently(&id) {
            self.status = format!("Deleted permanently: {subject}");
            self.selected = self.visible_ids().first().cloned();
            self.save();
        }
    }

    fn archive_selected(&mut self) {
        let Some(id) = self.selected.clone() else {
            return;
        };
        if let Some(archive) = self
            .store
            .system_folder(&self.account_id, FolderKind::Archive)
            .map(|f| f.id.clone())
        {
            if self.store.move_message(&id, &archive) {
                self.status = "Archived".into();
                self.selected = self.visible_ids().first().cloned();
                self.save();
            }
        }
    }

    fn open_compose(&mut self, draft: ComposeDraft, field: usize) {
        self.compose = Some(ComposeState { draft, field });
        self.search_focused = false;
    }

    fn new_mail(&mut self) {
        let id = format!("draft-{}", now_unix());
        let draft = ComposeDraft::new(&id, &self.account_id, now_unix());
        self.open_compose(draft, 0);
    }

    fn reply(&mut self, forward: bool) {
        let Some(msg) = self.selected_message().cloned() else {
            return;
        };
        let mut draft = ComposeDraft::new(
            &format!("draft-{}", now_unix()),
            &self.account_id,
            now_unix(),
        );
        let base = normalize_subject(&msg.subject);
        if forward {
            draft.subject = format!("Fwd: {base}");
        } else {
            draft.to = vec![msg.from.email.clone()];
            draft.subject = format!("Re: {base}");
            draft.in_reply_to = msg.message_id_header.clone();
        }
        draft.body = format!(
            "\n\n----- Original message -----\nFrom: {}\nSubject: {}\n\n{}",
            msg.from.full(),
            msg.subject,
            msg.body_text
        );
        self.open_compose(draft, if forward { 0 } else { 3 });
    }

    fn from_address(&self) -> Address {
        match self.account() {
            Some(a) => Address::new(Some(&a.display_name), &a.email),
            None => Address::new(Some("Demo User"), "demo@crabby.local"),
        }
    }

    /// Autosave the open draft into the store (drafts list +
    /// Drafts folder message) without closing compose.
    fn autosave_compose(&mut self) {
        let Some(state) = &mut self.compose else {
            return;
        };
        state.draft.mark_saved(now_unix());
        let draft = state.draft.clone();
        self.upsert_draft(draft);
        self.save();
    }

    fn upsert_draft(&mut self, draft: ComposeDraft) {
        if let Some(existing) = self.store.drafts.iter_mut().find(|d| d.id == draft.id) {
            *existing = draft.clone();
        } else {
            self.store.drafts.push(draft.clone());
        }
        if let Some(folder) = self
            .store
            .system_folder(&self.account_id, FolderKind::Drafts)
            .map(|f| f.id.clone())
        {
            let msg = draft.to_message(&folder, self.from_address(), now_unix());
            self.store.messages.retain(|m| m.id != msg.id);
            self.store.messages.push(msg);
        }
    }

    fn save_draft_and_close(&mut self) {
        if let Some(state) = self.compose.take() {
            let mut draft = state.draft;
            draft.mark_saved(now_unix());
            self.upsert_draft(draft);
            self.status = "Draft saved locally".into();
            self.save();
        }
    }

    fn queue_compose(&mut self) {
        let Some(state) = &self.compose else { return };
        match state.draft.queue_outbox(now_unix()) {
            Ok(entry) => {
                let draft = state.draft.clone();
                self.compose = None;
                // Persistent offline queue entry (envelope + raw
                // message, never credentials): drained by SMTP
                // when an account is connected.
                let outgoing = OutgoingMessage::from_draft(&draft, self.from_address(), now_unix());
                match QueuedMessage::new(
                    &format!("queue-{}", draft.id),
                    &self.account_id,
                    &draft.id,
                    &outgoing,
                    now_unix(),
                ) {
                    Ok(queued) => {
                        self.store.outbox_queue.retain(|q| q.id != queued.id);
                        self.store.outbox_queue.push(queued);
                    }
                    Err(e) => {
                        self.status = format!("Cannot queue: {e}");
                        return;
                    }
                }
                // Materialize into the Outbox as a queued message.
                if let Some(outbox) = self
                    .store
                    .system_folder(&self.account_id, FolderKind::Outbox)
                    .map(|f| f.id.clone())
                {
                    let mut msg = draft.to_message(&outbox, self.from_address(), now_unix());
                    msg.id = format!("outbox-{}", draft.id);
                    msg.flags.draft = false;
                    self.store.messages.retain(|m| m.id != msg.id);
                    self.store.messages.push(msg);
                    self.select_folder(&outbox);
                    self.selected = Some(format!("outbox-{}", draft.id));
                }
                self.store.drafts.retain(|d| d.id != draft.id);
                self.status = entry.state.label().into();
                self.save();
            }
            Err(errors) => {
                self.status = format!("Cannot queue: {}", errors.join("; "));
            }
        }
    }
}

// ---------- layout (shared by draw + click) ----------
struct Layout {
    header: Rect,
    search: Rect,
    new_mail: Rect,
    theme_btns: [Rect; 3],
    sidebar: Rect,
    list: Rect,
    reading: Rect,
    footer: Rect,
}

fn layout(w: f32, h: f32) -> Layout {
    let seg_w = 64.0 * 3.0;
    let theme_x = w - 20.0 - seg_w;
    let new_mail = Rect::new(theme_x - 12.0 - 122.0, 12.0, 122.0, 36.0);
    let search_x = 452.0f32.min(new_mail.x() - 240.0).max(300.0);
    let search = Rect::new(
        search_x,
        12.0,
        (new_mail.x() - 16.0 - search_x).max(120.0),
        36.0,
    );
    let body_h = (h - HEADER_H - FOOTER_H).max(120.0);
    Layout {
        header: Rect::new(0.0, 0.0, w, HEADER_H),
        search,
        new_mail,
        theme_btns: [
            Rect::new(theme_x, 12.0, 64.0, 36.0),
            Rect::new(theme_x + 64.0, 12.0, 64.0, 36.0),
            Rect::new(theme_x + 128.0, 12.0, 64.0, 36.0),
        ],
        sidebar: Rect::new(0.0, HEADER_H, SIDEBAR_W, body_h),
        list: Rect::new(SIDEBAR_W, HEADER_H, LIST_W, body_h),
        reading: Rect::new(
            SIDEBAR_W + LIST_W,
            HEADER_H,
            (w - SIDEBAR_W - LIST_W).max(200.0),
            body_h,
        ),
        footer: Rect::new(0.0, h - FOOTER_H, w, FOOTER_H),
    }
}

fn folder_rows(app: &App, l: &Layout) -> Vec<(String, Rect)> {
    let x = l.sidebar.x() + 12.0;
    let w = l.sidebar.width() - 24.0;
    let mut y = l.sidebar.y() + 122.0;
    app.display_folders()
        .iter()
        .map(|f| {
            let r = Rect::new(x, y, w, 38.0);
            y += 40.0;
            (f.id.clone(), r)
        })
        .collect()
}

fn chip_rects(l: &Layout) -> [(Filter, Rect); 3] {
    let y = l.list.y() + 66.0;
    let x = l.list.x() + 20.0;
    [
        (Filter::All, Rect::new(x, y, 64.0, 30.0)),
        (Filter::Unread, Rect::new(x + 72.0, y, 92.0, 30.0)),
        (Filter::Flagged, Rect::new(x + 172.0, y, 96.0, 30.0)),
    ]
}

fn message_rows(app: &App, l: &Layout) -> Vec<(String, Rect)> {
    let top = l.list.y() + 108.0;
    let max_rows = ((l.list.bottom() - top) / ROW_H).floor().max(0.0) as usize;
    app.visible_ids()
        .into_iter()
        .take(max_rows)
        .enumerate()
        .map(|(i, id)| {
            (
                id,
                Rect::new(
                    l.list.x() + 10.0,
                    top + i as f32 * ROW_H,
                    l.list.width() - 20.0,
                    ROW_H - 4.0,
                ),
            )
        })
        .collect()
}

/// Reading-pane action buttons: Reply, Forward, Flag, Archive, Trash.
fn action_rects(l: &Layout) -> [Rect; 5] {
    let widths = [86.0, 102.0, 78.0, 98.0, 84.0];
    let mut x = l.reading.x() + 28.0;
    let y = l.reading.y() + 168.0;
    let mut out = [Rect::new(0.0, 0.0, 0.0, 0.0); 5];
    for (i, w) in widths.iter().enumerate() {
        out[i] = Rect::new(x, y, *w, 34.0);
        x += w + 10.0;
    }
    out
}

fn compose_card(w: f32, h: f32) -> Rect {
    let cw = 740.0f32.min(w - 64.0);
    let ch = 580.0f32.min(h - 80.0);
    Rect::new((w - cw) / 2.0, (h - ch) / 2.0, cw, ch)
}

/// Compose field rects: To, Cc, Subject, Body + footer buttons
/// (Discard, Save draft, Queue to Outbox).
fn compose_rects(card: Rect) -> ([Rect; 4], [Rect; 3]) {
    let x = card.x() + 28.0;
    let w = card.width() - 56.0;
    let to = Rect::new(x, card.y() + 78.0, w, 40.0);
    let cc = Rect::new(x, card.y() + 128.0, w, 40.0);
    let subject = Rect::new(x, card.y() + 178.0, w, 40.0);
    let body = Rect::new(
        x,
        card.y() + 230.0,
        w,
        (card.bottom() - 76.0) - (card.y() + 230.0),
    );
    let queue = Rect::new(
        card.right() - 28.0 - 168.0,
        card.bottom() - 60.0,
        168.0,
        38.0,
    );
    let save = Rect::new(queue.x() - 12.0 - 118.0, card.bottom() - 60.0, 118.0, 38.0);
    let discard = Rect::new(x, card.bottom() - 60.0, 104.0, 38.0);
    ([to, cc, subject, body], [discard, save, queue])
}

// ---------- vector icons (drawn shapes, no emoji, no icon font) ----------
fn icon_envelope(p: &mut Painter, cx: f32, cy: f32, color: Color) {
    let r = Rect::new(cx - 9.0, cy - 6.5, 18.0, 13.0);
    p.border(r, 2.5, 1.7, color);
    p.line(
        Point::new(r.x() + 1.0, r.y() + 2.0),
        Point::new(cx, cy + 1.5),
        1.7,
        color,
    );
    p.line(
        Point::new(r.right() - 1.0, r.y() + 2.0),
        Point::new(cx, cy + 1.5),
        1.7,
        color,
    );
}
fn icon_plane(p: &mut Painter, cx: f32, cy: f32, color: Color) {
    p.polygon(
        &[
            Point::new(cx - 10.0, cy + 1.0),
            Point::new(cx + 10.0, cy - 8.0),
            Point::new(cx + 3.0, cy + 9.0),
            Point::new(cx - 1.0, cy + 3.0),
        ],
        color,
    );
}
fn icon_pencil(p: &mut Painter, cx: f32, cy: f32, color: Color) {
    p.line(
        Point::new(cx - 7.0, cy + 7.0),
        Point::new(cx + 5.0, cy - 5.0),
        3.2,
        color,
    );
    p.polygon(
        &[
            Point::new(cx + 3.0, cy - 9.0),
            Point::new(cx + 9.0, cy - 3.0),
            Point::new(cx + 4.0, cy - 2.0),
        ],
        color,
    );
    p.line(
        Point::new(cx - 9.0, cy + 9.0),
        Point::new(cx - 2.0, cy + 9.0),
        1.8,
        color,
    );
}
fn icon_trash(p: &mut Painter, cx: f32, cy: f32, color: Color) {
    p.line(
        Point::new(cx - 8.0, cy - 6.0),
        Point::new(cx + 8.0, cy - 6.0),
        2.0,
        color,
    );
    p.line(
        Point::new(cx - 3.0, cy - 9.0),
        Point::new(cx + 3.0, cy - 9.0),
        2.0,
        color,
    );
    let body = Rect::new(cx - 6.0, cy - 4.0, 12.0, 13.0);
    p.border(body, 2.0, 1.7, color);
    p.line(
        Point::new(cx - 2.5, cy - 1.0),
        Point::new(cx - 2.5, cy + 6.0),
        1.6,
        color,
    );
    p.line(
        Point::new(cx + 2.5, cy - 1.0),
        Point::new(cx + 2.5, cy + 6.0),
        1.6,
        color,
    );
}
fn icon_archive(p: &mut Painter, cx: f32, cy: f32, color: Color) {
    p.border(Rect::new(cx - 9.0, cy - 8.0, 18.0, 6.0), 1.5, 1.7, color);
    p.border(Rect::new(cx - 7.0, cy - 2.0, 14.0, 11.0), 1.5, 1.7, color);
    p.line(
        Point::new(cx - 3.0, cy + 2.0),
        Point::new(cx + 3.0, cy + 2.0),
        1.8,
        color,
    );
}
fn icon_shield(p: &mut Painter, cx: f32, cy: f32, color: Color) {
    p.polygon(
        &[
            Point::new(cx, cy - 10.0),
            Point::new(cx + 8.0, cy - 6.0),
            Point::new(cx + 8.0, cy + 2.0),
            Point::new(cx, cy + 10.0),
            Point::new(cx - 8.0, cy + 2.0),
            Point::new(cx - 8.0, cy - 6.0),
        ],
        color,
    );
}
fn icon_folder(p: &mut Painter, cx: f32, cy: f32, color: Color) {
    p.polygon(
        &[
            Point::new(cx - 10.0, cy - 6.0),
            Point::new(cx - 3.0, cy - 6.0),
            Point::new(cx - 1.0, cy - 3.0),
            Point::new(cx + 10.0, cy - 3.0),
            Point::new(cx + 10.0, cy + 8.0),
            Point::new(cx - 10.0, cy + 8.0),
        ],
        color,
    );
}
fn icon_outbox(p: &mut Painter, cx: f32, cy: f32, color: Color) {
    p.line(
        Point::new(cx, cy + 2.0),
        Point::new(cx, cy - 9.0),
        2.0,
        color,
    );
    p.polygon(
        &[
            Point::new(cx - 4.5, cy - 5.0),
            Point::new(cx + 4.5, cy - 5.0),
            Point::new(cx, cy - 11.0),
        ],
        color,
    );
    p.border(Rect::new(cx - 10.0, cy + 3.0, 20.0, 7.0), 2.0, 1.7, color);
}
fn icon_flag(p: &mut Painter, cx: f32, cy: f32, color: Color, filled: bool) {
    p.line(
        Point::new(cx - 5.0, cy - 9.0),
        Point::new(cx - 5.0, cy + 9.0),
        2.0,
        color,
    );
    if filled {
        p.polygon(
            &[
                Point::new(cx - 5.0, cy - 9.0),
                Point::new(cx + 8.0, cy - 5.0),
                Point::new(cx - 5.0, cy - 1.0),
            ],
            color,
        );
    } else {
        p.line(
            Point::new(cx - 5.0, cy - 9.0),
            Point::new(cx + 8.0, cy - 5.0),
            1.7,
            color,
        );
        p.line(
            Point::new(cx + 8.0, cy - 5.0),
            Point::new(cx - 5.0, cy - 1.0),
            1.7,
            color,
        );
    }
}
fn icon_clip(p: &mut Painter, cx: f32, cy: f32, color: Color) {
    // Paperclip: outer rounded slot + inner slot.
    p.border(Rect::new(cx - 4.0, cy - 9.0, 8.0, 18.0), 4.0, 1.7, color);
    p.border(Rect::new(cx - 1.5, cy - 5.0, 3.0, 11.0), 1.5, 1.5, color);
}
fn icon_reply(p: &mut Painter, cx: f32, cy: f32, color: Color, forward: bool) {
    let dir = if forward { 1.0 } else { -1.0 };
    p.polygon(
        &[
            Point::new(cx + dir * 9.0, cy - 2.0),
            Point::new(cx + dir * 1.0, cy - 8.0),
            Point::new(cx + dir * 1.0, cy + 4.0),
        ],
        color,
    );
    p.line(
        Point::new(cx + dir * 1.0, cy - 1.0),
        Point::new(cx - dir * 6.0, cy - 1.0),
        2.2,
        color,
    );
    p.line(
        Point::new(cx - dir * 6.0, cy - 1.0),
        Point::new(cx - dir * 6.0, cy + 8.0),
        2.2,
        color,
    );
}
fn folder_icon(p: &mut Painter, kind: FolderKind, cx: f32, cy: f32, color: Color) {
    match kind {
        FolderKind::Inbox => icon_envelope(p, cx, cy, color),
        FolderKind::Outbox => icon_outbox(p, cx, cy, color),
        FolderKind::Sent => icon_plane(p, cx, cy, color),
        FolderKind::Drafts => icon_pencil(p, cx, cy, color),
        FolderKind::Trash => icon_trash(p, cx, cy, color),
        FolderKind::Spam => icon_shield(p, cx, cy, color),
        FolderKind::Archive => icon_archive(p, cx, cy, color),
        FolderKind::Custom => icon_folder(p, cx, cy, color),
    }
}

/// Crab mark: orange shell, two eye stalks, two claws.
fn crab_mark(p: &mut Painter, cx: f32, cy: f32, r: f32) {
    p.circle(Point::new(cx - r * 1.05, cy - r * 0.55), r * 0.42, BRAND);
    p.circle(Point::new(cx + r * 1.05, cy - r * 0.55), r * 0.42, BRAND);
    p.circle(Point::new(cx, cy), r, BRAND);
    p.circle(
        Point::new(cx - r * 0.38, cy - r * 0.32),
        r * 0.20,
        Color::WHITE,
    );
    p.circle(
        Point::new(cx + r * 0.38, cy - r * 0.32),
        r * 0.20,
        Color::WHITE,
    );
    p.circle(
        Point::new(cx - r * 0.38, cy - r * 0.32),
        r * 0.10,
        Color::rgb(0x1b, 0x1b, 0x1b),
    );
    p.circle(
        Point::new(cx + r * 0.38, cy - r * 0.32),
        r * 0.10,
        Color::rgb(0x1b, 0x1b, 0x1b),
    );
}

fn avatar_color(email: &str) -> Color {
    const PALETTE: [Color; 6] = [
        Color::rgb(0x1d, 0x4e, 0x89),
        Color::rgb(0x0f, 0x76, 0x6e),
        Color::rgb(0xb4, 0x53, 0x09),
        Color::rgb(0x6d, 0x28, 0xd9),
        Color::rgb(0xbe, 0x12, 0x3c),
        Color::rgb(0x16, 0x65, 0x2d),
    ];
    let hash = email
        .bytes()
        .fold(0usize, |a, b| a.wrapping_mul(31) + b as usize);
    PALETTE[hash % PALETTE.len()]
}

fn avatar(text: &Text, p: &mut Painter, addr: &Address, cx: f32, cy: f32, r: f32) {
    p.circle(Point::new(cx, cy), r, avatar_color(&addr.email));
    text.draw_center(
        p,
        &addr.initials(),
        cx,
        cy + r * 0.36,
        r * 0.92,
        Color::WHITE,
    );
}

fn pill(text: &Text, p: &mut Painter, label: &str, x: f32, cy: f32, bg: Color, fg: Color) -> f32 {
    let w = text.width(label, 11.5) + 16.0;
    let r = Rect::new(x, cy - 11.0, w, 22.0);
    p.rounded_rect(r, 11.0, bg);
    text.draw_center(p, label, r.center().x, cy + 4.0, 11.5, fg);
    w
}

fn button(
    text: &Text,
    p: &mut Painter,
    r: Rect,
    label: &str,
    fill: Color,
    fg: Color,
    border: Option<Color>,
    hover: Point,
) {
    let fill = if r.contains(hover) {
        fill.lerp(Color::WHITE, 0.08)
    } else {
        fill
    };
    p.rounded_rect(r, 9.0, fill);
    if let Some(b) = border {
        p.border(r, 9.0, 1.0, b);
    }
    text.draw_center(p, label, r.center().x, r.center().y + 5.0, 13.5, fg);
}

// ---------- drawing ----------
fn draw(app: &App, text: &Text, fb: &mut Framebuffer, w: f32, h: f32, scale: f32) {
    let t = &app.theme;
    let l = layout(w, h);
    let mut p = Painter::new(fb);
    p.set_scale(scale);
    let now = now_unix();

    // Background: glass gets the deep-sea gradient; content panes
    // stay opaque in every theme (glass is chrome-only).
    if t.is_glass() {
        p.rounded_rect_gradient(
            Rect::new(0.0, 0.0, w, h),
            0.0,
            Color::rgb(0x1e, 0x3a, 0x5f),
            Color::rgb(0x10, 0x1e, 0x33),
        );
        p.circle(Point::new(w * 0.92, h * 0.06), 160.0, BRAND.with_alpha(28));
        p.circle(
            Point::new(w * 0.04, h * 0.96),
            130.0,
            Color::rgb(0x4c, 0xc2, 0xff).with_alpha(22),
        );
    } else {
        p.clear(t.background);
    }

    draw_header(app, text, &mut p, &l);
    draw_sidebar(app, text, &mut p, &l);
    draw_list(app, text, &mut p, &l, now);
    draw_reading(app, text, &mut p, &l, now);
    draw_footer(app, text, &mut p, &l);

    if app.compose.is_some() {
        draw_compose(app, text, &mut p, w, h);
    }
}

fn draw_header(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let t = &app.theme;
    if t.is_glass() {
        p.glass_panel(
            l.header,
            0.0,
            Color::rgb(0x16, 0x2c, 0x47).with_alpha(190),
            6.0,
        );
    } else {
        p.fill_rect(l.header, NAVY);
    }
    crab_mark(p, 34.0, 30.0, 13.0);
    text.draw_bold(p, "Crabby Mail", 58.0, 37.0, 20.0, NAVY_TEXT);
    let demo = app
        .account()
        .map(|a| a.sync_state == SyncState::DemoLocal)
        .unwrap_or(false);
    if demo {
        let x = 58.0 + text.width("Crabby Mail", 20.0) + 16.0;
        pill(
            text,
            p,
            "Demo data - local only",
            x,
            30.0,
            BRAND.with_alpha(235),
            Color::WHITE,
        );
    }

    // Search.
    let s = l.search;
    let search_bg = Color::WHITE.with_alpha(if app.search_focused { 255 } else { 28 });
    p.rounded_rect(s, 10.0, search_bg);
    if app.search_focused {
        p.border(s, 10.0, 1.6, BRAND);
    } else {
        p.border(s, 10.0, 1.0, Color::WHITE.with_alpha(48));
    }
    let icon_col = if app.search_focused {
        Color::rgb(0x5d, 0x5d, 0x5d)
    } else {
        NAVY_MUTED
    };
    p.circle_border(
        Point::new(s.x() + 19.0, s.center().y - 2.0),
        6.0,
        1.8,
        icon_col,
    );
    p.line(
        Point::new(s.x() + 23.5, s.center().y + 2.5),
        Point::new(s.x() + 28.0, s.center().y + 7.0),
        1.8,
        icon_col,
    );
    if app.query.is_empty() {
        text.draw(
            p,
            "Search mail",
            s.x() + 38.0,
            s.center().y + 5.0,
            14.0,
            icon_col,
        );
    } else {
        let col = if app.search_focused {
            Color::rgb(0x1b, 0x1b, 0x1b)
        } else {
            NAVY_TEXT
        };
        let shown = text.fit(&app.query, 14.0, s.width() - 54.0);
        text.draw(p, &shown, s.x() + 38.0, s.center().y + 5.0, 14.0, col);
        if app.search_focused {
            let cx = s.x() + 38.0 + text.width(&shown, 14.0) + 2.0;
            p.line(
                Point::new(cx, s.center().y - 8.0),
                Point::new(cx, s.center().y + 8.0),
                1.6,
                BRAND,
            );
        }
    }

    // New mail.
    let nm = l.new_mail;
    p.rounded_rect(nm, 10.0, BRAND);
    icon_pencil(p, nm.x() + 24.0, nm.center().y, Color::WHITE);
    text.draw(
        p,
        "New mail",
        nm.x() + 42.0,
        nm.center().y + 5.0,
        14.0,
        Color::WHITE,
    );

    // Theme segmented control.
    let seg = Rect::new(l.theme_btns[0].x(), 12.0, 64.0 * 3.0, 36.0);
    p.rounded_rect(seg, 10.0, Color::WHITE.with_alpha(24));
    p.border(seg, 10.0, 1.0, Color::WHITE.with_alpha(48));
    for (i, (label, kind)) in [
        ("Light", ThemeKind::Light),
        ("Dark", ThemeKind::Dark),
        ("Glass", ThemeKind::Glass),
    ]
    .iter()
    .enumerate()
    {
        let r = l.theme_btns[i];
        if t.kind == *kind {
            p.rounded_rect(
                Rect::new(r.x() + 3.0, r.y() + 3.0, r.width() - 6.0, r.height() - 6.0),
                8.0,
                Color::WHITE,
            );
        }
        let col = if t.kind == *kind { NAVY } else { NAVY_MUTED };
        text.draw_center(p, label, r.center().x, r.center().y + 5.0, 13.0, col);
    }
}

fn draw_sidebar(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    let t = &app.theme;
    if t.is_glass() {
        p.glass_panel(
            l.sidebar,
            0.0,
            Color::rgb(0x12, 0x22, 0x38).with_alpha(205),
            6.0,
        );
    } else {
        p.fill_rect(l.sidebar, NAVY);
    }

    // Account card.
    let card = Rect::new(
        l.sidebar.x() + 14.0,
        l.sidebar.y() + 14.0,
        l.sidebar.width() - 28.0,
        82.0,
    );
    p.rounded_rect(card, 12.0, Color::WHITE.with_alpha(16));
    p.border(card, 12.0, 1.0, Color::WHITE.with_alpha(36));
    if let Some(acc) = app.account() {
        let addr = Address::new(Some(&acc.display_name), &acc.email);
        avatar(text, p, &addr, card.x() + 32.0, card.y() + 30.0, 17.0);
        text.draw_bold(
            p,
            &text.fit(&acc.display_name, 14.5, card.width() - 70.0),
            card.x() + 58.0,
            card.y() + 27.0,
            14.5,
            NAVY_TEXT,
        );
        text.draw(
            p,
            &text.fit(&acc.email, 12.5, card.width() - 70.0),
            card.x() + 58.0,
            card.y() + 46.0,
            12.5,
            NAVY_MUTED,
        );
        // Honest connection state: green only when actually
        // connected, red on failure, amber otherwise.
        let dot = match acc.sync_state {
            SyncState::Connected => Color::rgb(0x22, 0xc5, 0x5e),
            SyncState::Failed => Color::rgb(0xef, 0x44, 0x44),
            _ => Color::rgb(0xf5, 0x9e, 0x0b),
        };
        p.circle(Point::new(card.x() + 20.0, card.bottom() - 15.0), 4.0, dot);
        text.draw(
            p,
            acc.sync_state.label(),
            card.x() + 31.0,
            card.bottom() - 11.0,
            12.0,
            NAVY_MUTED,
        );
    }

    text.draw(
        p,
        "FOLDERS",
        l.sidebar.x() + 24.0,
        l.sidebar.y() + 118.0,
        11.0,
        NAVY_MUTED,
    );
    for (folder_id, r) in folder_rows(app, l) {
        let Some(folder) = app.store.folder(&folder_id) else {
            continue;
        };
        let selected = folder_id == app.folder_id;
        if selected {
            p.rounded_rect(r, 9.0, Color::WHITE.with_alpha(30));
            p.rounded_rect(
                Rect::new(r.x(), r.y() + 7.0, 3.5, r.height() - 14.0),
                1.75,
                BRAND,
            );
        } else if r.contains(app.hover) {
            p.rounded_rect(r, 9.0, Color::WHITE.with_alpha(14));
        }
        let icon_col = if selected { Color::WHITE } else { NAVY_MUTED };
        folder_icon(p, folder.kind, r.x() + 24.0, r.center().y, icon_col);
        let label_col = if selected { Color::WHITE } else { NAVY_TEXT };
        if selected {
            text.draw_bold(
                p,
                &folder.name,
                r.x() + 46.0,
                r.center().y + 5.0,
                14.0,
                label_col,
            );
        } else {
            text.draw(
                p,
                &folder.name,
                r.x() + 46.0,
                r.center().y + 5.0,
                14.0,
                label_col,
            );
        }
        let unread = app.store.unread_count(&folder_id);
        if unread > 0 {
            let label = unread.to_string();
            let w = text.width(&label, 11.5) + 14.0;
            pill(
                text,
                p,
                &label,
                r.right() - 12.0 - w,
                r.center().y,
                BRAND,
                Color::WHITE,
            );
        } else {
            let total = app.store.folder_messages(&folder_id).len();
            if total > 0 {
                text.draw_right(
                    p,
                    &total.to_string(),
                    r.right() - 14.0,
                    r.center().y + 4.5,
                    12.0,
                    NAVY_MUTED,
                );
            }
        }
    }

    // Rules card under the folder list (showcases the rules model).
    let rules_top = l.sidebar.y() + 122.0 + folder_rows(app, l).len() as f32 * 40.0 + 16.0;
    let rules_card = Rect::new(
        l.sidebar.x() + 14.0,
        rules_top,
        l.sidebar.width() - 28.0,
        34.0 + app.store.rules.len() as f32 * 24.0,
    );
    if rules_card.bottom() < l.sidebar.bottom() - 92.0 {
        p.rounded_rect(rules_card, 12.0, Color::WHITE.with_alpha(10));
        p.border(rules_card, 12.0, 1.0, Color::WHITE.with_alpha(28));
        text.draw(
            p,
            "RULES",
            rules_card.x() + 14.0,
            rules_card.y() + 22.0,
            11.0,
            NAVY_MUTED,
        );
        for (i, rule) in app.store.rules.iter().enumerate() {
            let ry = rules_card.y() + 46.0 + i as f32 * 24.0;
            p.circle(
                Point::new(rules_card.x() + 18.0, ry - 4.0),
                3.5,
                if rule.enabled {
                    Color::rgb(0x22, 0xc5, 0x5e)
                } else {
                    NAVY_MUTED
                },
            );
            text.draw(
                p,
                &text.fit(&rule.name, 12.5, rules_card.width() - 44.0),
                rules_card.x() + 30.0,
                ry,
                12.5,
                NAVY_TEXT,
            );
        }
    }

    // Rules + store summary pinned to the bottom of the pane.
    let info_y = l.sidebar.bottom() - 74.0;
    p.line(
        Point::new(l.sidebar.x() + 20.0, info_y),
        Point::new(l.sidebar.right() - 20.0, info_y),
        1.0,
        Color::WHITE.with_alpha(36),
    );
    text.draw(
        p,
        &format!(
            "{} rules active",
            app.store.rules.iter().filter(|r| r.enabled).count()
        ),
        l.sidebar.x() + 24.0,
        info_y + 24.0,
        12.5,
        NAVY_MUTED,
    );
    text.draw(
        p,
        "Local store: mailbox.json",
        l.sidebar.x() + 24.0,
        info_y + 44.0,
        12.5,
        NAVY_MUTED,
    );
}

fn draw_list(app: &App, text: &Text, p: &mut Painter, l: &Layout, now: i64) {
    let t = &app.theme;
    // Opaque paper pane in every theme.
    let bg = if t.is_glass() {
        Color::rgb(0x1c, 0x2f, 0x4a)
    } else {
        t.content
    };
    p.fill_rect(l.list, bg);
    p.line(
        Point::new(l.list.right(), l.list.y()),
        Point::new(l.list.right(), l.list.bottom()),
        1.0,
        t.border,
    );

    let folder_name = app
        .store
        .folder(&app.folder_id)
        .map(|f| f.name.clone())
        .unwrap_or_default();
    let total = app.store.folder_messages(&app.folder_id).len();
    let unread = app.store.unread_count(&app.folder_id);
    text.draw_bold(
        p,
        &folder_name,
        l.list.x() + 20.0,
        l.list.y() + 34.0,
        21.0,
        t.text,
    );
    let sub = if unread > 0 {
        format!("{total} messages - {unread} unread")
    } else {
        format!("{total} messages")
    };
    text.draw(
        p,
        &sub,
        l.list.x() + 20.0,
        l.list.y() + 55.0,
        12.5,
        t.text_muted,
    );

    // Filter chips.
    for (filter, r) in chip_rects(l) {
        let (label, count) = match filter {
            Filter::All => ("All", total),
            Filter::Unread => ("Unread", unread),
            Filter::Flagged => (
                "Flagged",
                app.store
                    .search(&SearchQuery {
                        folder_id: Some(app.folder_id.clone()),
                        flagged_only: true,
                        ..SearchQuery::default()
                    })
                    .len(),
            ),
        };
        let on = app.filter == filter;
        p.rounded_rect(r, 15.0, if on { NAVY } else { t.control });
        p.border(r, 15.0, 1.0, if on { NAVY } else { t.border });
        let label = format!("{label} {count}");
        text.draw_center(
            p,
            &label,
            r.center().x,
            r.center().y + 4.5,
            12.5,
            if on { Color::WHITE } else { t.text_muted },
        );
    }

    // Thread sizes for badges.
    let threads = app.store.threads_in_folder(&app.folder_id);
    let mut thread_count: HashMap<String, usize> = HashMap::new();
    for thread in &threads {
        if thread.count() > 1 {
            for id in &thread.message_ids {
                thread_count.insert(id.clone(), thread.count());
            }
        }
    }

    let rows = message_rows(app, l);
    if rows.is_empty() {
        let cx = l.list.center().x;
        let cy = l.list.y() + 220.0;
        icon_envelope(p, cx, cy, t.text_faint);
        let (title, sub) = if !app.query.is_empty() {
            ("No matches", "Try a different search.")
        } else if app.filter != Filter::All {
            ("Nothing here", "No messages match this filter.")
        } else {
            (
                "This folder is empty",
                "Messages you file here will appear in this list.",
            )
        };
        text.draw_center(p, title, cx, cy + 42.0, 15.0, t.text);
        text.draw_center(p, sub, cx, cy + 64.0, 12.5, t.text_muted);
        return;
    }

    p.push_clip(Rect::new(
        l.list.x(),
        l.list.y() + 104.0,
        l.list.width(),
        l.list.height() - 104.0,
    ));
    for (id, r) in &rows {
        let Some(msg) = app.store.message(id) else {
            continue;
        };
        let selected = app.selected.as_deref() == Some(id.as_str());
        if selected {
            let fill = if t.is_glass() {
                Color::rgb(0x2a, 0x4a, 0x73)
            } else {
                t.surface_selected
            };
            p.rounded_rect(*r, 10.0, fill);
            p.rounded_rect(
                Rect::new(r.x(), r.y() + 8.0, 3.5, r.height() - 16.0),
                1.75,
                BRAND,
            );
        } else if r.contains(app.hover) {
            p.rounded_rect(*r, 10.0, t.surface_hover.with_alpha(160));
        }
        avatar(text, p, &msg.from, r.x() + 36.0, r.y() + 26.0, 16.0);
        if msg.is_unread() {
            p.circle(Point::new(r.x() + 12.0, r.y() + 26.0), 4.0, BRAND);
        }
        let text_x = r.x() + 62.0;
        let date_label = format_date_label(msg.date_unix, now);
        let date_w = text.width(&date_label, 12.0);
        let name_max = r.right() - 14.0 - date_w - 10.0 - text_x;
        let name = text.fit(&msg.from.display(), 14.0, name_max);
        if msg.is_unread() {
            text.draw_bold(p, &name, text_x, r.y() + 24.0, 14.0, t.text);
        } else {
            text.draw(p, &name, text_x, r.y() + 24.0, 14.0, t.text);
        }
        text.draw_right(
            p,
            &date_label,
            r.right() - 14.0,
            r.y() + 24.0,
            12.0,
            if msg.is_unread() { BRAND } else { t.text_muted },
        );

        // Subject row, with flag / attachment / thread markers.
        let mut markers_w = 0.0;
        if msg.flags.flagged {
            markers_w += 20.0;
        }
        if msg.has_attachment() {
            markers_w += 18.0;
        }
        if thread_count.contains_key(id) {
            markers_w += 34.0;
        }
        let subject = text.fit(
            msg.subject_display(),
            13.5,
            r.right() - 14.0 - markers_w - text_x,
        );
        if msg.is_unread() {
            text.draw_bold(p, &subject, text_x, r.y() + 45.0, 13.5, t.text);
        } else {
            text.draw(p, &subject, text_x, r.y() + 45.0, 13.5, t.text_muted);
        }
        let mut mx = r.right() - 14.0;
        if let Some(count) = thread_count.get(id) {
            let label = count.to_string();
            let w = text.width(&label, 11.0) + 14.0;
            pill(
                text,
                p,
                &label,
                mx - w,
                r.y() + 41.0,
                t.control_hover,
                t.text_muted,
            );
            mx -= w + 6.0;
        }
        if msg.has_attachment() {
            icon_clip(p, mx - 6.0, r.y() + 41.0, t.text_faint);
            mx -= 18.0;
        }
        if msg.flags.flagged {
            icon_flag(p, mx - 7.0, r.y() + 41.0, BRAND, true);
        }

        let snippet = text.fit(&msg.snippet(90), 12.5, r.right() - 14.0 - text_x);
        text.draw(
            p,
            &snippet,
            text_x,
            r.y() + 64.0,
            12.5,
            if selected { t.text_muted } else { t.text_faint },
        );
    }
    p.pop_clip();
}

fn draw_reading(app: &App, text: &Text, p: &mut Painter, l: &Layout, _now: i64) {
    let t = &app.theme;
    // Reading pane is always opaque paper (glass = chrome only).
    let bg = if t.is_glass() {
        t.dialog_surface()
    } else if t.kind == ThemeKind::Dark {
        t.surface
    } else {
        t.content
    };
    p.fill_rect(l.reading, bg);

    let Some(msg) = app.selected_message().cloned() else {
        let cx = l.reading.center().x;
        let cy = l.reading.y() + 240.0;
        crab_mark(p, cx, cy, 22.0);
        text.draw_center(
            p,
            "Select a message to read it",
            cx,
            cy + 58.0,
            16.0,
            t.text,
        );
        text.draw_center(
            p,
            "Your mail stays on this device in P1.",
            cx,
            cy + 80.0,
            13.0,
            t.text_muted,
        );
        return;
    };

    let x = l.reading.x() + 28.0;
    let content_w = l.reading.width() - 56.0;
    // Subject (up to two lines).
    let subject_lines = text.wrap(msg.subject_display(), 22.0, content_w);
    let mut y = l.reading.y() + 40.0;
    for line in subject_lines.iter().take(2) {
        text.draw_bold(p, line, x, y, 22.0, t.text);
        y += 28.0;
    }

    // Sender block.
    let meta_y = l.reading.y() + 92.0;
    avatar(text, p, &msg.from, x + 20.0, meta_y + 8.0, 20.0);
    text.draw_bold(
        p,
        &text.fit(&msg.from.display(), 15.0, content_w - 180.0),
        x + 52.0,
        meta_y + 4.0,
        15.0,
        t.text,
    );
    text.draw(
        p,
        &text.fit(&msg.from.email, 12.5, content_w - 180.0),
        x + 52.0,
        meta_y + 23.0,
        12.5,
        t.text_muted,
    );
    text.draw_right(
        p,
        &format_date_full(msg.date_unix),
        l.reading.right() - 28.0,
        meta_y + 4.0,
        12.5,
        t.text_muted,
    );
    let to_label = if msg.to.is_empty() {
        "To: (no recipients)".to_string()
    } else {
        format!(
            "To: {}",
            msg.to
                .iter()
                .map(|a| a.display())
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    text.draw(
        p,
        &text.fit(&to_label, 12.5, content_w - 52.0),
        x + 52.0,
        meta_y + 42.0,
        12.5,
        t.text_muted,
    );
    // Labels.
    let mut lx = x + 52.0 + text.width(&text.fit(&to_label, 12.5, 300.0), 12.5) + 14.0;
    for label in &msg.labels {
        let w = pill(
            text,
            p,
            label,
            lx,
            meta_y + 38.0,
            t.control_hover,
            t.text_muted,
        );
        lx += w + 8.0;
        if lx > l.reading.right() - 80.0 {
            break;
        }
    }

    // Actions.
    let actions = action_rects(l);
    let labels = ["Reply", "Forward", "Flag", "Archive", "Trash"];
    for (i, r) in actions.iter().enumerate() {
        let danger = i == 4;
        let fill = if r.contains(app.hover) {
            t.control_hover
        } else {
            t.control
        };
        p.rounded_rect(*r, 9.0, fill);
        p.border(*r, 9.0, 1.0, t.border);
        let col = if danger { t.danger } else { t.text };
        let icon_cx = r.x() + 20.0;
        let icon_cy = r.center().y;
        match i {
            0 => icon_reply(p, icon_cx, icon_cy, col, false),
            1 => icon_reply(p, icon_cx, icon_cy, col, true),
            2 => icon_flag(
                p,
                icon_cx,
                icon_cy,
                if msg.flags.flagged { BRAND } else { col },
                msg.flags.flagged,
            ),
            3 => icon_archive(p, icon_cx, icon_cy, col),
            _ => icon_trash(p, icon_cx, icon_cy, col),
        }
        text.draw(p, labels[i], r.x() + 36.0, r.center().y + 5.0, 13.5, col);
    }

    // Thread strip.
    let threads = app.store.threads_in_folder(&app.folder_id);
    let thread = threads
        .iter()
        .find(|th| th.message_ids.contains(&msg.id) && th.count() > 1);
    let mut body_top = l.reading.y() + 222.0;
    if let Some(thread) = thread {
        let strip = Rect::new(x, l.reading.y() + 216.0, content_w, 34.0);
        p.rounded_rect(strip, 9.0, t.control);
        p.border(strip, 9.0, 1.0, t.border);
        // Stacked-lines thread glyph.
        for i in 0..3 {
            let ly = strip.center().y - 6.0 + i as f32 * 6.0;
            p.line(
                Point::new(strip.x() + 14.0 + i as f32 * 3.0, ly),
                Point::new(strip.x() + 30.0 + i as f32 * 3.0, ly),
                2.0,
                BRAND,
            );
        }
        let label = format!(
            "Thread - {} messages - {}",
            thread.count(),
            thread.participants.join(", ")
        );
        text.draw(
            p,
            &text.fit(&label, 12.5, content_w - 56.0),
            strip.x() + 44.0,
            strip.center().y + 4.5,
            12.5,
            t.text_muted,
        );
        body_top = strip.bottom() + 22.0;
    }

    p.line(
        Point::new(x, body_top - 12.0),
        Point::new(l.reading.right() - 28.0, body_top - 12.0),
        1.0,
        t.border,
    );

    // Body.
    let lines = text.wrap(&msg.body_text, 14.5, content_w);
    let max_lines = ((l.reading.bottom() - body_top - 84.0) / 21.0)
        .floor()
        .max(0.0) as usize;
    let mut ly = body_top + 8.0;
    for line in lines.iter().take(max_lines) {
        if !line.is_empty() {
            text.draw(p, line, x, ly, 14.5, t.text);
        }
        ly += 21.0;
    }

    // Attachments pinned above the pane bottom.
    if !msg.attachments.is_empty() {
        let mut ay = l.reading.bottom() - 20.0 - msg.attachments.len() as f32 * 58.0;
        for att in &msg.attachments {
            let card = Rect::new(x, ay, content_w.min(420.0), 50.0);
            p.rounded_rect(card, 10.0, t.control);
            p.border(card, 10.0, 1.0, t.border);
            // Document glyph.
            let doc = Rect::new(card.x() + 14.0, card.y() + 10.0, 22.0, 30.0);
            p.rounded_rect(doc, 3.0, BRAND.with_alpha(235));
            text.draw_center(
                p,
                att.filename
                    .rsplit('.')
                    .next()
                    .unwrap_or("")
                    .to_ascii_uppercase()
                    .chars()
                    .take(3)
                    .collect::<String>()
                    .as_str(),
                doc.center().x,
                doc.center().y + 4.0,
                9.5,
                Color::WHITE,
            );
            text.draw_bold(
                p,
                &text.fit(&att.filename, 13.5, card.width() - 70.0),
                card.x() + 48.0,
                card.y() + 22.0,
                13.5,
                t.text,
            );
            text.draw(
                p,
                &format!("{} - {}", att.content_type, att.size_label()),
                card.x() + 48.0,
                card.y() + 40.0,
                12.0,
                t.text_muted,
            );
            ay += 58.0;
        }
    }
}

fn draw_footer(app: &App, text: &Text, p: &mut Painter, l: &Layout) {
    p.fill_rect(l.footer, NAVY_DEEP);
    let left = if app.status.is_empty() {
        {
            let queued = app.store.outbox_queue.len();
            let base = match app.account().map(|a| a.sync_state) {
                Some(SyncState::Connected) => "Connected via IMAP/SMTP over TLS".to_string(),
                Some(SyncState::Offline) | Some(SyncState::OfflineStub) => {
                    "Offline - queued mail will retry".to_string()
                }
                Some(SyncState::Failed) => "Connection failed - mail stays queued".to_string(),
                _ => "Demo mailbox - no account connected - IMAP/SMTP ready when configured"
                    .to_string(),
            };
            if queued > 0 {
                format!("{base} - {queued} queued in Outbox")
            } else {
                base
            }
        }
    } else {
        app.status.clone()
    };
    text.draw(
        p,
        &text.fit(&left, 12.0, l.footer.width() - 340.0),
        20.0,
        l.footer.center().y + 4.0,
        12.0,
        NAVY_MUTED,
    );
    let unread: usize = app
        .display_folders()
        .iter()
        .map(|f| app.store.unread_count(&f.id))
        .sum();
    let right = format!(
        "{} messages - {} unread - {} drafts",
        app.store.messages.len(),
        unread,
        app.store.drafts.len()
    );
    text.draw_right(
        p,
        &right,
        l.footer.right() - 20.0,
        l.footer.center().y + 4.0,
        12.0,
        NAVY_MUTED,
    );
}

fn draw_compose(app: &App, text: &Text, p: &mut Painter, w: f32, h: f32) {
    let t = &app.theme;
    let Some(state) = &app.compose else { return };
    let draft = &state.draft;
    // Dim backdrop; the card itself is opaque in every theme,
    // including Glass (dialog overlays never show content through).
    p.fill_rect(Rect::new(0.0, 0.0, w, h), Color::BLACK.with_alpha(110));
    let card = compose_card(w, h);
    p.shadow(
        card,
        16.0,
        Point::new(0.0, 10.0),
        24.0,
        Color::BLACK.with_alpha(120),
    );
    p.rounded_rect(card, 16.0, t.dialog_surface());
    p.border(card, 16.0, 1.0, t.border);

    crab_mark(p, card.x() + 36.0, card.y() + 34.0, 11.0);
    text.draw_bold(
        p,
        "New message",
        card.x() + 58.0,
        card.y() + 40.0,
        18.0,
        t.text,
    );
    let autosave = draft.autosave_label();
    text.draw_right(
        p,
        &autosave,
        card.right() - 28.0,
        card.y() + 40.0,
        12.5,
        if draft.dirty { BRAND } else { t.text_muted },
    );

    let (fields, buttons) = compose_rects(card);
    let values = [
        draft.to.join(", "),
        draft.cc.join(", "),
        draft.subject.clone(),
        draft.body.clone(),
    ];
    let labels = ["To", "Cc", "Subject", ""];
    let placeholders = [
        "name@example.com",
        "Optional",
        "Subject",
        "Write your message...",
    ];
    for i in 0..4 {
        let r = fields[i];
        let focused = state.field == i;
        p.rounded_rect(r, 10.0, t.dialog_card());
        p.border(
            r,
            10.0,
            if focused { 1.6 } else { 1.0 },
            if focused { BRAND } else { t.border },
        );
        if i < 3 {
            text.draw(
                p,
                labels[i],
                r.x() + 14.0,
                r.center().y + 5.0,
                13.0,
                t.text_muted,
            );
            let vx = r.x() + 72.0;
            if values[i].is_empty() {
                text.draw(
                    p,
                    placeholders[i],
                    vx,
                    r.center().y + 5.0,
                    14.0,
                    t.text_faint,
                );
            } else {
                let shown = text.fit(&values[i], 14.0, r.right() - 16.0 - vx);
                text.draw(p, &shown, vx, r.center().y + 5.0, 14.0, t.text);
                if focused {
                    let cx = vx + text.width(&shown, 14.0) + 2.0;
                    p.line(
                        Point::new(cx, r.center().y - 8.0),
                        Point::new(cx, r.center().y + 8.0),
                        1.6,
                        BRAND,
                    );
                }
            }
        } else {
            // Body, top-aligned, wrapped, clipped to the field.
            p.push_clip(Rect::new(
                r.x() + 4.0,
                r.y() + 4.0,
                r.width() - 8.0,
                r.height() - 8.0,
            ));
            if values[i].trim().is_empty() {
                text.draw(
                    p,
                    placeholders[i],
                    r.x() + 14.0,
                    r.y() + 28.0,
                    14.0,
                    t.text_faint,
                );
            } else {
                let lines = text.wrap(&values[i], 14.0, r.width() - 28.0);
                let max = ((r.height() - 20.0) / 20.0).floor() as usize;
                let start = lines.len().saturating_sub(max.max(1));
                let mut ly = r.y() + 28.0;
                for line in lines.iter().skip(start) {
                    if !line.is_empty() {
                        text.draw(p, line, r.x() + 14.0, ly, 14.0, t.text);
                    }
                    ly += 20.0;
                }
            }
            p.pop_clip();
        }
    }

    // Honest send state + validation, left of the buttons.
    let errors = draft.validate();
    let note = if errors.is_empty() {
        "Queues in Outbox until connected.".to_string()
    } else {
        format!("To queue: {}", errors.join("; "))
    };
    text.draw(
        p,
        &text.fit(&note, 12.0, buttons[1].x() - buttons[0].right() - 24.0),
        buttons[0].right() + 16.0,
        buttons[0].center().y + 4.0,
        12.0,
        t.text_muted,
    );
    button(
        text,
        p,
        buttons[0],
        "Discard",
        t.control,
        t.danger,
        Some(t.border),
        app.hover,
    );
    button(
        text,
        p,
        buttons[1],
        "Save draft",
        t.control,
        t.text,
        Some(t.border),
        app.hover,
    );
    button(
        text,
        p,
        buttons[2],
        "Queue to Outbox",
        BRAND,
        Color::WHITE,
        None,
        app.hover,
    );
}

// ---------- input ----------
fn click(app: &mut App, x: f32, y: f32, w: f32, h: f32) {
    let pt = Point::new(x, y);
    let l = layout(w, h);

    if app.compose.is_some() {
        let card = compose_card(w, h);
        let (fields, buttons) = compose_rects(card);
        for (i, r) in fields.iter().enumerate() {
            if r.contains(pt) {
                if let Some(state) = &mut app.compose {
                    state.field = i;
                }
                return;
            }
        }
        if buttons[0].contains(pt) {
            app.compose = None;
            app.status = "Compose discarded".into();
        } else if buttons[1].contains(pt) {
            app.save_draft_and_close();
        } else if buttons[2].contains(pt) {
            app.queue_compose();
        }
        return;
    }

    for (i, kind) in [ThemeKind::Light, ThemeKind::Dark, ThemeKind::Glass]
        .iter()
        .enumerate()
    {
        if l.theme_btns[i].contains(pt) {
            app.theme = match kind {
                ThemeKind::Light => Theme::light(),
                ThemeKind::Dark => Theme::dark(),
                ThemeKind::Glass => Theme::glass(),
            };
            return;
        }
    }
    if l.new_mail.contains(pt) {
        app.new_mail();
        return;
    }
    if l.search.contains(pt) {
        app.search_focused = true;
        return;
    }
    app.search_focused = false;

    for (folder_id, r) in folder_rows(app, &l) {
        if r.contains(pt) {
            app.select_folder(&folder_id);
            return;
        }
    }
    for (filter, r) in chip_rects(&l) {
        if r.contains(pt) {
            app.filter = filter;
            app.selected = app.visible_ids().first().cloned();
            return;
        }
    }
    for (id, r) in message_rows(app, &l) {
        if r.contains(pt) {
            app.select_message(&id, true);
            return;
        }
    }
    if app.selected_message().is_some() {
        let actions = action_rects(&l);
        for (i, r) in actions.iter().enumerate() {
            if r.contains(pt) {
                match i {
                    0 => app.reply(false),
                    1 => app.reply(true),
                    2 => {
                        if let Some(id) = app.selected.clone() {
                            let now_flagged = app.store.toggle_flag(&id).unwrap_or(false);
                            app.status = if now_flagged {
                                "Flagged".into()
                            } else {
                                "Flag removed".into()
                            };
                            app.save();
                        }
                    }
                    3 => app.archive_selected(),
                    _ => app.trash_selected(),
                }
                return;
            }
        }
    }
}

fn compose_edit(app: &mut App, edit: impl FnOnce(&mut ComposeDraft)) {
    if let Some(state) = &mut app.compose {
        edit(&mut state.draft);
        // Any edit marks the draft dirty with a fresh timestamp.
        let now = now_unix();
        state.draft.updated_unix = now;
        state.draft.revision += 1;
        state.draft.dirty = true;
    }
}

fn handle_text(app: &mut App, s: &str) {
    if app.compose.is_some() {
        let field = app.compose.as_ref().unwrap().field;
        compose_edit(app, |d| match field {
            0 => {
                let mut v = d.to.join(", ");
                v.push_str(s);
                d.to = vec![v];
            }
            1 => {
                let mut v = d.cc.join(", ");
                v.push_str(s);
                d.cc = vec![v];
            }
            2 => d.subject.push_str(s),
            _ => d.body.push_str(s),
        });
    } else {
        app.search_focused = true;
        app.query.push_str(s);
        app.selected = app.visible_ids().first().cloned();
    }
}

fn handle_backspace(app: &mut App) {
    if app.compose.is_some() {
        let field = app.compose.as_ref().unwrap().field;
        compose_edit(app, |d| match field {
            0 => {
                let mut v = d.to.join(", ");
                v.pop();
                d.to = if v.is_empty() { Vec::new() } else { vec![v] };
            }
            1 => {
                let mut v = d.cc.join(", ");
                v.pop();
                d.cc = if v.is_empty() { Vec::new() } else { vec![v] };
            }
            2 => {
                d.subject.pop();
            }
            _ => {
                d.body.pop();
            }
        });
    } else if app.search_focused {
        app.query.pop();
        app.selected = app.visible_ids().first().cloned();
    }
}

fn theme_from(choice: ThemeChoice) -> Theme {
    match choice {
        ThemeChoice::Light => Theme::light(),
        ThemeChoice::Dark => Theme::dark(),
        ThemeChoice::Glass => Theme::glass(),
    }
}

fn print_once() {
    let store = demo_mailbox(now_unix());
    let acc = &store.accounts[0];
    println!(
        "Crabby Mail - {} <{}> - {}",
        acc.display_name,
        acc.email,
        acc.sync_state.label()
    );
    for folder in store.account_folders(&acc.id) {
        println!(
            "  {:<10} {:>3} messages, {} unread",
            folder.name,
            store.folder_messages(&folder.id).len(),
            store.unread_count(&folder.id)
        );
    }
    println!(
        "  {} rules, {} drafts. IMAP implemented: {}; SMTP implemented: {}.",
        store.rules.len(),
        store.drafts.len(),
        IMAP_IMPLEMENTED,
        SMTP_IMPLEMENTED
    );
    println!(
        "  Local store: {}",
        store_path_in(&app_data_dir()).display()
    );
}

fn render_png(app: &mut App, text: &Text, path: &str) {
    let (w, h) = (1280u32, 800u32);
    let mut fb = Framebuffer::new(w, h);
    draw(app, text, &mut fb, w as f32, h as f32, 1.0);
    let png = encode_png_argb(fb.pixels(), w, h);
    if let Some(dir) = std::path::Path::new(path).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    std::fs::write(path, png).expect("write screenshot png");
    println!("rendered {path} ({w}x{h})");
}

fn main() {
    platform::enable_dpi_awareness();
    let args = match parse_args(std::env::args().skip(1)) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("crabby-mail: {e}");
            std::process::exit(2);
        }
    };
    if args.help {
        print!("{HELP}");
        return;
    }
    if args.once {
        print_once();
        return;
    }
    let choice = args
        .theme
        .or_else(|| {
            std::env::var("CRABBY_MAIL_THEME")
                .ok()
                .and_then(|v| parse_theme(&v))
        })
        .unwrap_or(ThemeChoice::Light);
    let text = Text::load();

    let render_path = args
        .render
        .clone()
        .or_else(|| std::env::var("CRABBY_MAIL_RENDER").ok());
    if let Some(path) = render_path {
        // Screenshots always use the fresh labeled demo mailbox so
        // they are deterministic and never show real user mail.
        let mut app = App::new(theme_from(choice), demo_mailbox(now_unix()), false);
        if args.view == ViewChoice::Compose {
            let mut draft = ComposeDraft::new("demo-compose", &app.account_id, now_unix());
            draft.to = vec!["maya@example.com".into()];
            draft.subject = "Re: Crabby suite design review".into();
            draft.body = "Hi Maya,\n\nThe revised spacing spec works. The navy folder pane, paper message list and opaque reading pane give the suite a clear identity, and compose stays readable as an opaque card in Glass.\n\nI will lock these tokens for the remaining suite apps.\n\nThanks,\nDemo User".into();
            draft.mark_saved(now_unix());
            app.open_compose(draft, 3);
        }
        render_png(&mut app, &text, &path);
        return;
    }

    // Real run: load the persisted local store, seeding the demo
    // mailbox on first launch.
    let store_path = store_path_in(&app_data_dir());
    let store = match MailStore::load_from_path(&store_path) {
        Ok(s) if !s.accounts.is_empty() => s,
        _ => {
            let s = demo_mailbox(now_unix());
            let _ = s.save_to_path(&store_path);
            s
        }
    };
    let mut app = App::new(theme_from(choice), store, true);
    if args.view == ViewChoice::Compose {
        app.new_mail();
    }

    let config = WindowConfig {
        title: "Crabby Mail".into(),
        width: 1240,
        height: 780,
    };
    let mut window = match create_window(&config) {
        Ok(w) => w,
        Err(e) => {
            eprintln!("crabby-mail: {e}");
            std::process::exit(1);
        }
    };
    let (mut w, mut h) = window.size();
    loop {
        let mut dirty = true;
        match window.next_event(Duration::from_millis(250)) {
            Some(Event::Close) => break,
            Some(Event::Resize { width, height }) => {
                w = width;
                h = height;
            }
            Some(Event::MouseMove { x, y, .. }) => app.hover = Point::new(x as f32, y as f32),
            Some(Event::MouseDown {
                x,
                y,
                button: MouseButton::Left,
                ..
            }) => click(&mut app, x as f32, y as f32, w as f32, h as f32),
            Some(Event::Wheel { delta_y, .. }) => {
                if app.compose.is_none() {
                    app.move_selection(if delta_y > 0.0 { 1 } else { -1 });
                }
            }
            Some(Event::Text(s)) => handle_text(&mut app, &s),
            Some(Event::Key {
                key,
                pressed: true,
                modifiers,
            }) => match key {
                Key::Escape => {
                    if app.compose.is_some() {
                        app.autosave_compose();
                        app.compose = None;
                        app.status = "Draft autosaved locally".into();
                    } else {
                        app.query.clear();
                        app.search_focused = false;
                        app.selected = app.visible_ids().first().cloned();
                    }
                }
                Key::Backspace => handle_backspace(&mut app),
                Key::Tab => {
                    if let Some(state) = &mut app.compose {
                        state.field = (state.field + 1) % 4;
                    }
                }
                Key::Enter => {
                    if app.compose.is_some() {
                        let field = app.compose.as_ref().unwrap().field;
                        if field == 3 {
                            handle_text(&mut app, "\n");
                        } else if let Some(state) = &mut app.compose {
                            state.field = (state.field + 1) % 4;
                        }
                    }
                }
                Key::Down if app.compose.is_none() => app.move_selection(1),
                Key::Up if app.compose.is_none() => app.move_selection(-1),
                Key::Delete if app.compose.is_none() => app.trash_selected(),
                Key::Char('s') if modifiers.primary() && app.compose.is_some() => {
                    app.save_draft_and_close()
                }
                Key::Char('n') if modifiers.primary() && app.compose.is_none() => app.new_mail(),
                _ => dirty = false,
            },
            _ => {}
        }
        // Autosave after a short typing pause.
        let needs_autosave = app
            .compose
            .as_ref()
            .map(|s| s.draft.should_autosave(now_unix(), 2))
            .unwrap_or(false);
        if needs_autosave {
            app.autosave_compose();
            dirty = true;
        }
        if dirty {
            let scale = window.scale_factor();
            let (pw, ph) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
            let mut fb = Framebuffer::new(pw.max(1), ph.max(1));
            draw(&app, &text, &mut fb, w as f32, h as f32, scale);
            window.present(fb.pixels(), pw, ph);
        }
    }
}
