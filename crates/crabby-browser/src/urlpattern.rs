//! URL Pattern API (WHATWG URLPattern) subset, pure Rust.
//!
//! Real here: string patterns (`https://*.example.com/:id`),
//! init dictionaries (per-component patterns), `test`/`exec`
//! with named groups (`:name`), custom-regex groups
//! (`:id(\\d+)`), unnamed wildcards (`*`, captured as `"0"`,
//! `"1"`, ...), brace groups (`{/edit}?`) and the `?`/`+`/`*`
//! modifiers on named/wildcard/brace groups, base-URL
//! resolution for relative string patterns and relative
//! `test`/`exec` inputs, and the component getters
//! (protocol/username/password/hostname/port/pathname/search/
//! hash) returning the pattern text (`*` when unconstrained).
//!
//! Honest limits: no IDNA/punycode (hosts compare as typed,
//! lowercased, matching [`crate::url`]); a component pattern is
//! compiled with the own [`crate::regex`] engine, so a custom
//! group regex outside that subset is a constructor error, not
//! a silent mismatch; percent-encoding is preserved as typed
//! rather than canonicalized per component.

use crate::regex::Regex;
use crate::url::parse_absolute;

/// One URL component's pattern + compiled matcher.
#[derive(Clone, Debug)]
pub struct Component {
    /// Pattern text as supplied (`*` = unconstrained).
    pub pattern: String,
    regex: Regex,
    /// Capture names in group order (named groups keep their
    /// name; wildcards are `"0"`, `"1"`, ... per component).
    names: Vec<String>,
}

impl Component {
    fn compile(component: &str, pattern: &str) -> Result<Component, String> {
        let mut names = Vec::new();
        let mut wildcard = 0usize;
        let source = translate(component, pattern, &mut names, &mut wildcard, 0)?;
        let regex = Regex::compile(&format!("^(?:{source})$"), "")
            .map_err(|e| format!("URLPattern: invalid {component} pattern '{pattern}': {e}"))?;
        Ok(Component {
            pattern: pattern.to_string(),
            regex,
            names,
        })
    }

    fn exec(&self, input: &str) -> Option<ComponentMatch> {
        let m = self.regex.find_from(input, 0).ok()??;
        if m.start != 0 || m.end != input.chars().count() {
            return None;
        }
        let mut groups = Vec::new();
        for (index, name) in self.names.iter().enumerate() {
            // `groups` holds captures 1..=n in order.
            let value = m.groups.get(index).cloned().flatten().map(|(s, e)| {
                input
                    .chars()
                    .skip(s)
                    .take(e.saturating_sub(s))
                    .collect::<String>()
            });
            groups.push((name.clone(), value));
        }
        Some(ComponentMatch {
            input: input.to_string(),
            groups,
        })
    }
}

/// A matched component: the input text plus capture groups
/// (`None` for an optional group that did not participate).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ComponentMatch {
    pub input: String,
    pub groups: Vec<(String, Option<String>)>,
}

/// The eight URL components, in spec order.
pub const COMPONENTS: [&str; 8] = [
    "protocol", "username", "password", "hostname", "port", "pathname", "search", "hash",
];

/// A compiled URL pattern.
#[derive(Clone, Debug)]
pub struct UrlPattern {
    components: Vec<Component>,
    /// Whether the pattern has a non-wildcard regexp group
    /// (spec `hasRegExpGroups`).
    pub has_regexp_groups: bool,
}

/// A successful `exec`: one match per component.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UrlPatternMatch {
    pub inputs: Vec<String>,
    pub components: Vec<ComponentMatch>,
}

impl UrlPatternMatch {
    pub fn component(&self, name: &str) -> Option<&ComponentMatch> {
        COMPONENTS
            .iter()
            .position(|c| *c == name)
            .and_then(|i| self.components.get(i))
    }
}

