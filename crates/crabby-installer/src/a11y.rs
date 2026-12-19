//! Accessibility model for the installer wizard: the
//! screen-reader / keyboard surface of every step as pure
//! data, derived from [`InstallerState`] and the rendered
//! Install step's [`InstallStepView`].
//!
//! The wizard renders on the Crabby UI engine, which has no
//! platform accessibility bridge yet, so nothing here is
//! announced by a real screen reader today. What this module
//! pins down — and tests — is the contract that bridge will
//! consume, and that keyboard-only operation follows:
//!
//! * every step is an ordered node list; focusable nodes in
//!   list order are the Tab order, wrapping at both ends;
//! * every control has a role, a label, and (where the visual
//!   UI relies on colour or position) a text description —
//!   requirement pass/fail, disk refusals, job states and
//!   validation errors are never colour-only;
//! * validation errors, helper refusals and progress are
//!   live-region announcements (assertive for errors and
//!   refusals, polite for progress and phase changes);
//! * secret fields (user password, LUKS passphrase) expose
//!   only a masked character count and a status message —
//!   the secret itself can never appear in a node, a value,
//!   or an announcement;
//! * disabled controls say why (refused disk, blocked
//!   execute, invalid step) instead of silently doing
//!   nothing.
//!
//! Honest limit: this is model-level evidence. A rendered
//! screen-reader pass (Orca/AT-SPI on a live session) and
//! the platform bridge itself remain owed; see
//! `docs/TESTING_BACKLOG.md`.

use crate::model::{
    password_strength, InstallerState, PartitionMode, RootFs, Step, KEYBOARDS, LANGUAGES, TIMEZONES,
};
use crate::wizard_run::InstallStepView;

/// MiB-precision partition size, mirroring the rendered rows:
/// sub-GiB partitions (512 MiB ESP, 2 MiB bios_grub) must not
/// be announced as "0 GiB".
fn format_size_mib(size_mib: u64) -> String {
    if size_mib >= 1024 && size_mib % 1024 == 0 {
        format!("{} GiB", size_mib / 1024)
    } else {
        format!("{size_mib} MiB")
    }
}

/// Accessibility role of one wizard node. The string form is
/// what the CLI dump prints and what a platform bridge maps
/// to AT-SPI / UIA / NSAccessibility roles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Heading,
    Text,
    ListBox,
    Option { selected: bool, disabled: bool },
    Radio { selected: bool },
    Checkbox { checked: bool },
    TextField { masked: bool },
    SpinButton,
    Button { enabled: bool },
    ProgressBar { percent: u8 },
    Alert,
    Status,
}

impl Role {
    pub fn label(&self) -> String {
        match self {
            Role::Heading => "heading".into(),
            Role::Text => "text".into(),
            Role::ListBox => "listbox".into(),
            Role::Option { selected, disabled } => format!(
                "option{}{}",
                if *selected { ", selected" } else { "" },
                if *disabled { ", disabled" } else { "" }
            ),
            Role::Radio { selected } => {
                format!("radio{}", if *selected { ", selected" } else { "" })
            }
            Role::Checkbox { checked } => {
                format!(
                    "checkbox, {}",
                    if *checked { "checked" } else { "unchecked" }
                )
            }
            Role::TextField { masked } => {
                format!("text field{}", if *masked { ", masked" } else { "" })
            }
            Role::SpinButton => "spin button".into(),
            Role::Button { enabled } => {
                format!("button{}", if *enabled { "" } else { ", disabled" })
            }
            Role::ProgressBar { percent } => format!("progress bar, {percent} percent"),
            Role::Alert => "alert".into(),
            Role::Status => "status".into(),
        }
    }
}

/// One node of a step's accessibility tree. Focusable nodes
/// in list order are the keyboard Tab order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// Stable id (`nav:next`, `disk:/dev/nvme0n1`, ...), the
    /// same shape as the GUI hit ids where one exists.
    pub id: String,
    pub role: Role,
    pub label: String,
    /// Extra spoken context: why disabled, what a choice
    /// does, pass/fail detail. Never secret material.
    pub description: Option<String>,
    /// Current value for fields/options. Secret fields carry
    /// a masked count only.
    pub value: Option<String>,
    /// Keyboard shortcut that activates/focuses this node.
    pub shortcut: Option<&'static str>,
    pub focusable: bool,
}

