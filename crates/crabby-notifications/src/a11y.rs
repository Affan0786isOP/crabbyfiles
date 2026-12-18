//! Semantic accessibility tree for the notification center:
//! role/label/state lines a screen-reader bridge (or the agent
//! bus) can consume without pixels. This is the model-level
//! tree; wiring it to a real AT-SPI/UIA/VoiceOver bridge is a
//! platform hard wall recorded in the testing backlog.

use crate::i18n::Locale;
use crate::model::{sanitize_text, Center, FocusMode, DEFAULT_MAX_ITEMS, MAX_ACTIONS};

/// Node cap for the flattened tree (window + switch + bounded
/// items/actions), however the center was built.
pub const MAX_A11Y_NODES: usize = 2 + DEFAULT_MAX_ITEMS * (2 + MAX_ACTIONS);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct A11yNode {
    pub role: &'static str,
    pub label: String,
    pub state: String,
}

impl A11yNode {
    pub fn line(&self) -> String {
        if self.state.is_empty() {
            format!("{}: {}", self.role, self.label)
        } else {
            format!("{}: {} [{}]", self.role, self.label, self.state)
        }
    }
}

/// Tree for the inbox surface at `now_unix`: window, focus
/// switch, then one list item per live notification (newest
/// first as stored) with urgency/read/snoozed state and its
/// action buttons as child button nodes (flattened, indented
/// by the caller via role).
pub fn inbox_tree(center: &Center, now_unix: i64, locale: Locale) -> Vec<A11yNode> {
    let mut out = vec![
        A11yNode {
            role: "window",
            label: locale.t("notifications").into(),
            state: format!("{} {}", center.unread(now_unix), locale.t("unread")),
        },
        A11yNode {
            role: "switch",
            label: locale.t("focus_mode").into(),
            state: match center.effective_focus() {
                FocusMode::Off => locale.t("off"),
                FocusMode::DoNotDisturb => locale.t("do_not_disturb"),
                FocusMode::Focus => locale.t("focus"),
            }
            .into(),
        },
    ];
    for n in center.items().iter().take(DEFAULT_MAX_ITEMS) {
        let mut states = vec![n.urgency.label().to_string()];
        states.push(if n.read { "read" } else { "unread" }.into());
        if n.is_snoozed(now_unix) {
            states.push("snoozed".into());
        }
        out.push(A11yNode {
            role: "listitem",
            label: format!(
                "{}: {}",
                sanitize_text(&n.app_name, 60, false),
                sanitize_text(&n.title, 120, false)
            ),
            state: states.join(", "),
        });
        for a in n.actions.iter().take(MAX_ACTIONS) {
            out.push(A11yNode {
                role: "button",
                label: sanitize_text(&a.label, 40, false),
                state: format!("notification {}", n.id),
            });
        }
        out.push(A11yNode {
            role: "button",
            label: locale.t("dismiss").into(),
            state: format!("notification {}", n.id),
        });
    }
    out
}

pub fn inbox_lines(center: &Center, now_unix: i64, locale: Locale) -> Vec<String> {
    inbox_tree(center, now_unix, locale)
        .iter()
        .map(|n| n.line())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{seed_demo, NewNotification, Urgency};

    #[test]
    fn tree_names_window_focus_and_items_with_state() {
        let mut center = Center::default();
        seed_demo(&mut center, 1_797_372_330);
        center
            .post(
                NewNotification::new("crabby-store", "Crabby Store", "Security update", "act")
                    .urgency(Urgency::Critical)
                    .action("open", "Open Store"),
                1_797_372_330,
            )
            .unwrap();
        let lines = inbox_lines(&center, 1_797_372_330, Locale::En);
        assert!(lines[0].starts_with("window: Notifications"), "{lines:?}");
        assert!(lines[1].starts_with("switch: Focus mode"), "{lines:?}");
        assert!(
            lines
                .iter()
                .any(|l| l.contains("Crabby Store: Security update")
                    && l.contains("Critical")
                    && l.contains("unread")),
            "{lines:?}"
        );
        assert!(lines
            .iter()
            .any(|l| l == "button: Open Store [notification 7]"
                || l.starts_with("button: Open Store")));
        let fr = inbox_lines(&center, 1_797_372_330, Locale::Fr);
        assert!(fr[1].contains("Mode concentration"), "{fr:?}");
    }
}