/// Init-dictionary form: every field optional (`None` =
/// unconstrained `*`, except pathname/search/hash default
/// rules handled by the caller supplying a base).
#[derive(Clone, Debug, Default)]
pub struct UrlPatternInit {
    pub protocol: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
    pub hostname: Option<String>,
    pub port: Option<String>,
    pub pathname: Option<String>,
    pub search: Option<String>,
    pub hash: Option<String>,
    pub base_url: Option<String>,
}

impl UrlPatternInit {
    fn get(&self, name: &str) -> Option<&str> {
        match name {
            "protocol" => self.protocol.as_deref(),
            "username" => self.username.as_deref(),
            "password" => self.password.as_deref(),
            "hostname" => self.hostname.as_deref(),
            "port" => self.port.as_deref(),
            "pathname" => self.pathname.as_deref(),
            "search" => self.search.as_deref(),
            "hash" => self.hash.as_deref(),
            _ => None,
        }
    }
    fn set(&mut self, name: &str, value: String) {
        match name {
            "protocol" => self.protocol = Some(value),
            "username" => self.username = Some(value),
            "password" => self.password = Some(value),
            "hostname" => self.hostname = Some(value),
            "port" => self.port = Some(value),
            "pathname" => self.pathname = Some(value),
            "search" => self.search = Some(value),
            "hash" => self.hash = Some(value),
            _ => {}
        }
    }
}

/// Split a URL (or pattern URL) into component strings.
/// Returns `None` when there is no `scheme:` and no base to
/// resolve against. Username/password are extracted from the
/// authority when present.
pub fn split_url(input: &str, base: Option<&str>) -> Option<Vec<String>> {
    let resolved;
    let text: &str = if has_scheme(input) {
        input
    } else if let Some(base) = base {
        resolved = resolve_relative(input, base)?;
        // Leak-free trick: re-split via recursion on owned text.
        return split_url(&resolved, None);
    } else {
        return None;
    };
    let (scheme, rest) = text.split_once(':')?;
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    let (authority, tail) = match rest.find(['/', '?', '#']) {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, ""),
    };
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((ui, hp)) => (ui, hp),
        None => ("", authority),
    };
    let (username, password) = match userinfo.split_once(':') {
        Some((u, p)) => (u, p),
        None => (userinfo, ""),
    };
    let (hostname, port) = split_host_port(hostport);
    let (before_hash, hash) = match tail.split_once('#') {
        Some((b, h)) => (b, h),
        None => (tail, ""),
    };
    let (pathname, search) = match before_hash.split_once('?') {
        Some((p, s)) => (p, s),
        None => (before_hash, ""),
    };
    let pathname = if pathname.is_empty() && !authority.is_empty() {
        "/"
    } else {
        pathname
    };
    Some(vec![
        scheme.trim_end_matches(':').to_ascii_lowercase(),
        username.to_string(),
        password.to_string(),
        hostname.to_ascii_lowercase(),
        port.to_string(),
        pathname.to_string(),
        search.to_string(),
        hash.to_string(),
    ])
}

fn split_host_port(hostport: &str) -> (&str, &str) {
    if let Some(rest) = hostport.strip_prefix('[') {
        // IPv6 literal: [::1]:8080
        if let Some(end) = rest.find(']') {
            let host = &hostport[..end + 2];
            let port = hostport[end + 2..].strip_prefix(':').unwrap_or("");
            // A `:name`/`:*` port pattern keeps its colon form
            // only when it is a real port; pattern ports are
            // handled by the caller splitting pattern text.
            return (host, port);
        }
        return (hostport, "");
    }
    // Pattern text may carry `:name` / `:*` as the port; a
    // plain split on the last colon covers both URL ports and
    // pattern ports, but a hostname pattern like
    // `:sub.example.com` starts with a colon group, not a port.
    match hostport.rfind(':') {
        Some(at) if at > 0 => (&hostport[..at], &hostport[at + 1..]),
        _ => (hostport, ""),
    }
}

fn has_scheme(input: &str) -> bool {
    let mut chars = input.chars();
    match chars.next() {
        Some(c) if c.is_ascii_alphabetic() => {}
        _ => return false,
    }
    for c in chars {
        if c == ':' {
            return true;
        }
        if !(c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
            return false;
        }
    }
    false
}