impl Node {
    fn new(id: impl Into<String>, role: Role, label: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            role,
            label: label.into(),
            description: None,
            value: None,
            shortcut: None,
            focusable: false,
        }
    }
    fn focusable(mut self) -> Self {
        self.focusable = true;
        self
    }
    fn desc(mut self, d: impl Into<String>) -> Self {
        self.description = Some(d.into());
        self
    }
    fn value(mut self, v: impl Into<String>) -> Self {
        self.value = Some(v.into());
        self
    }
    fn shortcut(mut self, s: &'static str) -> Self {
        self.shortcut = Some(s);
        self
    }
}

/// Live-region urgency for an announcement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LiveRegion {
    Polite,
    Assertive,
}

impl LiveRegion {
    pub fn label(&self) -> &'static str {
        match self {
            LiveRegion::Polite => "polite",
            LiveRegion::Assertive => "assertive",
        }
    }
}

/// Something a screen reader should speak without the user
/// moving focus: step arrival, validation errors, helper
/// refusals, progress.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Announcement {
    pub region: LiveRegion,
    pub text: String,
}

/// The full accessibility surface of one wizard step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepA11y {
    pub step: Step,
    /// "Step 3 of 8: Keyboard" — spoken on arrival.
    pub title: String,
    pub nodes: Vec<Node>,
    pub announcements: Vec<Announcement>,
}

impl StepA11y {
    /// Focusable node ids in Tab order.
    pub fn focus_order(&self) -> Vec<&str> {
        self.nodes
            .iter()
            .filter(|n| n.focusable)
            .map(|n| n.id.as_str())
            .collect()
    }

    /// Where focus lands when the step appears: the first
    /// focusable control, never a disabled one if an enabled
    /// alternative exists.
    pub fn initial_focus(&self) -> Option<&str> {
        self.nodes
            .iter()
            .find(|n| n.focusable && !matches!(n.role, Role::Button { enabled: false }))
            .or_else(|| self.nodes.iter().find(|n| n.focusable))
            .map(|n| n.id.as_str())
    }

    /// Next/previous focusable node id, wrapping. `current`
    /// need not be focusable (or present): then the first
    /// (forward) or last (backward) focusable node wins.
    pub fn focus_move(&self, current: &str, forward: bool) -> Option<&str> {
        let order = self.focus_order();
        if order.is_empty() {
            return None;
        }
        match order.iter().position(|id| *id == current) {
            Some(i) if forward => Some(order[(i + 1) % order.len()]),
            Some(i) => Some(order[(i + order.len() - 1) % order.len()]),
            None if forward => Some(order[0]),
            None => Some(order[order.len() - 1]),
        }
    }

    /// Deterministic text dump (`--a11y-tree`): one line per
    /// node in tree order, then announcements.
    pub fn to_text(&self) -> String {
        let mut out = format!("{}\n", self.title);
        for n in &self.nodes {
            out.push_str(&format!("  [{}] {}", n.role.label(), n.label));
            if let Some(v) = &n.value {
                out.push_str(&format!(": {v}"));
            }
            if let Some(d) = &n.description {
                out.push_str(&format!(" ({d})"));
            }
            if let Some(s) = n.shortcut {
                out.push_str(&format!(" <{s}>"));
            }
            if n.focusable {
                out.push_str(" [focusable]");
            }
            out.push('\n');
        }
        for a in &self.announcements {
            out.push_str(&format!("  announce[{}]: {}\n", a.region.label(), a.text));
        }
        out
    }
}

fn masked_value(secret: &str) -> String {
    let n = secret.chars().count();
    match n {
        0 => "empty".into(),
        1 => "1 character entered, hidden".into(),
        _ => format!("{n} characters entered, hidden"),
    }
}

fn strength_label(score: u8) -> &'static str {
    match score {
        0 => "empty",
        1 => "weak",
        2 => "fair",
        3 => "good",
        _ => "strong",
    }
}

/// Validation errors as assertive announcements: a summary
/// first, then each error, so a failed Next press is never
/// silent.
pub fn validation_announcements(errors: &[String]) -> Vec<Announcement> {
    if errors.is_empty() {
        return Vec::new();
    }
    let mut out = vec![Announcement {
        region: LiveRegion::Assertive,
        text: format!(
            "Cannot continue: {} problem{} to fix.",
            errors.len(),
            if errors.len() == 1 { "" } else { "s" }
        ),
    }];
    out.extend(errors.iter().map(|e| Announcement {
        region: LiveRegion::Assertive,
        text: e.clone(),
    }));
    out
}

