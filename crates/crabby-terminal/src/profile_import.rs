//! Import profiles from other terminals' config files:
//! Windows Terminal `settings.json` (JSONC: comments + trailing
//! commas), Alacritty `alacritty.toml`, and kitty `kitty.conf`.
//!
//! Pure text-in / profiles-out, no dependencies: a small JSON
//! parser (objects/arrays/strings/numbers/bools/null — enough for
//! settings files), a line scanner for the TOML keys we need, and
//! kitty's `key value` lines. Honest scope: only the fields that
//! map onto a Crabby profile (name, command + args, starting
//! directory) are imported; colours/fonts/keybindings are read
//! where trivially available and otherwise left behind — the
//! import report says how many profiles were found vs skipped
//! (hidden profiles, WSL/source-generated entries without a
//! command line, etc.) instead of silently dropping them.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportedProfile {
    pub name: String,
    /// Program + arguments (command line already split).
    pub command: Vec<String>,
    pub cwd: Option<String>,
    /// Which file format it came from ("windows-terminal", …).
    pub source: &'static str,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub profiles: Vec<ImportedProfile>,
    /// Entries seen but not importable, with the reason.
    pub skipped: Vec<String>,
    /// Name of the source's default profile, when declared.
    pub default_profile: Option<String>,
}

/// Split a command line the way Windows does (double quotes group,
/// backslash escapes a quote) — also a reasonable approximation
/// for POSIX shell strings without expansions. No variable or
/// glob expansion is performed (documented; `%USERPROFILE%` in a
/// starting directory is expanded by [`expand_env`]).
pub fn split_command_line(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_quotes = false;
    let mut chars = cmd.chars().peekable();
    let mut has_token = false;
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'"') => {
                cur.push('"');
                chars.next();
                has_token = true;
            }
            '"' => {
                in_quotes = !in_quotes;
                has_token = true;
            }
            c if c.is_whitespace() && !in_quotes => {
                if has_token {
                    out.push(std::mem::take(&mut cur));
                    has_token = false;
                }
            }
            c => {
                cur.push(c);
                has_token = true;
            }
        }
    }
    if has_token {
        out.push(cur);
    }
    out
}

/// Expand `%VAR%` (Windows) and `$VAR` / `${VAR}` (POSIX) using
/// `lookup`. Unknown variables are left as-is.
pub fn expand_env(s: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '%' => {
                if let Some(end) = chars[i + 1..].iter().position(|&c| c == '%') {
                    let name: String = chars[i + 1..i + 1 + end].iter().collect();
                    if !name.is_empty() {
                        if let Some(v) = lookup(&name) {
                            out.push_str(&v);
                            i += end + 2;
                            continue;
                        }
                    }
                }
                out.push('%');
                i += 1;
            }
            '$' => {
                let (name, next) = if chars.get(i + 1) == Some(&'{') {
                    match chars[i + 2..].iter().position(|&c| c == '}') {
                        Some(end) => (
                            chars[i + 2..i + 2 + end].iter().collect::<String>(),
                            i + 2 + end + 1,
                        ),
                        None => (String::new(), i + 1),
                    }
                } else {
                    let mut j = i + 1;
                    while chars
                        .get(j)
                        .is_some_and(|c| c.is_ascii_alphanumeric() || *c == '_')
                    {
                        j += 1;
                    }
                    (chars[i + 1..j].iter().collect::<String>(), j)
                };
                if !name.is_empty() {
                    if let Some(v) = lookup(&name) {
                        out.push_str(&v);
                        i = next;
                        continue;
                    }
                }
                out.push('$');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

// ------------------------------------------------------------------
// Minimal JSON (for settings.json)
// ------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn get(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Obj(pairs) => pairs.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    fn as_str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    fn as_arr(&self) -> Option<&[Json]> {
        match self {
            Json::Arr(a) => Some(a),
            _ => None,
        }
    }
    fn as_bool(&self) -> Option<bool> {
        match self {
            Json::Bool(b) => Some(*b),
            _ => None,
        }
    }
}