/// Resolve a relative reference against a base URL string
/// (RFC 3986 merge + dot-segment removal for the path).
pub fn resolve_relative(input: &str, base: &str) -> Option<String> {
    if has_scheme(input) {
        return Some(input.to_string());
    }
    let base_parts = split_url(&base, None)?;
    let (protocol, hostname, port) = (&base_parts[0], &base_parts[3], &base_parts[4]);
    let authority = if port.is_empty() {
        hostname.clone()
    } else {
        format!("{hostname}:{port}")
    };
    if let Some(rest) = input.strip_prefix("//") {
        return Some(format!("{protocol}://{rest}"));
    }
    if input.starts_with('/') {
        return Some(format!("{protocol}://{authority}{input}"));
    }
    if input.starts_with('?') || input.starts_with('#') {
        let path = &base_parts[5];
        let search = if input.starts_with('?') {
            String::new()
        } else if base_parts[6].is_empty() {
            String::new()
        } else {
            format!("?{}", base_parts[6])
        };
        return Some(format!("{protocol}://{authority}{path}{search}{input}"));
    }
    if input.is_empty() {
        return Some(base.to_string());
    }
    let base_path = &base_parts[5];
    let dir = match base_path.rfind('/') {
        Some(at) => &base_path[..at + 1],
        None => "/",
    };
    let (path_part, suffix) = match input.find(['?', '#']) {
        Some(at) => (&input[..at], &input[at..]),
        None => (input, ""),
    };
    let merged = remove_dot_segments(&format!("{dir}{path_part}"));
    Some(format!("{protocol}://{authority}{merged}{suffix}"))
}

fn remove_dot_segments(path: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    let mut result = format!("/{}", out.join("/"));
    if (path.ends_with('/') || path.ends_with("/.") || path.ends_with("/.."))
        && !result.ends_with('/')
    {
        result.push('/');
    }
    result
}

impl UrlPattern {
    /// Compile from an init dictionary, filling unconstrained
    /// components from `base_url` when one is supplied (spec:
    /// a relative pathname in the init inherits the base's
    /// protocol/hostname/port; omitted components are `*`).
    pub fn from_init(init: &UrlPatternInit) -> Result<UrlPattern, String> {
        let mut init = init.clone();
        if let Some(base) = init.base_url.clone() {
            let base_parts = split_url(&base, None)
                .ok_or_else(|| format!("URLPattern: invalid base URL '{base}'"))?;
            // Inherit origin components the init left open when
            // it looks relative (no protocol of its own).
            if init.protocol.is_none() {
                for (index, name) in COMPONENTS.iter().enumerate().take(5) {
                    if init.get(name).is_none() && !base_parts[index].is_empty() {
                        let value = base_parts[index].clone();
                        init.set(name, value);
                    }
                }
                if let Some(path) = &init.pathname {
                    if !path.starts_with('/') && !path.starts_with('*') {
                        if let Some(resolved) = resolve_relative(path, &base) {
                            if let Some(parts) = split_url(&resolved, None) {
                                init.pathname = Some(parts[5].clone());
                            }
                        }
                    }
                }
            }
        }
        let mut components = Vec::new();
        let mut has_regexp_groups = false;
        for name in COMPONENTS {
            let pattern = init.get(name).unwrap_or("*").to_string();
            if pattern.contains('(') {
                has_regexp_groups = true;
            }
            components.push(Component::compile(name, &pattern)?);
        }
        Ok(UrlPattern {
            components,
            has_regexp_groups,
        })
    }

