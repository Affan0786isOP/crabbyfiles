//! Shared escaping for the crate's tab-separated text stores
//! (failure learning, prefix registry, profiles, VM images).
//! Fields may contain spaces and paths, never raw tabs/newlines.

pub(crate) fn esc(field: &str) -> String {
    let mut out = String::with_capacity(field.len());
    for ch in field.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            _ => out.push(ch),
        }
    }
    out
}

pub(crate) fn unesc(field: &str) -> String {
    let mut out = String::with_capacity(field.len());
    let mut chars = field.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('t') => out.push('\t'),
                Some('n') => out.push('\n'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// `Some(true)`/`Some(false)`/`None` as `1`/`0`/`-` for tri-state
/// profile fields (unset means "inherit", which must round-trip
/// distinctly from an explicit off).
pub(crate) fn tri(v: Option<bool>) -> &'static str {
    match v {
        Some(true) => "1",
        Some(false) => "0",
        None => "-",
    }
}

pub(crate) fn parse_tri(s: &str) -> Option<Option<bool>> {
    match s {
        "1" => Some(Some(true)),
        "0" => Some(Some(false)),
        "-" => Some(None),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_round_trips() {
        for s in [
            "plain",
            "a\tb",
            "back\\slash",
            "line\nbreak",
            "C:\\Games\\x.exe",
        ] {
            assert_eq!(unesc(&esc(s)), s);
        }
        assert_eq!(parse_tri(tri(Some(true))), Some(Some(true)));
        assert_eq!(parse_tri(tri(None)), Some(None));
        assert_eq!(parse_tri("?"), None);
    }
}