/// Strip `//` and `/* */` comments outside strings (JSONC).
fn strip_json_comments(src: &str) -> String {
    let b: Vec<char> = src.chars().collect();
    let mut out = String::with_capacity(src.len());
    let mut i = 0;
    let mut in_str = false;
    while i < b.len() {
        if in_str {
            out.push(b[i]);
            if b[i] == '\\' && i + 1 < b.len() {
                out.push(b[i + 1]);
                i += 2;
                continue;
            }
            if b[i] == '"' {
                in_str = false;
            }
            i += 1;
        } else if b[i] == '"' {
            in_str = true;
            out.push(b[i]);
            i += 1;
        } else if b[i] == '/' && b.get(i + 1) == Some(&'/') {
            while i < b.len() && b[i] != '\n' {
                i += 1;
            }
        } else if b[i] == '/' && b.get(i + 1) == Some(&'*') {
            i += 2;
            while i + 1 < b.len() && !(b[i] == '*' && b[i + 1] == '/') {
                i += 1;
            }
            i += 2;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

struct JsonParser {
    chars: Vec<char>,
    pos: usize,
}

impl JsonParser {
    fn ws(&mut self) {
        while self.chars.get(self.pos).is_some_and(|c| c.is_whitespace()) {
            self.pos += 1;
        }
    }
    fn peek(&mut self) -> Option<char> {
        self.ws();
        self.chars.get(self.pos).copied()
    }
    fn value(&mut self) -> Option<Json> {
        match self.peek()? {
            '{' => {
                self.pos += 1;
                let mut pairs = Vec::new();
                loop {
                    match self.peek()? {
                        '}' => {
                            self.pos += 1;
                            return Some(Json::Obj(pairs));
                        }
                        ',' => self.pos += 1, // also absorbs trailing commas
                        '"' => {
                            let key = self.string()?;
                            if self.peek()? != ':' {
                                return None;
                            }
                            self.pos += 1;
                            let val = self.value()?;
                            pairs.push((key, val));
                        }
                        _ => return None,
                    }
                }
            }
            '[' => {
                self.pos += 1;
                let mut items = Vec::new();
                loop {
                    match self.peek()? {
                        ']' => {
                            self.pos += 1;
                            return Some(Json::Arr(items));
                        }
                        ',' => self.pos += 1,
                        _ => items.push(self.value()?),
                    }
                }
            }
            '"' => Some(Json::Str(self.string()?)),
            't' => self.literal("true", Json::Bool(true)),
            'f' => self.literal("false", Json::Bool(false)),
            'n' => self.literal("null", Json::Null),
            _ => {
                let start = self.pos;
                while self
                    .chars
                    .get(self.pos)
                    .is_some_and(|c| c.is_ascii_digit() || matches!(c, '-' | '+' | '.' | 'e' | 'E'))
                {
                    self.pos += 1;
                }
                let s: String = self.chars[start..self.pos].iter().collect();
                s.parse::<f64>().ok().map(Json::Num)
            }
        }
    }
    fn literal(&mut self, word: &str, val: Json) -> Option<Json> {
        let s: String = self.chars
            [self.pos..self.pos + word.len().min(self.chars.len() - self.pos)]
            .iter()
            .collect();
        if s == word {
            self.pos += word.len();
            Some(val)
        } else {
            None
        }
    }
    fn string(&mut self) -> Option<String> {
        if self.peek()? != '"' {
            return None;
        }
        self.pos += 1;
        let mut out = String::new();
        loop {
            let c = *self.chars.get(self.pos)?;
            self.pos += 1;
            match c {
                '"' => return Some(out),
                '\\' => {
                    let e = *self.chars.get(self.pos)?;
                    self.pos += 1;
                    match e {
                        '"' => out.push('"'),
                        '\\' => out.push('\\'),
                        '/' => out.push('/'),
                        'b' => out.push('\u{0008}'),
                        'f' => out.push('\u{000C}'),
                        'n' => out.push('\n'),
                        'r' => out.push('\r'),
                        't' => out.push('\t'),
                        'u' => {
                            let hex: String = self.chars
                                [self.pos..self.pos + 4.min(self.chars.len() - self.pos)]
                                .iter()
                                .collect();
                            self.pos += hex.len();
                            let mut code = u32::from_str_radix(&hex, 16).ok()?;
                            // Surrogate pair.
                            if (0xD800..0xDC00).contains(&code)
                                && self.chars.get(self.pos) == Some(&'\\')
                                && self.chars.get(self.pos + 1) == Some(&'u')
                            {
                                let hex2: String = self.chars
                                    [self.pos + 2..self.pos + 6.min(self.chars.len() - self.pos)]
                                    .iter()
                                    .collect();
                                if let Ok(low) = u32::from_str_radix(&hex2, 16) {
                                    if (0xDC00..0xE000).contains(&low) {
                                        code = 0x10000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                                        self.pos += 6;
                                    }
                                }
                            }
                            out.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
                        }
                        _ => return None,
                    }
                }
                c => out.push(c),
            }
        }
    }
}

fn parse_json(src: &str) -> Option<Json> {
    let stripped = strip_json_comments(src);
    let mut p = JsonParser {
        chars: stripped.chars().collect(),
        pos: 0,
    };
    p.value()
}

// ------------------------------------------------------------------
// Windows Terminal settings.json
// ------------------------------------------------------------------

/// Import `profiles.list` from Windows Terminal settings.
/// `profiles.defaults.startingDirectory` is honoured as fallback;
/// `defaultProfile` (a GUID) is resolved to the profile name.
pub fn import_windows_terminal(settings_json: &str) -> ImportReport {
    let mut report = ImportReport::default();
    let Some(root) = parse_json(settings_json) else {
        report
            .skipped
            .push("settings.json did not parse".to_string());
        return report;
    };
    let profiles = root.get("profiles");
    let default_cwd = profiles
        .and_then(|p| p.get("defaults"))
        .and_then(|d| d.get("startingDirectory"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let default_guid = root
        .get("defaultProfile")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    // profiles may be an object with list, or (old schema) an array.
    let list: Vec<Json> = match profiles {
        Some(p) => match p.get("list").and_then(|l| l.as_arr()) {
            Some(arr) => arr.to_vec(),
            None => p.as_arr().map(|a| a.to_vec()).unwrap_or_default(),
        },
        None => Vec::new(),
    };
    for entry in &list {
        let name = entry
            .get("name")
            .and_then(|v| v.as_str())
            .unwrap_or("(unnamed)")
            .to_string();
        if entry.get("hidden").and_then(|v| v.as_bool()) == Some(true) {
            report.skipped.push(format!("{name}: hidden profile"));
            continue;
        }
        let Some(cmdline) = entry.get("commandline").and_then(|v| v.as_str()) else {
            report
                .skipped
                .push(format!("{name}: no commandline (generated/WSL profile)"));
            continue;
        };
        let command = split_command_line(cmdline);
        if command.is_empty() {
            report.skipped.push(format!("{name}: empty commandline"));
            continue;
        }
        let cwd = entry
            .get("startingDirectory")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or_else(|| default_cwd.clone());
        if let (Some(guid), Some(entry_guid)) =
            (&default_guid, entry.get("guid").and_then(|v| v.as_str()))
        {
            if guid == entry_guid {
                report.default_profile = Some(name.clone());
            }
        }
        report.profiles.push(ImportedProfile {
            name,
            command,
            cwd,
            source: "windows-terminal",
        });
    }
    report
}

// ------------------------------------------------------------------
// Alacritty alacritty.toml / kitty kitty.conf
// ------------------------------------------------------------------

/// Import the single shell profile from an Alacritty config:
/// `[shell] program/args` (or legacy `shell = { program = … }`),
/// `working_directory`. Returns an empty report when no shell is
/// configured (Alacritty then uses the login shell — nothing to
/// import, and we say so in `skipped`).
pub fn import_alacritty(toml: &str) -> ImportReport {
    let mut report = ImportReport::default();
    let mut section = String::new();
    let mut program: Option<String> = None;
    let mut args: Vec<String> = Vec::new();
    let mut cwd: Option<String> = None;
    for raw in toml.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        match (section.as_str(), key) {
            ("shell", "program") => program = toml_string(value),
            ("shell", "args") => args = toml_string_array(value),
            ("", "working_directory") | ("general", "working_directory") => {
                cwd = toml_string(value)
            }
            ("", "shell") => {
                // Inline table: shell = { program = "pwsh", args = ["-l"] }
                if let Some(p) = inline_value(value, "program") {
                    program = toml_string(&p);
                }
                if let Some(a) = inline_value(value, "args") {
                    args = toml_string_array(&a);
                }
            }
            _ => {}
        }
    }
    match program {
        Some(p) => {
            let mut command = vec![p];
            command.extend(args);
            report.profiles.push(ImportedProfile {
                name: "Alacritty shell".to_string(),
                command,
                cwd,
                source: "alacritty",
            });
        }
        None => report
            .skipped
            .push("alacritty: no [shell] program configured (login shell)".to_string()),
    }
    report
}

fn toml_string(value: &str) -> Option<String> {
    let v = value.trim().trim_end_matches(',');
    if v.len() >= 2
        && ((v.starts_with('"') && v.ends_with('"')) || (v.starts_with('\'') && v.ends_with('\'')))
    {
        let inner = &v[1..v.len() - 1];
        Some(inner.replace("\\\"", "\"").replace("\\\\", "\\"))
    } else {
        None
    }
}

fn toml_string_array(value: &str) -> Vec<String> {
    let v = value.trim();
    let Some(inner) = v.strip_prefix('[').and_then(|s| s.strip_suffix(']')) else {
        return Vec::new();
    };
    // Split on commas outside quotes (args rarely contain commas).
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_str = false;
    for c in inner.chars() {
        match c {
            '"' => {
                in_str = !in_str;
                cur.push(c);
            }
            ',' if !in_str => {
                if let Some(s) = toml_string(&cur) {
                    out.push(s);
                }
                cur.clear();
            }
            c => cur.push(c),
        }
    }
    if let Some(s) = toml_string(&cur) {
        out.push(s);
    }
    out
}

fn inline_value(table: &str, key: &str) -> Option<String> {
    let inner = table.trim().strip_prefix('{')?.strip_suffix('}')?;
    // Find `key =` then take until the next top-level comma.
    let needle = format!("{key}");
    let mut search_from = 0;
    while let Some(rel) = inner[search_from..].find(&needle) {
        let at = search_from + rel;
        let after = inner[at + needle.len()..].trim_start();
        if let Some(rest) = after.strip_prefix('=') {
            let rest = rest.trim_start();
            if rest.starts_with('[') {
                let end = rest.find(']')?;
                return Some(rest[..=end].to_string());
            }
            if rest.starts_with('"') {
                let end = rest[1..].find('"')? + 2;
                return Some(rest[..end].to_string());
            }
            return None;
        }
        search_from = at + needle.len();
    }
    None
}

/// Import kitty's `shell` (and `cwd` via `working_directory` is not
/// a kitty option — kitty uses the shell's cwd; only `shell` and
/// the `env` line are read, env is reported as skipped detail).
pub fn import_kitty(conf: &str) -> ImportReport {
    let mut report = ImportReport::default();
    let mut shell: Option<String> = None;
    for raw in conf.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.splitn(2, char::is_whitespace);
        let (Some(key), Some(value)) = (parts.next(), parts.next()) else {
            continue;
        };
        if key == "shell" {
            shell = Some(value.trim().to_string());
        }
    }
    match shell {
        Some(cmd) if cmd != "." => {
            let command = split_command_line(&cmd);
            if command.is_empty() {
                report.skipped.push("kitty: empty shell".to_string());
            } else {
                report.profiles.push(ImportedProfile {
                    name: "kitty shell".to_string(),
                    command,
                    cwd: None,
                    source: "kitty",
                });
            }
        }
        _ => report
            .skipped
            .push("kitty: shell is default (.) or unset".to_string()),
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_expand() {
        assert_eq!(
            split_command_line(r#""C:\Program Files\PowerShell\7\pwsh.exe" -NoLogo"#),
            vec![r"C:\Program Files\PowerShell\7\pwsh.exe", "-NoLogo"]
        );
        assert_eq!(split_command_line("bash -l"), vec!["bash", "-l"]);
        assert_eq!(
            expand_env(r"%USERPROFILE%\dev $HOME/x ${HOME}/y $NOPE", |n| match n {
                "USERPROFILE" => Some(r"C:\Users\r".into()),
                "HOME" => Some("/home/r".into()),
                _ => None,
            }),
            r"C:\Users\r\dev /home/r/x /home/r/y $NOPE"
        );
    }

    #[test]
    fn windows_terminal_jsonc() {
        let settings = r#"{
            // user settings
            "defaultProfile": "{guid-pwsh}",
            "profiles": {
                "defaults": { "startingDirectory": "%USERPROFILE%" },
                "list": [
                    { "name": "PowerShell", "guid": "{guid-pwsh}",
                      "commandline": "pwsh.exe -NoLogo", },
                    { "name": "Command Prompt", "guid": "{guid-cmd}",
                      "commandline": "%SystemRoot%\\System32\\cmd.exe",
                      "startingDirectory": "C:\\dev" },
                    { "name": "Ubuntu", "source": "Windows.Terminal.Wsl" },
                    { "name": "Hidden", "commandline": "x.exe", "hidden": true },
                ]
            }
        }"#;
        let report = import_windows_terminal(settings);
        assert_eq!(report.profiles.len(), 2);
        assert_eq!(report.default_profile.as_deref(), Some("PowerShell"));
        assert_eq!(report.profiles[0].command, vec!["pwsh.exe", "-NoLogo"]);
        assert_eq!(report.profiles[0].cwd.as_deref(), Some("%USERPROFILE%"));
        assert_eq!(
            report.profiles[1].command[0],
            r"%SystemRoot%\System32\cmd.exe"
        );
        assert_eq!(report.profiles[1].cwd.as_deref(), Some(r"C:\dev"));
        assert_eq!(report.skipped.len(), 2);
        assert!(import_windows_terminal("not json").profiles.is_empty());
    }

    #[test]
    fn alacritty_and_kitty() {
        let report = import_alacritty(
            "working_directory = \"/home/roshan/dev\"\n\n[shell]\nprogram = \"pwsh\"\nargs = [\"-NoLogo\", \"-Command\", \"echo hi\"]\n",
        );
        assert_eq!(report.profiles.len(), 1);
        assert_eq!(
            report.profiles[0].command,
            vec!["pwsh", "-NoLogo", "-Command", "echo hi"]
        );
        assert_eq!(report.profiles[0].cwd.as_deref(), Some("/home/roshan/dev"));

        let inline = import_alacritty("shell = { program = \"bash\", args = [\"-l\"] }\n");
        assert_eq!(inline.profiles[0].command, vec!["bash", "-l"]);

        let none = import_alacritty("[window]\nopacity = 0.9\n");
        assert!(none.profiles.is_empty());
        assert_eq!(none.skipped.len(), 1);

        let kitty = import_kitty("# comment\nfont_size 12\nshell /bin/zsh -l\n");
        assert_eq!(kitty.profiles[0].command, vec!["/bin/zsh", "-l"]);
        assert!(import_kitty("shell .\n").profiles.is_empty());
    }
}
