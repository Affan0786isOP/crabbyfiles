//! Real, read-only discovery for the greeter preview:
//!
//! - Login users from `/etc/passwd`, filtered the way display
//!   managers filter them (uid in the human range, a real login
//!   shell, not a system account). `/etc/shadow` is never read —
//!   this crate has no business near credential material.
//! - Desktop sessions from the XDG session directories
//!   (`/usr/share/wayland-sessions`, `/usr/share/xsessions`, plus
//!   `/usr/local/share/...` variants): each `*.desktop` file's
//!   `[Desktop Entry]` `Name`/`Exec`/`NoDisplay`/`Hidden`.
//!   `Exec` is kept as model text only and never executed.
//!
//! Both parsers are pure functions over text / directory listings
//! so they are unit-tested without touching the host. When
//! discovery finds nothing, callers fall back to the labelled
//! sample data in `model` and say so in the window.

use std::path::{Path, PathBuf};

use crate::model::{DesktopSession, LoginUser, SessionKind};

/// Human uid range, matching the usual `UID_MIN`/`UID_MAX`
/// defaults in `/etc/login.defs` (1000..60000). `nobody` (65534)
/// and system accounts fall outside it.
pub const UID_MIN: u32 = 1000;
pub const UID_MAX: u32 = 60000;

fn is_login_shell(shell: &str) -> bool {
    let base = shell.rsplit('/').next().unwrap_or(shell);
    !matches!(
        base,
        "nologin" | "false" | "sync" | "halt" | "shutdown" | ""
    ) && shell.starts_with('/')
}

/// Parse `/etc/passwd` content into greeter-visible users.
/// Fields: name:passwd:uid:gid:gecos:home:shell. The display name
/// is the first GECOS subfield, falling back to the username.
/// Home directories are deliberately not retained or shown.
pub fn parse_passwd(content: &str) -> Vec<LoginUser> {
    let mut users = Vec::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split(':').collect();
        if f.len() < 7 {
            continue;
        }
        let username = f[0].trim();
        let Ok(uid) = f[2].trim().parse::<u32>() else {
            continue;
        };
        let shell = f[6].trim();
        if username.is_empty() || !(UID_MIN..UID_MAX).contains(&uid) || !is_login_shell(shell) {
            continue;
        }
        if users.iter().any(|u: &LoginUser| u.username == username) {
            continue;
        }
        let gecos_name = f[4].split(',').next().unwrap_or("").trim();
        let display = if gecos_name.is_empty() {
            username
        } else {
            gecos_name
        };
        users.push(LoginUser::new(
            username,
            display,
            uid,
            shell,
            format!("uid {uid} · {shell}"),
            false,
        ));
    }
    users.sort_by(|a, b| a.uid.cmp(&b.uid).then(a.username.cmp(&b.username)));
    users
}

/// Read the real `/etc/passwd` (Unix). Returns the users plus an
/// honest source label for the UI.
pub fn discover_users() -> (Vec<LoginUser>, String) {
    #[cfg(unix)]
    {
        match std::fs::read_to_string("/etc/passwd") {
            Ok(content) => {
                let users = parse_passwd(&content);
                let label = format!("/etc/passwd: {} login user(s) after filtering", users.len());
                return (users, label);
            }
            Err(e) => return (Vec::new(), format!("/etc/passwd unreadable: {e}")),
        }
    }
    #[allow(unreachable_code)]
    (Vec::new(), "no /etc/passwd on this platform".into())
}

/// Parse one session `.desktop` file. Returns `None` for
/// `NoDisplay=true` / `Hidden=true`, a missing `Name`, or a
/// `Type` other than `Application` (session files sometimes omit
/// `Type`; that is accepted). Only the `[Desktop Entry]` group is
/// read; localized `Name[xx]` keys are ignored for now.
pub fn parse_desktop_session(
    id: &str,
    content: &str,
    kind: SessionKind,
    source: &str,
) -> Option<DesktopSession> {
    let mut in_entry = false;
    let (mut name, mut exec) = (None::<String>, String::new());
    for raw in content.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_entry = line == "[Desktop Entry]";
            continue;
        }
        if !in_entry || line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        match key {
            "Name" => name = Some(value.to_string()),
            "Exec" => exec = value.to_string(),
            "Type" if value != "Application" => return None,
            "NoDisplay" | "Hidden" if value.eq_ignore_ascii_case("true") => return None,
            _ => {}
        }
    }
    let name = name.filter(|n| !n.is_empty())?;
    Some(DesktopSession {
        id: id.to_string(),
        name,
        kind,
        exec,
        source: source.to_string(),
    })
}

/// Standard XDG session directories, Wayland first.
pub fn session_dirs() -> Vec<(PathBuf, SessionKind)> {
    let mut dirs = Vec::new();
    for base in ["/usr/local/share", "/usr/share"] {
        dirs.push((
            PathBuf::from(base).join("wayland-sessions"),
            SessionKind::Wayland,
        ));
        dirs.push((PathBuf::from(base).join("xsessions"), SessionKind::X11));
    }
    dirs
}