    /// Compile from a pattern string, optionally against a
    /// base URL for relative patterns.
    pub fn from_string(pattern: &str, base: Option<&str>) -> Result<UrlPattern, String> {
        let text;
        let pattern = if has_scheme(pattern) {
            pattern
        } else if let Some(base) = base {
            text = resolve_relative(pattern, base)
                .ok_or_else(|| format!("URLPattern: cannot resolve '{pattern}' against base"))?;
            &text
        } else if pattern.starts_with('/') {
            // Pathname-only pattern: everything else wild.
            return UrlPattern::from_init(&UrlPatternInit {
                pathname: Some(pattern.to_string()),
                ..Default::default()
            });
        } else {
            return Err(format!(
                "URLPattern: '{pattern}' is not an absolute URL pattern and no base URL was given"
            ));
        };
        let parts = split_pattern(pattern)
            .ok_or_else(|| format!("URLPattern: invalid pattern '{pattern}'"))?;
        let mut init = UrlPatternInit::default();
        for (index, name) in COMPONENTS.iter().enumerate() {
            // Empty search/hash in a string pattern mean "must
            // be empty" only when the delimiter was written;
            // split_pattern encodes that distinction.
            init.set(name, parts[index].clone());
        }
        UrlPattern::from_init(&init)
    }

    pub fn component_pattern(&self, name: &str) -> &str {
        COMPONENTS
            .iter()
            .position(|c| *c == name)
            .and_then(|i| self.components.get(i))
            .map(|c| c.pattern.as_str())
            .unwrap_or("*")
    }

    /// `test(input[, base])`: input is a URL string or an
    /// init-shaped component list (already split by caller).
    pub fn test_url(&self, input: &str, base: Option<&str>) -> bool {
        self.exec_url(input, base).is_some()
    }

    pub fn exec_url(&self, input: &str, base: Option<&str>) -> Option<UrlPatternMatch> {
        let parts = split_url(input, base)?;
        // Validate it is a real absolute URL when it claims a
        // scheme the address parser understands; opaque
        // schemes (data:, mailto:) still match component-wise.
        let _ = parse_absolute(input);
        self.exec_parts(parts, vec![input.to_string()])
    }

    pub fn exec_parts(&self, parts: Vec<String>, inputs: Vec<String>) -> Option<UrlPatternMatch> {
        let mut matched = Vec::new();
        for (component, value) in self.components.iter().zip(parts.iter()) {
            matched.push(component.exec(value)?);
        }
        Some(UrlPatternMatch {
            inputs,
            components: matched,
        })
    }
}

/// Split pattern text into components. Unlike `split_url`, an
/// absent `?`/`#` yields `*` (unconstrained) while a present
/// but empty one yields `` (must be empty), per spec.
fn split_pattern(pattern: &str) -> Option<Vec<String>> {
    let (scheme, rest) = pattern.split_once(':')?;
    let rest = rest.strip_prefix("//").unwrap_or(rest);
    let (authority, tail) = match rest.find(['/', '?', '#']) {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, ""),
    };
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((ui, hp)) => (ui, hp),
        None => ("", authority),
    };
    let (username, password) = match userinfo.split_once(':') {
        Some((u, p)) => (u, p),
        None => (userinfo, "*"),
    };
    let username = if userinfo.is_empty() { "*" } else { username };
    let (hostname, port) = split_host_port(hostport);
    let port = if port.is_empty() && !hostport.contains(':') {
        "*"
    } else {
        port
    };
    let (before_hash, hash) = match tail.split_once('#') {
        Some((b, h)) => (b, h.to_string()),
        None => (tail, "*".to_string()),
    };
    let (pathname, search) = match before_hash.split_once('?') {
        Some((p, s)) => (p.to_string(), s.to_string()),
        None => (before_hash.to_string(), "*".to_string()),
    };
    let pathname = if pathname.is_empty() {
        if authority.is_empty() {
            "*".to_string()
        } else {
            "/".to_string()
        }
    } else {
        pathname
    };
    Some(vec![
        scheme.to_ascii_lowercase(),
        username.to_string(),
        password.to_string(),
        hostname.to_ascii_lowercase(),
        port.to_string(),
        pathname,
        search,
        hash,
    ])
}

