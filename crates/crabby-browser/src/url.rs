//! Address-bar parsing and URL normalization.
//!
//! Pure string logic (no network, no IDNA/punycode yet — non-ASCII
//! hosts are kept as typed, lowercased; that is a labeled gap for
//! the future engine). The rules mirror what people expect from a
//! Windows-familiar browser address bar:
//!
//! * `crabby://history` and friends are internal pages.
//! * `example.com`, `sub.example.co.uk/path`, `localhost:8080`,
//!   `127.0.0.1:3000` are URLs (https, except localhost/IPs: http).
//! * Anything with spaces, or a single word, is a search.
//! * `javascript:` typed into the bar is refused, not run.
//! * `data:text/html,...` / `data:text/plain,...` typed by the user
//!   are allowed (the engine renders them); page links to `data:`
//!   are refused by the shell, and other data types are refused.
//! * Absolute local paths (`/home/user/page.html`) become file://.

/// Pages the browser shell itself renders. These are real UI, not
/// web content; there is no web engine behind external URLs yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InternalPage {
    Start,
    History,
    Bookmarks,
    Downloads,
    Settings,
    About,
}

impl InternalPage {
    pub fn url(self) -> &'static str {
        match self {
            InternalPage::Start => "crabby://start",
            InternalPage::History => "crabby://history",
            InternalPage::Bookmarks => "crabby://bookmarks",
            InternalPage::Downloads => "crabby://downloads",
            InternalPage::Settings => "crabby://settings",
            InternalPage::About => "crabby://about",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            InternalPage::Start => "New Tab",
            InternalPage::History => "History",
            InternalPage::Bookmarks => "Bookmarks",
            InternalPage::Downloads => "Downloads",
            InternalPage::Settings => "Settings",
            InternalPage::About => "About Crabby Browser",
        }
    }
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "start" | "newtab" | "home" | "" => InternalPage::Start,
            "history" => InternalPage::History,
            "bookmarks" => InternalPage::Bookmarks,
            "downloads" => InternalPage::Downloads,
            "settings" | "privacy" => InternalPage::Settings,
            "about" => InternalPage::About,
            _ => return None,
        })
    }
    pub fn all() -> [InternalPage; 6] {
        [
            InternalPage::Start,
            InternalPage::History,
            InternalPage::Bookmarks,
            InternalPage::Downloads,
            InternalPage::Settings,
            InternalPage::About,
        ]
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedUrl {
    pub scheme: String,
    pub host: String,
    pub port: Option<u16>,
    pub path: String,
    pub query: Option<String>,
    pub fragment: Option<String>,
}

impl ParsedUrl {
    pub fn is_secure(&self) -> bool {
        self.scheme == "https"
    }
    pub fn is_local(&self) -> bool {
        self.host == "localhost" || is_ipv4(&self.host) || self.host == "::1"
    }
    /// `https://example.com` (default ports already stripped).
    pub fn origin(&self) -> String {
        match self.port {
            Some(p) => format!("{}://{}:{}", self.scheme, self.host, p),
            None => format!("{}://{}", self.scheme, self.host),
        }
    }
    pub fn display(&self) -> String {
        let mut s = self.origin();
        s.push_str(&self.path);
        if let Some(q) = &self.query {
            s.push('?');
            s.push_str(q);
        }
        if let Some(f) = &self.fragment {
            s.push('#');
            s.push_str(f);
        }
        s
    }
    /// Short label for tabs/tiles: host without a leading `www.`.
    pub fn host_label(&self) -> &str {
        self.host.strip_prefix("www.").unwrap_or(&self.host)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Address {
    Internal(InternalPage),
    Web(ParsedUrl),
    /// User-typed `data:text/html|text/plain,...` URL.
    Data {
        url: String,
    },
    Search {
        query: String,
        url: ParsedUrl,
    },
    Invalid {
        input: String,
        reason: String,
    },
}

impl Address {
    /// The URL string a tab should record for this address.
    pub fn url_string(&self) -> Option<String> {
        match self {
            Address::Internal(p) => Some(p.url().to_string()),
            Address::Web(u) => Some(u.display()),
            Address::Data { url } => Some(url.clone()),
            Address::Search { url, .. } => Some(url.display()),
            Address::Invalid { .. } => None,
        }
    }
    pub fn suggested_title(&self) -> String {
        match self {
            Address::Internal(p) => p.title().to_string(),
            Address::Web(u) => u.host_label().to_string(),
            Address::Data { .. } => "Data page".to_string(),
            Address::Search { query, .. } => format!("{query} - Search"),
            Address::Invalid { input, .. } => input.clone(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchEngine {
    DuckDuckGo,
    Google,
    Bing,
}

impl SearchEngine {
    pub fn label(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "DuckDuckGo",
            SearchEngine::Google => "Google",
            SearchEngine::Bing => "Bing",
        }
    }
    pub fn template(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "https://duckduckgo.com/?q={query}",
            SearchEngine::Google => "https://www.google.com/search?q={query}",
            SearchEngine::Bing => "https://www.bing.com/search?q={query}",
        }
    }
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name.to_ascii_lowercase().as_str() {
            "duckduckgo" | "ddg" => SearchEngine::DuckDuckGo,
            "google" => SearchEngine::Google,
            "bing" => SearchEngine::Bing,
            _ => return None,
        })
    }
    pub fn name(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "duckduckgo",
            SearchEngine::Google => "google",
            SearchEngine::Bing => "bing",
        }
    }
    pub fn all() -> [SearchEngine; 3] {
        [
            SearchEngine::DuckDuckGo,
            SearchEngine::Google,
            SearchEngine::Bing,
        ]
    }
    pub fn search_url(self, query: &str) -> ParsedUrl {
        let raw = self.template().replace("{query}", &percent_encode(query));
        parse_absolute(&raw).expect("built-in search template parses")
    }
}

pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn is_ipv4(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.len() <= 3 && p.parse::<u8>().is_ok())
}

/// Does this bare token look like a host (optionally `host:port`,
/// optionally followed by `/path`, `?query` or `#frag`)?
fn looks_like_host(token: &str) -> bool {
    let authority = token.split(['/', '?', '#']).next().unwrap_or("");
    let host = match authority.rsplit_once(':') {
        Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => h,
        _ => authority,
    };
    if host == "localhost" || is_ipv4(host) {
        return true;
    }
    // domain.tld — labels of letters/digits/hyphens, alpha TLD >= 2.
    let mut labels = host.split('.');
    let Some(first) = labels.next() else {
        return false;
    };
    let rest: Vec<&str> = labels.collect();
    if rest.is_empty() || first.is_empty() {
        return false;
    }
    let label_ok = |l: &str| {
        !l.is_empty()
            && !l.starts_with('-')
            && !l.ends_with('-')
            && l.chars().all(|c| c.is_alphanumeric() || c == '-')
    };
    label_ok(first)
        && rest.iter().all(|l| label_ok(l))
        && rest
            .last()
            .map(|tld| tld.len() >= 2 && tld.chars().all(|c| c.is_alphabetic()))
            .unwrap_or(false)
}

/// Resolve `.` / `..` segments and guarantee a leading `/`.
fn normalize_path(path: &str) -> String {
    let mut segs: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                segs.pop();
            }
            s => segs.push(s),
        }
    }
    let mut out = String::from("/");
    out.push_str(&segs.join("/"));
    if (path.ends_with('/') || path.ends_with("/.") || path.ends_with("/..")) && !out.ends_with('/')
    {
        out.push('/');
    }
    out.replace(' ', "%20")
}

fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        "ftp" => Some(21),
        _ => None,
    }
}

/// Parse an absolute `scheme://authority/path?query#frag` URL.
/// Returns None for anything malformed or with an empty host
/// (except `file://`, whose host may be empty).
pub fn parse_absolute(raw: &str) -> Option<ParsedUrl> {
    let (scheme, rest) = raw.split_once("://")?;
    let scheme = scheme.to_ascii_lowercase();
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    {
        return None;
    }
    let (before_frag, fragment) = match rest.split_once('#') {
        Some((a, f)) => (a, Some(f.to_string())),
        None => (rest, None),
    };
    let (before_query, query) = match before_frag.split_once('?') {
        Some((a, q)) => (a, Some(q.replace(' ', "+"))),
        None => (before_frag, None),
    };
    // Windows file URLs: file://C:\path, file://C:/path and
    // file:///C:/path all mean the local drive path. Normalize
    // backslashes first so authority/path splitting works.
    let file_rest;
    let before_query = if scheme == "file" {
        file_rest = before_query.replace('\\', "/");
        &file_rest
    } else {
        before_query
    };
    let (authority, path) = match before_query.find('/') {
        Some(i) => (&before_query[..i], &before_query[i..]),
        None => (before_query, "/"),
    };
    if scheme == "file" {
        let drive = authority.len() == 2
            && authority.as_bytes()[0].is_ascii_alphabetic()
            && authority.as_bytes()[1] == b':';
        let (host, path) = if drive {
            (String::new(), format!("/{authority}{path}"))
        } else {
            (authority.to_ascii_lowercase(), path.to_string())
        };
        if host.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return None;
        }
        return Some(ParsedUrl {
            scheme,
            host,
            port: None,
            path: normalize_path(&path),
            query: query.filter(|q| !q.is_empty()),
            fragment: fragment.filter(|f| !f.is_empty()),
        });
    }
    // Strip any userinfo; we never store credentials in history.
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let (host, port) = if let Some(stripped) = authority.strip_prefix('[') {
        // IPv6 literal [::1]:8080
        let (h, tail) = stripped.split_once(']')?;
        let p = match tail.strip_prefix(':') {
            Some(p) => Some(p.parse::<u16>().ok()?),
            None if tail.is_empty() => None,
            None => return None,
        };
        (h.to_ascii_lowercase(), p)
    } else {
        match authority.rsplit_once(':') {
            Some((h, p)) if !p.is_empty() => (h.to_string(), Some(p.parse::<u16>().ok()?)),
            _ => (authority.to_string(), None),
        }
    };
    let host = host.trim_end_matches('.').to_lowercase();
    if host.is_empty() && scheme != "file" {
        return None;
    }
    if host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let port = port.filter(|p| Some(*p) != default_port(&scheme));
    Some(ParsedUrl {
        scheme,
        host,
        port,
        path: normalize_path(path),
        query: query.filter(|q| !q.is_empty()),
        fragment: fragment.filter(|f| !f.is_empty()),
    })
}