/// Discover sessions from the given directories (injectable for
/// tests). Duplicate ids keep the first occurrence (so
/// `/usr/local/share` wins over `/usr/share`). Sorted by name.
pub fn discover_sessions_in(dirs: &[(PathBuf, SessionKind)]) -> Vec<DesktopSession> {
    let mut sessions: Vec<DesktopSession> = Vec::new();
    for (dir, kind) in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().map(|e| e == "desktop").unwrap_or(false))
            .collect();
        paths.sort();
        for path in paths {
            let Some(id) = path.file_stem().and_then(|s| s.to_str()) else {
                continue;
            };
            if sessions.iter().any(|s| s.id == id) {
                continue;
            }
            let Ok(content) = std::fs::read_to_string(&path) else {
                continue;
            };
            if let Some(session) =
                parse_desktop_session(id, &content, *kind, &path.display().to_string())
            {
                sessions.push(session);
            }
        }
    }
    sessions.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    sessions
}

/// Real discovery over the standard dirs, with a source label.
pub fn discover_sessions() -> (Vec<DesktopSession>, String) {
    let dirs = session_dirs();
    let sessions = discover_sessions_in(&dirs);
    let existing: Vec<String> = dirs
        .iter()
        .filter(|(d, _)| Path::new(d).is_dir())
        .map(|(d, _)| d.display().to_string())
        .collect();
    let label = if existing.is_empty() {
        "no wayland-sessions/xsessions directories found".to_string()
    } else {
        format!("{}: {} session(s)", existing.join(", "), sessions.len())
    };
    (sessions, label)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PASSWD: &str = "\
root:x:0:0:root:/root:/bin/bash
daemon:x:1:1:daemon:/usr/sbin:/usr/sbin/nologin
roshan:x:1000:1000:Roshan Kumar Singh,,,:/home/roshan:/bin/bash
family:x:1001:1001:Family:/home/family:/usr/bin/fish
svc:x:1002:1002:Service:/srv/svc:/usr/sbin/nologin
nobody:x:65534:65534:nobody:/nonexistent:/usr/sbin/nologin
noname:x:1003:1003::/home/noname:/bin/zsh
broken line without fields
roshan:x:1000:1000:Duplicate:/home/roshan:/bin/bash
";

    #[test]
    fn passwd_filtering_keeps_only_login_users() {
        let users = parse_passwd(PASSWD);
        let names: Vec<&str> = users.iter().map(|u| u.username.as_str()).collect();
        assert_eq!(names, ["roshan", "family", "noname"]);
        assert_eq!(users[0].display_name, "Roshan Kumar Singh");
        assert_eq!(users[0].initials(), "RK");
        assert_eq!(users[2].display_name, "noname", "empty GECOS falls back");
        assert!(users.iter().all(|u| !u.sample));
        // Home paths are not retained anywhere in the model.
        assert!(!format!("{users:?}").contains("/home/"));
    }

    #[test]
    fn desktop_session_parsing_and_hiding() {
        let ok = "[Desktop Entry]\nName=Crabby Shell\nComment=Wayland session\nExec=crabby-shell\nType=Application\nDesktopNames=Crabby\n";
        let s = parse_desktop_session(
            "crabby-shell",
            ok,
            SessionKind::Wayland,
            "/x/crabby-shell.desktop",
        )
        .unwrap();
        assert_eq!(s.name, "Crabby Shell");
        assert_eq!(s.exec, "crabby-shell");
        assert_eq!(s.kind, SessionKind::Wayland);

        let hidden = "[Desktop Entry]\nName=Hidden\nExec=x\nNoDisplay=true\n";
        assert!(parse_desktop_session("h", hidden, SessionKind::X11, "/x").is_none());
        let no_name = "[Desktop Entry]\nExec=x\n";
        assert!(parse_desktop_session("n", no_name, SessionKind::X11, "/x").is_none());
        let wrong_type = "[Desktop Entry]\nName=Link\nType=Link\nExec=x\n";
        assert!(parse_desktop_session("l", wrong_type, SessionKind::X11, "/x").is_none());
        // Keys outside [Desktop Entry] are ignored.
        let other_group = "[Desktop Action foo]\nName=Nope\n[Desktop Entry]\nName=Real\nExec=r\n";
        assert_eq!(
            parse_desktop_session("r", other_group, SessionKind::X11, "/x")
                .unwrap()
                .name,
            "Real"
        );
    }

    #[test]
    fn session_discovery_dedupes_and_sorts() {
        let base = std::env::temp_dir().join(format!("crabby-login-test-{}", std::process::id()));
        let way = base.join("wayland-sessions");
        let x = base.join("xsessions");
        std::fs::create_dir_all(&way).unwrap();
        std::fs::create_dir_all(&x).unwrap();
        std::fs::write(
            way.join("crabby.desktop"),
            "[Desktop Entry]\nName=Crabby Shell\nExec=crabby-shell\n",
        )
        .unwrap();
        std::fs::write(
            x.join("crabby.desktop"),
            "[Desktop Entry]\nName=Crabby X11 dup\nExec=c\n",
        )
        .unwrap();
        std::fs::write(
            x.join("openbox.desktop"),
            "[Desktop Entry]\nName=Openbox\nExec=openbox-session\n",
        )
        .unwrap();
        std::fs::write(x.join("notes.txt"), "Name=Not a session").unwrap();
        let sessions = discover_sessions_in(&[(way, SessionKind::Wayland), (x, SessionKind::X11)]);
        let names: Vec<&str> = sessions.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            ["Crabby Shell", "Openbox"],
            "first dir wins on duplicate id"
        );
        assert_eq!(sessions[1].kind, SessionKind::X11);
        let _ = std::fs::remove_dir_all(&base);
    }
}