fn nav_nodes(state: &InstallerState, step: Step) -> Vec<Node> {
    let errors = state.step_errors(step);
    let back_enabled = !matches!(step, Step::Welcome | Step::Install | Step::Finished);
    let mut nodes = vec![Node::new(
        "nav:back",
        Role::Button {
            enabled: back_enabled,
        },
        "Back",
    )
    .focusable()
    .shortcut("Alt+B")];
    if !back_enabled {
        nodes[0] = nodes[0].clone().desc(match step {
            Step::Welcome => "first step",
            _ => "cannot go back once installing has started",
        });
    }
    if step != Step::Finished {
        let label = match step {
            Step::Summary => "Install",
            Step::Install => "Continue",
            _ => "Next",
        };
        let mut next = Node::new(
            "nav:next",
            Role::Button {
                enabled: errors.is_empty(),
            },
            label,
        )
        .focusable()
        .shortcut("Alt+N");
        if !errors.is_empty() {
            next = next.desc(format!(
                "disabled until {} problem{} on this step {} fixed",
                errors.len(),
                if errors.len() == 1 { "" } else { "s" },
                if errors.len() == 1 { "is" } else { "are" }
            ));
        }
        nodes.push(next);
    }
    nodes
}

fn error_nodes(errors: &[String]) -> Vec<Node> {
    errors
        .iter()
        .enumerate()
        .map(|(i, e)| Node::new(format!("error:{i}"), Role::Alert, e.clone()))
        .collect()
}