/// The one entry point the address bar uses.
pub fn parse_address(input: &str, engine: SearchEngine) -> Address {
    let input = input.trim();
    if input.is_empty() {
        return Address::Internal(InternalPage::Start);
    }
    let lower = input.to_ascii_lowercase();
    if lower == "about:blank" || lower == "about:home" {
        return Address::Internal(InternalPage::Start);
    }
    if let Some(rest) = lower.strip_prefix("crabby://") {
        let name = rest.split(['/', '?', '#']).next().unwrap_or("");
        return match InternalPage::from_name(name) {
            Some(page) => Address::Internal(page),
            None => Address::Invalid {
                input: input.to_string(),
                reason: format!("Unknown internal page: crabby://{name}"),
            },
        };
    }
    if let Some(rest) = lower.strip_prefix("about:") {
        return match InternalPage::from_name(rest) {
            Some(page) => Address::Internal(page),
            None => Address::Invalid {
                input: input.to_string(),
                reason: format!("Unknown internal page: about:{rest}"),
            },
        };
    }
    // Refuse script URLs typed or pasted into the bar.
    for bad in ["javascript:", "vbscript:"] {
        if lower.starts_with(bad) {
            return Address::Invalid {
                input: input.to_string(),
                reason: "Script URLs cannot be opened from the address bar".into(),
            };
        }
    }
    if lower.starts_with("data:") {
        let meta = lower[5..].split(',').next().unwrap_or("");
        let mime = meta.split(';').next().unwrap_or("").trim();
        return if matches!(
            mime,
            "" | "text/html" | "text/plain" | "application/xhtml+xml"
        ) {
            Address::Data {
                url: input.to_string(),
            }
        } else {
            Address::Invalid {
                input: input.to_string(),
                reason: format!("data:{mime} cannot be rendered; only text/html and text/plain"),
            }
        };
    }
    // Absolute local path -> file:// (spaces percent-encoded).
    if input.starts_with('/') {
        let encoded = input.replace(' ', "%20");
        if let Some(url) = parse_absolute(&format!("file://{encoded}")) {
            return Address::Web(url);
        }
    }
    if input.contains("://") {
        return match parse_absolute(input) {
            Some(url) if matches!(url.scheme.as_str(), "http" | "https" | "file") => {
                Address::Web(url)
            }
            Some(url) => Address::Invalid {
                input: input.to_string(),
                reason: format!("Unsupported scheme: {}", url.scheme),
            },
            None => Address::Invalid {
                input: input.to_string(),
                reason: "That does not look like a valid URL".into(),
            },
        };
    }
    if !input.contains(char::is_whitespace) && looks_like_host(input) {
        let authority = input.split(['/', '?', '#']).next().unwrap_or("");
        let host_part = authority.split(':').next().unwrap_or("");
        let scheme = if host_part == "localhost" || is_ipv4(host_part) {
            "http"
        } else {
            "https"
        };
        if let Some(url) = parse_absolute(&format!("{scheme}://{input}")) {
            return Address::Web(url);
        }
    }
    Address::Search {
        query: input.to_string(),
        url: engine.search_url(input),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn web(input: &str) -> ParsedUrl {
        match parse_address(input, SearchEngine::DuckDuckGo) {
            Address::Web(u) => u,
            other => panic!("expected web for {input:?}, got {other:?}"),
        }
    }

    #[test]
    fn bare_domain_gets_https_and_root_path() {
        let u = web("example.com");
        assert_eq!(u.display(), "https://example.com/");
        assert!(u.is_secure());
        assert_eq!(u.host_label(), "example.com");
    }

    #[test]
    fn www_stripped_only_in_label() {
        let u = web("www.CrabbyFiles.com/download");
        assert_eq!(u.host, "www.crabbyfiles.com");
        assert_eq!(u.host_label(), "crabbyfiles.com");
        assert_eq!(u.path, "/download");
    }

    #[test]
    fn localhost_and_ips_use_http_and_keep_port() {
        assert_eq!(
            web("localhost:8080/app").display(),
            "http://localhost:8080/app"
        );
        assert_eq!(web("127.0.0.1:3000").display(), "http://127.0.0.1:3000/");
        assert!(web("localhost").is_local());
    }

    #[test]
    fn default_ports_stripped_custom_kept() {
        assert_eq!(
            web("https://example.com:443/a").display(),
            "https://example.com/a"
        );
        assert_eq!(
            web("http://example.com:80/a").display(),
            "http://example.com/a"
        );
        assert_eq!(web("https://example.com:8443/").port, Some(8443));
    }

    #[test]
    fn dot_segments_resolved() {
        assert_eq!(web("example.com/a/b/../c/./d").path, "/a/c/d");
        assert_eq!(web("example.com/a/..").path, "/");
        assert_eq!(web("example.com/dir/").path, "/dir/");
    }

    #[test]
    fn query_and_fragment_preserved_userinfo_dropped() {
        let u = web("https://user:secret@example.com/p?q=rust+browser#top");
        assert_eq!(u.display(), "https://example.com/p?q=rust+browser#top");
    }

    #[test]
    fn spaces_and_single_words_are_searches() {
        match parse_address("rust browser engine", SearchEngine::DuckDuckGo) {
            Address::Search { query, url } => {
                assert_eq!(query, "rust browser engine");
                assert_eq!(
                    url.display(),
                    "https://duckduckgo.com/?q=rust+browser+engine"
                );
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            parse_address("crabbyfiles", SearchEngine::Google),
            Address::Search { .. }
        ));
        // "file.txt" has a dot but is not a plausible host (txt TLD is
        // alphabetic, so it IS treated as a host — same as mainstream
        // browsers; a version number is not).
        assert!(matches!(
            parse_address("1.2.3", SearchEngine::Bing),
            Address::Search { .. }
        ));
    }

    #[test]
    fn internal_pages() {
        assert_eq!(
            parse_address("crabby://history", SearchEngine::DuckDuckGo),
            Address::Internal(InternalPage::History)
        );
        assert_eq!(
            parse_address("about:blank", SearchEngine::DuckDuckGo),
            Address::Internal(InternalPage::Start)
        );
        assert_eq!(
            parse_address("  ", SearchEngine::DuckDuckGo),
            Address::Internal(InternalPage::Start)
        );
        assert!(matches!(
            parse_address("crabby://nope", SearchEngine::DuckDuckGo),
            Address::Invalid { .. }
        ));
    }

    #[test]
    fn dangerous_schemes_refused() {
        for bad in [
            "javascript:alert(1)",
            "data:image/png;base64,xx",
            "vbscript:x",
        ] {
            assert!(
                matches!(
                    parse_address(bad, SearchEngine::DuckDuckGo),
                    Address::Invalid { .. }
                ),
                "{bad}"
            );
        }
        assert!(matches!(
            parse_address("chrome://settings", SearchEngine::DuckDuckGo),
            Address::Invalid { .. }
        ));
    }

    #[test]
    fn data_and_file_paths_from_address_bar() {
        assert!(matches!(
            parse_address("data:text/html,<h1>Hi</h1>", SearchEngine::DuckDuckGo),
            Address::Data { .. }
        ));
        assert_eq!(
            web("/home/user/my page.html").display(),
            "file:///home/user/my%20page.html"
        );
    }

    #[test]
    fn windows_file_urls_parse_as_local_drive_paths() {
        for raw in [
            "file://C:\\Users\\test\\page.html",
            "file://C:/Users/test/page.html",
            "file:///C:/Users/test/page.html",
        ] {
            let u = parse_absolute(raw).unwrap_or_else(|| panic!("{raw}"));
            assert_eq!(u.host, "", "{raw}");
            assert_eq!(u.path, "/C:/Users/test/page.html", "{raw}");
        }
        let remote = parse_absolute("file://evil.example/etc/passwd").unwrap();
        assert_eq!(remote.host, "evil.example");
    }

    #[test]
    fn percent_encoding() {
        assert_eq!(percent_encode("a b&c=d"), "a+b%26c%3Dd");
        assert_eq!(percent_encode("café"), "caf%C3%A9");
    }
}