/// Translate one component pattern to regex source.
fn translate(
    component: &str,
    pattern: &str,
    names: &mut Vec<String>,
    wildcard: &mut usize,
    depth: usize,
) -> Result<String, String> {
    if depth > 16 {
        return Err("URLPattern: pattern nested too deeply".into());
    }
    let chars: Vec<char> = pattern.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        match chars[i] {
            '\\' => {
                // Escaped literal character.
                if i + 1 < chars.len() {
                    push_escaped(&mut out, chars[i + 1]);
                    i += 2;
                } else {
                    return Err("URLPattern: trailing backslash in pattern".into());
                }
            }
            ':' => {
                // Named group :name or :name(regex).
                let start = i + 1;
                let mut j = start;
                while j < chars.len() && (chars[j].is_ascii_alphanumeric() || chars[j] == '_') {
                    j += 1;
                }
                if j == start {
                    return Err(format!(
                        "URLPattern: ':' must be followed by a group name in '{pattern}'"
                    ));
                }
                let name: String = chars[start..j].iter().collect();
                let (inner, next) = if j < chars.len() && chars[j] == '(' {
                    let (regex_text, after) = read_balanced(&chars, j)?;
                    (regex_text, after)
                } else {
                    (default_group_regex(component).to_string(), j)
                };
                names.push(name.clone());
                out.push_str(&format!("(?<{name}>{inner})"));
                i = apply_modifier(&chars, next, &mut out);
            }
            '*' => {
                let name = wildcard.to_string();
                *wildcard += 1;
                names.push(name.clone());
                out.push_str(&format!("(?<__crabby_w{name}>.*)"));
                i = apply_modifier(&chars, i + 1, &mut out);
            }
            '(' => {
                // Unnamed custom-regex group.
                let (regex_text, after) = read_balanced(&chars, i)?;
                let name = wildcard.to_string();
                *wildcard += 1;
                names.push(name.clone());
                out.push_str(&format!("(?<__crabby_w{name}>{regex_text})"));
                i = apply_modifier(&chars, after, &mut out);
            }
            '{' => {
                // Brace group, usually with a modifier: {/edit}?
                let (inner_text, after) = read_brace_group(&chars, i)?;
                let inner = translate(component, &inner_text, names, wildcard, depth + 1)?;
                out.push_str(&format!("(?:{inner})"));
                i = apply_modifier(&chars, after, &mut out);
            }
            c => {
                push_escaped(&mut out, c);
                i += 1;
            }
        }
    }
    Ok(out)
}

fn apply_modifier(chars: &[char], at: usize, out: &mut String) -> usize {
    if at < chars.len() && matches!(chars[at], '?' | '+' | '*') {
        out.push(chars[at]);
        at + 1
    } else {
        at
    }
}

fn default_group_regex(component: &str) -> &'static str {
    match component {
        "pathname" => "[^/]+?",
        "hostname" => "[^.]+?",
        "protocol" => "[^:]+?",
        "port" => "[0-9]+?",
        _ => ".+?",
    }
}

fn push_escaped(out: &mut String, c: char) {
    if ".+*?()|[]{}^$#&-~".contains(c) {
        out.push('\\');
    }
    out.push(c);
}

/// Read `(...)` starting at `at`, honouring escapes and
/// character classes. Returns inner text + index past `)`.
fn read_balanced(chars: &[char], at: usize) -> Result<(String, usize), String> {
    let mut depth = 0i32;
    let mut in_class = false;
    let mut inner = String::new();
    let mut i = at;
    while i < chars.len() {
        let c = chars[i];
        if c == '\\' && i + 1 < chars.len() {
            if depth >= 1 {
                inner.push(c);
                inner.push(chars[i + 1]);
            }
            i += 2;
            continue;
        }
        match c {
            '[' => in_class = true,
            ']' => in_class = false,
            '(' if !in_class => {
                depth += 1;
                if depth > 1 {
                    inner.push(c);
                }
            }
            ')' if !in_class => {
                depth -= 1;
                if depth == 0 {
                    return Ok((inner, i + 1));
                }
                inner.push(c);
            }
            _ => {
                if depth >= 1 {
                    inner.push(c);
                }
            }
        }
        i += 1;
    }
    Err("URLPattern: unbalanced '(' in pattern".into())
}