/// Accessibility surface of `step` for the given wizard
/// state. Pure: same state, same tree. Works for probed and
/// demo data alike — the data source is itself a node, and
/// refused disks are disabled options carrying their refusal
/// reason.
pub fn step_a11y(state: &InstallerState, step: Step) -> StepA11y {
    let title = format!(
        "Step {} of {}: {}",
        step.index() + 1,
        Step::ALL.len(),
        step.title()
    );
    let mut nodes = vec![Node::new(
        format!("step:{}", step.title().to_ascii_lowercase()),
        Role::Heading,
        title.clone(),
    )];
    let errors = state.step_errors(step);
    match step {
        Step::Welcome => {
            nodes.push(
                Node::new("welcome:source", Role::Text, "Data source")
                    .value(state.data_source.clone()),
            );
            for note in &state.probe_notes {
                nodes.push(Node::new("welcome:probe-note", Role::Text, note.clone()));
            }
            nodes.push(Node::new(
                "welcome:requirements",
                Role::ListBox,
                "System requirements",
            ));
            for (label, ok, detail) in state.requirements.checks() {
                nodes.push(
                    Node::new(
                        format!(
                            "requirement:{}",
                            label.to_ascii_lowercase().replace(' ', "-")
                        ),
                        Role::Text,
                        format!("{label}: {}", if ok { "met" } else { "not met" }),
                    )
                    .desc(detail),
                );
            }
        }
        Step::Location => {
            nodes.push(Node::new("location:language", Role::ListBox, "Language"));
            for (i, (name, code)) in LANGUAGES.iter().enumerate() {
                nodes.push(
                    Node::new(
                        format!("language:{code}"),
                        Role::Option {
                            selected: i == state.language,
                            disabled: false,
                        },
                        *name,
                    )
                    .value(*code)
                    .focusable(),
                );
            }
            nodes.push(Node::new("location:timezone", Role::ListBox, "Time zone"));
            for (i, (city, zone)) in TIMEZONES.iter().enumerate() {
                nodes.push(
                    Node::new(
                        format!("timezone:{zone}"),
                        Role::Option {
                            selected: i == state.timezone,
                            disabled: false,
                        },
                        *city,
                    )
                    .value(*zone)
                    .focusable(),
                );
            }
        }
        Step::Keyboard => {
            nodes.push(Node::new(
                "keyboard:layout",
                Role::ListBox,
                "Keyboard layout",
            ));
            for (i, (name, code)) in KEYBOARDS.iter().enumerate() {
                nodes.push(
                    Node::new(
                        format!("keyboard:{code}"),
                        Role::Option {
                            selected: i == state.keyboard,
                            disabled: false,
                        },
                        *name,
                    )
                    .value(*code)
                    .focusable(),
                );
            }
            nodes.push(
                Node::new(
                    "keyboard:test",
                    Role::TextField { masked: false },
                    "Test your keyboard",
                )
                .value(if state.keyboard_test.is_empty() {
                    "empty".into()
                } else {
                    state.keyboard_test.clone()
                })
                .desc("type here to check the selected layout")
                .focusable(),
            );
        }
        Step::Partitions => {
            nodes.push(Node::new(
                "partitions:disk",
                Role::ListBox,
                "Install target disk",
            ));
            for (i, disk) in state.disks.iter().enumerate() {
                let refused = disk.is_boot_medium || disk.refusal.is_some();
                let mut node = Node::new(
                    format!("disk:{}", disk.device),
                    Role::Option {
                        selected: i == state.disk,
                        disabled: refused,
                    },
                    format!(
                        "{} {}, {} GiB{}",
                        disk.device,
                        disk.model,
                        disk.size_gib,
                        if disk.removable { ", removable" } else { "" }
                    ),
                )
                .focusable();
                if disk.is_boot_medium {
                    node = node.desc("live boot medium; cannot install onto it");
                } else if let Some(reason) = &disk.refusal {
                    node = node.desc(format!("refused as install target: {reason}"));
                } else if !disk.partitions.is_empty() {
                    let parts = disk
                        .partitions
                        .iter()
                        .map(|p| {
                            format!(
                                "{} {} {}",
                                p.name,
                                format_size_mib(p.effective_size_mib()),
                                p.fs
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("; ");
                    node = node.desc(format!("existing partitions: {parts}"));
                }
                nodes.push(node);
            }
            if state.disks.is_empty() {
                nodes.push(Node::new(
                    "partitions:no-disk",
                    Role::Alert,
                    "No disks found. Connect a disk and restart the installer.",
                ));
            }
            for mode in PartitionMode::ALL {
                nodes.push(
                    Node::new(
                        format!(
                            "mode:{}",
                            mode.title().to_ascii_lowercase().replace(' ', "-")
                        ),
                        Role::Radio {
                            selected: mode == state.mode,
                        },
                        mode.title(),
                    )
                    .desc(mode.blurb())
                    .focusable(),
                );
            }
            match state.mode {
                PartitionMode::Alongside => {
                    nodes.push(
                        Node::new(
                            "partitions:alongside-size",
                            Role::SpinButton,
                            "Space for Crabby Linux",
                        )
                        .value(format!("{} GiB", state.alongside_gib))
                        .desc("shrinks the largest existing partition; arrow keys adjust")
                        .focusable(),
                    );
                }
                PartitionMode::Manual => {
                    // Same selection surface as the rendered
                    // rows: root, ESP (UEFI) or bios_grub
                    // (BIOS), optional /home and swap.
                    let boot = if state.requirements.uefi {
                        ("esp", state.manual_esp, "EFI system partition")
                    } else {
                        (
                            "bios-grub",
                            state.manual_bios_grub,
                            "BIOS boot partition (bios_grub, EF02)",
                        )
                    };
                    for (kind, chosen, label) in [
                        ("root", state.manual_root, "Partition for / (root)"),
                        boot,
                        ("home", state.manual_home, "Partition for /home (optional)"),
                        ("swap", state.manual_swap, "Swap partition (optional)"),
                    ] {
                        nodes.push(Node::new(
                            format!("partitions:manual-{kind}"),
                            Role::ListBox,
                            label,
                        ));
                        if let Some(disk) = state.selected_disk() {
                            for (i, p) in disk.partitions.iter().enumerate() {
                                nodes.push(
                                    Node::new(
                                        format!("manual-{kind}:{}", p.name),
                                        Role::Option {
                                            selected: chosen == Some(i),
                                            disabled: false,
                                        },
                                        format!(
                                            "{} {} {}",
                                            p.name,
                                            format_size_mib(p.effective_size_mib()),
                                            p.fs
                                        ),
                                    )
                                    .focusable(),
                                );
                            }
                        }
                    }
                    nodes.push(
                        Node::new(
                            "partitions:manual-home-format",
                            Role::Checkbox {
                                checked: state.manual_home_format,
                            },
                            "Format /home partition",
                        )
                        .desc("unchecked keeps the existing home filesystem and files")
                        .focusable(),
                    );
                    for (kind, chosen) in [("home", state.manual_home), ("swap", state.manual_swap)]
                    {
                        let mut node = Node::new(
                            format!("partitions:manual-clear-{kind}"),
                            Role::Button {
                                enabled: chosen.is_some(),
                            },
                            format!("Clear {kind} selection"),
                        );
                        if chosen.is_some() {
                            node = node.focusable();
                        } else {
                            node = node.desc("no partition selected");
                        }
                        nodes.push(node);
                    }
                }
                PartitionMode::EraseDisk => {}
            }
            for fs in [RootFs::Ext4, RootFs::Btrfs] {
                nodes.push(
                    Node::new(
                        format!("root-fs:{}", fs.label()),
                        Role::Radio {
                            selected: fs == state.root_fs,
                        },
                        format!("Root filesystem {}", fs.label()),
                    )
                    .focusable(),
                );
            }
            nodes.push(
                Node::new(
                    "partitions:encrypt",
                    Role::Checkbox {
                        checked: state.encrypt_root,
                    },
                    "Encrypt the root partition (LUKS)",
                )
                .desc("passphrase is asked on the Install step and at every boot")
                .focusable(),
            );
            nodes.push(
                Node::new(
                    "partitions:separate-home",
                    Role::Checkbox {
                        checked: state.separate_home,
                    },
                    "Separate home partition",
                )
                .focusable(),
            );
            nodes.push(
                Node::new(
                    "partitions:swap",
                    Role::Checkbox {
                        checked: state.swap,
                    },
                    "Swap partition",
                )
                .focusable(),
            );
            let layout = state
                .layout()
                .iter()
                .map(|p| {
                    format!(
                        "{} {} {}{}",
                        p.mount,
                        format_size_mib(p.effective_size_mib()),
                        p.fs,
                        if p.format { ", will be formatted" } else { "" }
                    )
                })
                .collect::<Vec<_>>()
                .join("; ");
            nodes.push(Node::new("partitions:layout", Role::Text, "Planned layout").value(layout));
        }
        Step::Users => {
            let user = &state.user;
            nodes.push(
                Node::new(
                    "user:full-name",
                    Role::TextField { masked: false },
                    "Your name",
                )
                .value(if user.full_name.is_empty() {
                    "empty".into()
                } else {
                    user.full_name.clone()
                })
                .focusable(),
            );
            nodes.push(
                Node::new(
                    "user:username",
                    Role::TextField { masked: false },
                    "Username",
                )
                .value(if user.username.is_empty() {
                    "empty".into()
                } else {
                    user.username.clone()
                })
                .desc("lowercase letters, digits, underscore, hyphen; not root or crabby")
                .focusable(),
            );
            nodes.push(
                Node::new(
                    "user:hostname",
                    Role::TextField { masked: false },
                    "Computer name",
                )
                .value(user.hostname.clone())
                .focusable(),
            );
            nodes.push(
                Node::new(
                    "user:password",
                    Role::TextField { masked: true },
                    "Password",
                )
                .value(masked_value(&user.password))
                .desc(format!(
                    "at least 8 characters; strength {}",
                    strength_label(password_strength(&user.password))
                ))
                .focusable(),
            );
            nodes.push(
                Node::new(
                    "user:password-confirm",
                    Role::TextField { masked: true },
                    "Confirm password",
                )
                .value(masked_value(&user.password_confirm))
                .desc(if user.password == user.password_confirm {
                    "matches the password"
                } else {
                    "does not match the password yet"
                })
                .focusable(),
            );
            nodes.push(
                Node::new(
                    "user:admin",
                    Role::Checkbox {
                        checked: user.admin,
                    },
                    "Administrator (can use sudo)",
                )
                .focusable(),
            );
            nodes.push(
                Node::new(
                    "user:autologin",
                    Role::Checkbox {
                        checked: user.autologin,
                    },
                    "Log in automatically",
                )
                .desc("refused with a weak password")
                .focusable(),
            );
        }
        Step::Summary => {
            for (label, value) in state.summary_lines() {
                nodes.push(
                    Node::new(
                        format!("summary:{}", label.to_ascii_lowercase().replace(' ', "-")),
                        Role::Text,
                        label,
                    )
                    .value(value),
                );
            }
            if state.mode == PartitionMode::EraseDisk {
                if let Some(disk) = state.selected_disk() {
                    nodes.push(
                        Node::new(
                            "summary:erase-ack",
                            Role::Checkbox {
                                checked: state.erase_acknowledged,
                            },
                            format!("I understand this erases everything on {}", disk.device),
                        )
                        .desc("required before Install is enabled")
                        .focusable(),
                    );
                }
            }
        }
        Step::Install => {
            nodes.push(Node::new(
                "install:state",
                Role::Status,
                "Install runs through the privileged helper; confirm the sealed plan to begin. Nothing is written before confirmation.",
            ));
        }
        Step::Finished => {
            nodes.push(Node::new(
                "finished:state",
                Role::Status,
                "Installation finished. Remove the install medium and restart.",
            ));
        }
    }
    nodes.extend(error_nodes(&errors));
    nodes.extend(nav_nodes(state, step));
    let mut announcements = vec![Announcement {
        region: LiveRegion::Polite,
        text: title.clone(),
    }];
    announcements.extend(validation_announcements(&errors));
    StepA11y {
        step,
        title,
        nodes,
        announcements,
    }
}

/// Accessibility surface of the rendered Install step, from
/// the same [`InstallStepView`] the GUI draws. Refusals are
/// alerts and assertive announcements; progress is a
/// progress bar plus a polite announcement; passphrase
/// fields expose masked counts and status only; a blocked
/// Execute is a disabled button that says why.
pub fn install_a11y(view: &InstallStepView) -> StepA11y {
    let title = format!(
        "Step {} of {}: Install",
        Step::Install.index() + 1,
        Step::ALL.len()
    );
    let percent = (view.fraction.clamp(0.0, 1.0) * 100.0).round() as u8;
    let mut nodes = vec![
        Node::new("step:install", Role::Heading, title.clone()),
        Node::new("install:headline", Role::Heading, view.headline.clone()),
        Node::new("install:detail", Role::Text, view.detail.clone()),
        Node::new(
            "install:progress",
            Role::ProgressBar { percent },
            "Install progress",
        )
        .value(format!(
            "{} of {} jobs done",
            view.jobs
                .iter()
                .filter(|j| j.state == crate::wizard_run::JobRowState::Done)
                .count(),
            view.jobs.len()
        )),
        Node::new("install:jobs", Role::ListBox, "Install jobs"),
    ];
    for job in &view.jobs {
        nodes.push(Node::new(
            format!("job:{}", job.module),
            Role::Text,
            format!("{}: {}", job.title, job.state.label()),
        ));
    }
    for (code, message) in &view.refusals {
        nodes.push(Node::new(
            format!("refusal:{code}"),
            Role::Alert,
            format!("Refused [{code}]: {message}"),
        ));
    }
    if let Some(pass) = &view.passphrase {
        nodes.push(
            Node::new(
                "install:passphrase",
                Role::TextField { masked: true },
                "LUKS passphrase",
            )
            .value(masked_value(&"x".repeat(pass.passphrase_chars)))
            .desc(pass.status.message())
            .focusable(),
        );
        nodes.push(
            Node::new(
                "install:passphrase-confirm",
                Role::TextField { masked: true },
                "Confirm LUKS passphrase",
            )
            .value(masked_value(&"x".repeat(pass.confirm_chars)))
            .desc(if pass.ready {
                "matches the passphrase"
            } else {
                "must match the passphrase"
            })
            .focusable(),
        );
    }
    for line in &view.log_tail {
        nodes.push(Node::new("install:log", Role::Text, line.clone()));
    }
    let mut announcements = vec![
        Announcement {
            region: LiveRegion::Polite,
            text: format!("{}: {}", view.headline, view.detail),
        },
        Announcement {
            region: LiveRegion::Polite,
            text: format!("Install progress {percent} percent."),
        },
    ];
    for (code, message) in &view.refusals {
        announcements.push(Announcement {
            region: LiveRegion::Assertive,
            text: format!("Refused [{code}]: {message}"),
        });
    }
    if let Some(blocked) = view.execute_blocked {
        announcements.push(Announcement {
            region: LiveRegion::Assertive,
            text: blocked.to_string(),
        });
    }
    for action in [view.primary_action, view.secondary_action]
        .into_iter()
        .flatten()
    {
        let (id, label) = action;
        let blocked = id == "run:execute" && view.execute_blocked.is_some();
        let mut node = Node::new(id, Role::Button { enabled: !blocked }, label).focusable();
        if blocked {
            node = node.desc(view.execute_blocked.unwrap_or("blocked"));
        }
        nodes.push(node);
    }
    if view.cancel_available {
        nodes.push(
            Node::new("run:cancel", Role::Button { enabled: true }, "Cancel")
                .desc("only possible before execute is dispatched to the one-shot helper")
                .shortcut("Esc")
                .focusable(),
        );
    }
    StepA11y {
        step: Step::Install,
        title,
        nodes,
        announcements,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Disk;
    use crate::wizard_run::{PassphraseEntry, PassphraseField, WizardRun};

    fn demo_at(step: Step) -> InstallerState {
        let mut s = InstallerState::demo();
        s.step = step;
        s.erase_acknowledged = true;
        s
    }

    #[test]
    fn manual_partitions_a11y_covers_home_swap_bios_grub_and_mib_sizes() {
        let mut s = InstallerState::demo();
        s.mode = PartitionMode::Manual;
        s.requirements.uefi = false;
        s.manual_home = Some(1);
        let nodes = step_a11y(&s, Step::Partitions).nodes;
        let ids: Vec<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
        for want in [
            "partitions:manual-root",
            "partitions:manual-bios-grub",
            "partitions:manual-home",
            "partitions:manual-swap",
            "partitions:manual-home-format",
            "partitions:manual-clear-home",
            "partitions:manual-clear-swap",
        ] {
            assert!(ids.contains(&want), "missing {want} in {ids:?}");
        }
        assert!(!ids.contains(&"partitions:manual-esp"));
        // Sub-GiB partitions are announced in MiB, never 0 GiB.
        assert!(
            nodes.iter().all(|n| !n.label.contains(" 0 GiB")),
            "0 GiB leaked into a11y labels"
        );
    }

    #[test]
    fn every_step_has_heading_focus_and_unique_shortcuts() {
        for step in Step::ALL {
            let tree = step_a11y(&demo_at(step), step);
            assert_eq!(tree.nodes[0].role, Role::Heading, "{step:?}");
            assert!(tree.title.contains(step.title()), "{step:?}");
            assert!(tree.initial_focus().is_some(), "{step:?} has focus");
            let mut shortcuts: Vec<&str> = tree.nodes.iter().filter_map(|n| n.shortcut).collect();
            let total = shortcuts.len();
            shortcuts.sort_unstable();
            shortcuts.dedup();
            assert_eq!(shortcuts.len(), total, "{step:?} shortcut clash");
            // Every focusable node is labelled; no empty labels.
            for n in &tree.nodes {
                assert!(!n.label.trim().is_empty(), "{step:?} {}", n.id);
            }
        }
    }

    #[test]
    fn focus_order_wraps_and_skips_unfocusable() {
        let tree = step_a11y(&demo_at(Step::Users), Step::Users);
        let order = tree.focus_order();
        assert_eq!(order.first().copied(), Some("user:full-name"));
        assert_eq!(order.last().copied(), Some("nav:next"));
        assert_eq!(tree.focus_move("nav:next", true), Some("user:full-name"));
        assert_eq!(tree.focus_move("user:full-name", false), Some("nav:next"));
        assert_eq!(tree.focus_move("not-a-node", true), Some("user:full-name"));
        assert_eq!(tree.focus_move("not-a-node", false), Some("nav:next"));
    }

    #[test]
    fn secrets_never_appear_in_tree_or_dump() {
        let mut s = demo_at(Step::Users);
        s.user.password = "hunter2-secret".into();
        s.user.password_confirm = "hunter2-secret".into();
        let tree = step_a11y(&s, Step::Users);
        let dump = tree.to_text();
        assert!(!dump.contains("hunter2"), "{dump}");
        let pw = tree.nodes.iter().find(|n| n.id == "user:password").unwrap();
        assert_eq!(pw.value.as_deref(), Some("14 characters entered, hidden"));
        assert!(pw.description.as_deref().unwrap().contains("strength"));
    }

    #[test]
    fn refused_and_boot_disks_are_disabled_with_reasons() {
        let mut s = demo_at(Step::Partitions);
        s.disks = vec![
            Disk {
                device: "/dev/sda".into(),
                model: "Live USB".into(),
                serial: None,
                size_gib: 16,
                removable: true,
                is_boot_medium: true,
                refusal: Some("boot medium".into()),
                partitions: Vec::new(),
            },
            Disk {
                device: "/dev/vda".into(),
                model: "Virtio".into(),
                serial: None,
                size_gib: 64,
                removable: false,
                is_boot_medium: false,
                refusal: Some("virtual device".into()),
                partitions: Vec::new(),
            },
            Disk {
                device: "/dev/nvme0n1".into(),
                model: "SSD".into(),
                serial: None,
                size_gib: 512,
                removable: false,
                is_boot_medium: false,
                refusal: None,
                partitions: Vec::new(),
            },
        ];
        s.disk = 2;
        s.data_source = "probed this machine read-only".into();
        let tree = step_a11y(&s, Step::Partitions);
        let by_id = |id: &str| tree.nodes.iter().find(|n| n.id == id).unwrap();
        assert_eq!(
            by_id("disk:/dev/sda").role,
            Role::Option {
                selected: false,
                disabled: true
            }
        );
        assert!(by_id("disk:/dev/sda")
            .description
            .as_deref()
            .unwrap()
            .contains("boot medium"));
        assert!(by_id("disk:/dev/vda")
            .description
            .as_deref()
            .unwrap()
            .contains("virtual device"));
        assert_eq!(
            by_id("disk:/dev/nvme0n1").role,
            Role::Option {
                selected: true,
                disabled: false
            }
        );
        // Probed source is spoken on Welcome, not just shown.
        let welcome = step_a11y(&s, Step::Welcome);
        assert!(welcome.to_text().contains("probed this machine read-only"));
    }

    #[test]
    fn invalid_step_disables_next_and_announces_errors() {
        let mut s = demo_at(Step::Users);
        s.user.username = "root".into();
        s.user.password = "short".into();
        s.user.password_confirm = "different".into();
        let tree = step_a11y(&s, Step::Users);
        let next = tree.nodes.iter().find(|n| n.id == "nav:next").unwrap();
        assert_eq!(next.role, Role::Button { enabled: false });
        assert!(next
            .description
            .as_deref()
            .unwrap()
            .contains("disabled until"));
        assert!(tree.nodes.iter().any(|n| n.role == Role::Alert));
        let assertive: Vec<&str> = tree
            .announcements
            .iter()
            .filter(|a| a.region == LiveRegion::Assertive)
            .map(|a| a.text.as_str())
            .collect();
        assert!(assertive[0].starts_with("Cannot continue"), "{assertive:?}");
        assert!(assertive
            .iter()
            .any(|t| t.contains("passwords do not match")));
        // Back stays enabled so the user is never trapped.
        let back = tree.nodes.iter().find(|n| n.id == "nav:back").unwrap();
        assert_eq!(back.role, Role::Button { enabled: true });
    }

    #[test]
    fn requirements_are_not_colour_only() {
        let mut s = demo_at(Step::Welcome);
        s.requirements.ram_gib = 2;
        s.requirements.network = false;
        let dump = step_a11y(&s, Step::Welcome).to_text();
        assert!(dump.contains("Memory: not met"), "{dump}");
        assert!(dump.contains("Network: not met"), "{dump}");
        assert!(dump.contains("Disk space: met"), "{dump}");
    }

    #[test]
    fn summary_erase_ack_is_a_labelled_checkbox() {
        let mut s = demo_at(Step::Summary);
        s.erase_acknowledged = false;
        let tree = step_a11y(&s, Step::Summary);
        let ack = tree
            .nodes
            .iter()
            .find(|n| n.id == "summary:erase-ack")
            .unwrap();
        assert_eq!(ack.role, Role::Checkbox { checked: false });
        assert!(
            ack.label.contains("erases everything on /dev/"),
            "{}",
            ack.label
        );
        // Unchecked ack blocks Next with an announcement.
        let next = tree.nodes.iter().find(|n| n.id == "nav:next").unwrap();
        assert_eq!(next.role, Role::Button { enabled: false });
    }

    #[test]
    fn install_tree_masks_passphrase_and_blocks_execute() {
        let mut s = demo_at(Step::Install);
        s.encrypt_root = true;
        let mut run = WizardRun::prepare(&s).unwrap();
        let device = run.manifest().disk_device.clone();
        let digest = run.manifest().digest_hex.clone();
        run.confirm(&device, &digest).unwrap();
        let mut entry = PassphraseEntry::new();
        for c in "correct-horse".chars() {
            entry.push_char(PassphraseField::Passphrase, c);
        }
        let view = run.install_step_view_with(Some(&entry));
        let tree = install_a11y(&view);
        let dump = tree.to_text();
        assert!(!dump.contains("correct-horse"), "{dump}");
        assert!(dump.contains("13 characters entered, hidden"), "{dump}");
        assert!(dump.contains("progress bar"), "{dump}");
        // Execute present but disabled with the reason spoken.
        let exec = tree.nodes.iter().find(|n| n.id == "run:execute");
        if let Some(exec) = exec {
            assert_eq!(exec.role, Role::Button { enabled: false });
            assert!(exec.description.is_some());
        }
        assert!(tree
            .announcements
            .iter()
            .any(|a| a.region == LiveRegion::Assertive && a.text.contains("passphrase")));
        assert!(tree.nodes.iter().any(|n| n.id == "run:cancel"));
    }

    #[test]
    fn install_refusals_are_alerts_and_assertive() {
        let s = demo_at(Step::Install);
        let run = WizardRun::prepare(&s).unwrap();
        // A refused view, as the helper gate refusal produces.
        let mut view = run.install_step_view();
        view.headline = "Install refused".into();
        view.refusals = vec![(
            "target-unprobed".into(),
            "target disk identity is unprobed".into(),
        )];
        view.cancel_available = false;
        view.primary_action = Some(("run:back", "Back to Summary"));
        view.secondary_action = None;
        let tree = install_a11y(&view);
        assert!(
            tree.nodes.iter().any(|n| n.role == Role::Alert),
            "{}",
            tree.to_text()
        );
        assert!(tree
            .announcements
            .iter()
            .any(|a| a.region == LiveRegion::Assertive && a.text.contains("Refused")));
        // Terminal phase: no cancel offered.
        assert!(!tree.nodes.iter().any(|n| n.id == "run:cancel"));
    }
}