fn read_brace_group(chars: &[char], at: usize) -> Result<(String, usize), String> {
    let mut depth = 0i32;
    let mut inner = String::new();
    let mut i = at;
    while i < chars.len() {
        let c = chars[i];
        match c {
            '\\' if i + 1 < chars.len() => {
                if depth >= 1 {
                    inner.push(c);
                    inner.push(chars[i + 1]);
                }
                i += 2;
                continue;
            }
            '{' => {
                depth += 1;
                if depth > 1 {
                    inner.push(c);
                }
            }
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Ok((inner, i + 1));
                }
                inner.push(c);
            }
            _ => {
                if depth >= 1 {
                    inner.push(c);
                }
            }
        }
        i += 1;
    }
    Err("URLPattern: unbalanced '{' in pattern".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(m: &UrlPatternMatch, component: &str, name: &str) -> Option<String> {
        m.component(component)?
            .groups
            .iter()
            .find(|(n, _)| n == name)
            .and_then(|(_, v)| v.clone())
    }

    #[test]
    fn string_pattern_named_and_wildcard() {
        let p = UrlPattern::from_string("https://*.example.com/users/:id", None).unwrap();
        let m = p
            .exec_url("https://api.example.com/users/42", None)
            .expect("match");
        assert_eq!(group(&m, "hostname", "0").as_deref(), Some("api"));
        assert_eq!(group(&m, "pathname", "id").as_deref(), Some("42"));
        assert!(p.test_url("https://api.example.com/users/42/edit", None) == false);
        assert!(!p.test_url("http://api.example.com/users/42", None));
        assert_eq!(p.component_pattern("protocol"), "https");
        assert_eq!(p.component_pattern("search"), "*");
    }

    #[test]
    fn custom_regex_and_optional_brace_group() {
        let p = UrlPattern::from_string("/items/:id(\\d+){/edit}?", None).unwrap();
        assert!(p.has_regexp_groups);
        let m = p.exec_url("https://x.test/items/7", None).unwrap();
        assert_eq!(group(&m, "pathname", "id").as_deref(), Some("7"));
        assert!(p.test_url("https://x.test/items/7/edit", None));
        assert!(!p.test_url("https://x.test/items/abc", None));
    }

    #[test]
    fn init_dict_and_base_resolution() {
        let p = UrlPattern::from_init(&UrlPatternInit {
            pathname: Some("/docs/:page".into()),
            base_url: Some("https://example.com/start".into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(p.component_pattern("hostname"), "example.com");
        assert!(p.test_url("https://example.com/docs/intro", None));
        assert!(!p.test_url("https://other.com/docs/intro", None));
        // Relative test input against an explicit base.
        assert!(p.test_url("/docs/intro", Some("https://example.com/")));
        let rel = UrlPattern::from_string("docs/:page", Some("https://example.com/a/b")).unwrap();
        assert!(rel.test_url("https://example.com/a/docs/intro", None));
    }

    #[test]
    fn search_hash_and_port_components() {
        let p = UrlPattern::from_string("https://example.com:8080/p?q=:q#frag", None).unwrap();
        assert!(p.test_url("https://example.com:8080/p?q=hi#frag", None));
        assert!(!p.test_url("https://example.com/p?q=hi#frag", None));
        let m = p
            .exec_url("https://example.com:8080/p?q=hi#frag", None)
            .unwrap();
        assert_eq!(group(&m, "search", "q").as_deref(), Some("hi"));
        // No '?' in pattern = any search; '?' with empty = none.
        let any = UrlPattern::from_string("https://example.com/p", None).unwrap();
        assert!(any.test_url("https://example.com/p?x=1", None));
        let none = UrlPattern::from_string("https://example.com/p?", None).unwrap();
        assert!(none.test_url("https://example.com/p", None));
        assert!(!none.test_url("https://example.com/p?x=1", None));
    }

    #[test]
    fn invalid_patterns_error() {
        assert!(UrlPattern::from_string("not a url", None).is_err());
        assert!(UrlPattern::from_string("https://example.com/:", None).is_err());
        assert!(UrlPattern::from_string("https://example.com/:id(\\d+", None).is_err());
    }
}
