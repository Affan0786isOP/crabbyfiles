//! OAuth2 design + pure building blocks for mail providers that
//! no longer accept passwords (Google, Microsoft, Yahoo).
//!
//! What is implemented and tested here:
//! - provider presets (authorization/token endpoints, IMAP/SMTP
//!   scopes, server hosts),
//! - PKCE (RFC 7636, S256) verifier/challenge generation from OS
//!   randomness (`foundation::tls::fill_random`),
//! - authorization URL construction (loopback redirect,
//!   `access_type=offline` + `prompt=consent` where needed so a
//!   refresh token is actually issued),
//! - redirect-callback parsing with `state` validation,
//! - token-exchange / refresh request bodies and token-response
//!   parsing (flat JSON, own parser),
//! - [`TokenSet`] expiry/refresh decisions with redacted Debug,
//! - the SASL XOAUTH2 initial response used by
//!   `protocol::ImapClient::authenticate_xoauth2` and
//!   `protocol::SmtpClient::authenticate_xoauth2`.
//!
//! What is deliberately NOT here yet (see
//! docs/CRABBY_MAIL_OAUTH.md): a registered OAuth client id
//! (Crabby must register with each provider; no client secret is
//! shipped or embedded), the loopback redirect listener + system
//! browser launch in the GUI, OS-keychain storage of refresh
//! tokens, and the live HTTPS token exchange. Until those land,
//! the account dialog must not offer an OAuth button that cannot
//! complete; password/app-password auth remains the offered path
//! and XOAUTH2 is exercised only with tokens obtained elsewhere.

use std::fmt;

use crate::base64_encode;

/// A mail provider with OAuth2 + IMAP/SMTP.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OAuthProvider {
    pub id: &'static str,
    pub name: &'static str,
    pub authorization_endpoint: &'static str,
    pub token_endpoint: &'static str,
    /// Scopes for IMAP + SMTP submission.
    pub scopes: &'static [&'static str],
    pub imap_host: &'static str,
    pub smtp_host: &'static str,
    /// Extra authorization parameters (e.g. Google needs
    /// access_type=offline to issue a refresh token).
    pub extra_auth_params: &'static [(&'static str, &'static str)],
}

pub const GOOGLE: OAuthProvider = OAuthProvider {
    id: "google",
    name: "Google (Gmail)",
    authorization_endpoint: "https://accounts.google.com/o/oauth2/v2/auth",
    token_endpoint: "https://oauth2.googleapis.com/token",
    scopes: &["https://mail.google.com/"],
    imap_host: "imap.gmail.com",
    smtp_host: "smtp.gmail.com",
    extra_auth_params: &[("access_type", "offline"), ("prompt", "consent")],
};

pub const MICROSOFT: OAuthProvider = OAuthProvider {
    id: "microsoft",
    name: "Microsoft (Outlook / Microsoft 365)",
    authorization_endpoint: "https://login.microsoftonline.com/common/oauth2/v2.0/authorize",
    token_endpoint: "https://login.microsoftonline.com/common/oauth2/v2.0/token",
    scopes: &[
        "https://outlook.office.com/IMAP.AccessAsUser.All",
        "https://outlook.office.com/SMTP.Send",
        "offline_access",
    ],
    imap_host: "outlook.office365.com",
    smtp_host: "smtp.office365.com",
    extra_auth_params: &[],
};

pub const YAHOO: OAuthProvider = OAuthProvider {
    id: "yahoo",
    name: "Yahoo Mail",
    authorization_endpoint: "https://api.login.yahoo.com/oauth2/request_auth",
    token_endpoint: "https://api.login.yahoo.com/oauth2/get_token",
    scopes: &["mail-w"],
    imap_host: "imap.mail.yahoo.com",
    smtp_host: "smtp.mail.yahoo.com",
    extra_auth_params: &[],
};

pub const PROVIDERS: [OAuthProvider; 3] = [GOOGLE, MICROSOFT, YAHOO];

pub fn provider_by_id(id: &str) -> Option<OAuthProvider> {
    PROVIDERS.iter().find(|p| p.id == id).copied()
}

/// Guess a provider from an email domain (gmail.com,
/// outlook.com/hotmail.com/live.com, yahoo.*). Custom domains
/// return None: the user picks explicitly.
pub fn provider_for_email(email: &str) -> Option<OAuthProvider> {
    let domain = email.rsplit('@').next()?.to_ascii_lowercase();
    match domain.as_str() {
        "gmail.com" | "googlemail.com" => Some(GOOGLE),
        "outlook.com" | "hotmail.com" | "live.com" | "msn.com" => Some(MICROSOFT),
        d if d == "yahoo.com" || d.starts_with("yahoo.") || d == "ymail.com" => Some(YAHOO),
        _ => None,
    }
}

fn base64url(data: &[u8]) -> String {
    base64_encode(data)
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_string()
}

fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn url_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(v) => out.push(v),
                    Err(_) => out.push(bytes[i]),
                }
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// PKCE verifier + S256 challenge. The verifier is a secret
/// until the token exchange; Debug is redacted.
pub struct Pkce {
    pub verifier: String,
    pub challenge: String,
}

impl fmt::Debug for Pkce {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Pkce { verifier: <redacted>, challenge: <redacted> }")
    }
}

impl Pkce {
    /// From caller-supplied entropy (32+ bytes recommended).
    pub fn from_entropy(entropy: &[u8]) -> Pkce {
        let verifier = base64url(entropy);
        let challenge = base64url(&foundation::crypto::sha256(verifier.as_bytes()));
        Pkce {
            verifier,
            challenge,
        }
    }

    /// From OS randomness.
    pub fn generate() -> Result<Pkce, String> {
        let mut entropy = [0u8; 32];
        foundation::tls::fill_random(&mut entropy)
            .map_err(|e| format!("OS randomness unavailable: {e}"))?;
        Ok(Pkce::from_entropy(&entropy))
    }
}

/// Random `state` value for CSRF protection on the redirect.
pub fn generate_state() -> Result<String, String> {
    let mut entropy = [0u8; 16];
    foundation::tls::fill_random(&mut entropy)
        .map_err(|e| format!("OS randomness unavailable: {e}"))?;
    Ok(base64url(&entropy))
}

/// Loopback redirect URI (RFC 8252 installed-app flow). The GUI
/// will listen on 127.0.0.1:<port> for exactly one callback.
pub fn loopback_redirect_uri(port: u16) -> String {
    format!("http://127.0.0.1:{port}/oauth/callback")
}

/// Build the authorization URL to open in the system browser.
pub fn authorization_url(
    provider: &OAuthProvider,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    pkce: &Pkce,
    login_hint: Option<&str>,
) -> String {
    let mut params: Vec<(String, String)> = vec![
        ("client_id".into(), client_id.into()),
        ("redirect_uri".into(), redirect_uri.into()),
        ("response_type".into(), "code".into()),
        ("scope".into(), provider.scopes.join(" ")),
        ("state".into(), state.into()),
        ("code_challenge".into(), pkce.challenge.clone()),
        ("code_challenge_method".into(), "S256".into()),
    ];
    for (k, v) in provider.extra_auth_params {
        params.push((k.to_string(), v.to_string()));
    }
    if let Some(hint) = login_hint {
        if !hint.is_empty() {
            params.push(("login_hint".into(), hint.into()));
        }
    }
    let query = params
        .iter()
        .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{}?{}", provider.authorization_endpoint, query)
}

/// Parsed loopback redirect callback.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Callback {
    Code(String),
    Error { error: String, description: String },
}

/// Parse `GET /oauth/callback?code=..&state=..` (full URL or
/// just the query string), validating `state` exactly.
pub fn parse_callback(input: &str, expected_state: &str) -> Result<Callback, String> {
    let query = input.split('?').nth(1).unwrap_or(input);
    let query = query.split('#').next().unwrap_or(query);
    let mut code = None;
    let mut state = None;
    let mut error = None;
    let mut description = String::new();
    for pair in query.split('&') {
        let Some((k, v)) = pair.split_once('=') else {
            continue;
        };
        match k {
            "code" => code = Some(url_decode(v)),
            "state" => state = Some(url_decode(v)),
            "error" => error = Some(url_decode(v)),
            "error_description" => description = url_decode(v),
            _ => {}
        }
    }
    if state.as_deref() != Some(expected_state) {
        return Err("OAuth state mismatch; refusing the callback".into());
    }
    if let Some(error) = error {
        return Ok(Callback::Error { error, description });
    }
    match code {
        Some(code) if !code.is_empty() => Ok(Callback::Code(code)),
        _ => Err("OAuth callback carried no code".into()),
    }
}

/// Form body for the authorization-code exchange. Installed-app
/// clients have no secret (PKCE proves possession instead);
/// `client_secret` is only for providers that issue one to
/// desktop clients and must never be embedded in source.
pub fn token_exchange_body(client_id: &str, code: &str, redirect_uri: &str, pkce: &Pkce) -> String {
    [
        ("client_id", client_id),
        ("code", code),
        ("redirect_uri", redirect_uri),
        ("grant_type", "authorization_code"),
        ("code_verifier", &pkce.verifier),
    ]
    .iter()
    .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
    .collect::<Vec<_>>()
    .join("&")
}

/// Form body for a refresh-token grant.
pub fn refresh_body(provider: &OAuthProvider, client_id: &str, refresh_token: &str) -> String {
    [
        ("client_id", client_id),
        ("refresh_token", refresh_token),
        ("grant_type", "refresh_token"),
        ("scope", &provider.scopes.join(" ")),
    ]
    .iter()
    .map(|(k, v)| format!("{}={}", url_encode(k), url_encode(v)))
    .collect::<Vec<_>>()
    .join("&")
}

/// Access + refresh tokens with expiry. Debug is redacted;
/// tokens must never reach the mailbox JSON store or logs.
/// Refresh tokens belong in the OS keychain (not yet wired).
pub struct TokenSet {
    pub access_token: String,
    pub refresh_token: Option<String>,
    /// Unix seconds when the access token expires.
    pub expires_at_unix: i64,
    pub scope: String,
}

impl fmt::Debug for TokenSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "TokenSet {{ access_token: <redacted>, refresh_token: {}, expires_at_unix: {} }}",
            if self.refresh_token.is_some() {
                "<redacted>"
            } else {
                "none"
            },
            self.expires_at_unix
        )
    }
}

impl TokenSet {
    /// Refresh a little early so a sync never starts with a
    /// token that dies mid-connect.
    pub fn needs_refresh(&self, now_unix: i64) -> bool {
        now_unix + 120 >= self.expires_at_unix
    }
    pub fn can_refresh(&self) -> bool {
        self.refresh_token
            .as_deref()
            .map(|t| !t.is_empty())
            .unwrap_or(false)
    }
}

/// Parse a token-endpoint JSON response (flat object). Keeps a
/// previous refresh token when the response omits one (Google
/// does this on refresh).
pub fn parse_token_response(
    json: &str,
    now_unix: i64,
    previous_refresh: Option<String>,
) -> Result<TokenSet, String> {
    if let Some(error) = json_string(json, "error") {
        let description = json_string(json, "error_description").unwrap_or_default();
        return Err(format!("OAuth token error: {error} {description}")
            .trim()
            .to_string());
    }
    let access_token = json_string(json, "access_token")
        .filter(|t| !t.is_empty())
        .ok_or_else(|| "token response carried no access_token".to_string())?;
    let expires_in = json_number(json, "expires_in").unwrap_or(3600);
    Ok(TokenSet {
        access_token,
        refresh_token: json_string(json, "refresh_token")
            .filter(|t| !t.is_empty())
            .or(previous_refresh),
        expires_at_unix: now_unix + expires_in,
        scope: json_string(json, "scope").unwrap_or_default(),
    })
}

/// Minimal flat-JSON string field reader (handles \" and \\
/// escapes; nested objects are not expected in token responses).
fn json_string(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let at = json.find(&needle)? + needle.len();
    let rest = json[at..].trim_start().strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = rest.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                'r' => out.push('\r'),
                other => out.push(other),
            },
            c => out.push(c),
        }
    }
    None
}

fn json_number(json: &str, key: &str) -> Option<i64> {
    let needle = format!("\"{key}\"");
    let at = json.find(&needle)? + needle.len();
    let rest = json[at..].trim_start().strip_prefix(':')?.trim_start();
    let digits: String = rest
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '-')
        .collect();
    digits.parse::<i64>().ok()
}

/// SASL XOAUTH2 initial response (base64), shared by IMAP
/// AUTHENTICATE and SMTP AUTH.
pub fn xoauth2_initial_response(username: &str, access_token: &str) -> String {
    base64_encode(format!("user={username}\x01auth=Bearer {access_token}\x01\x01").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_rfc7636_test_vector() {
        // RFC 7636 appendix B.
        let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
        let challenge = base64url(&foundation::crypto::sha256(verifier.as_bytes()));
        assert_eq!(challenge, "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM");
        let pkce = Pkce::from_entropy(&[7u8; 32]);
        assert_eq!(pkce.verifier.len(), 43);
        assert!(!format!("{pkce:?}").contains(&pkce.verifier));
    }

    #[test]
    fn authorization_url_and_callback() {
        let pkce = Pkce::from_entropy(&[1u8; 32]);
        let url = authorization_url(
            &GOOGLE,
            "client-123",
            &loopback_redirect_uri(8765),
            "state-xyz",
            &pkce,
            Some("demo@gmail.com"),
        );
        assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("access_type=offline"));
        assert!(url.contains("redirect_uri=http%3A%2F%2F127.0.0.1%3A8765%2Foauth%2Fcallback"));
        assert_eq!(
            parse_callback(
                "http://127.0.0.1:8765/oauth/callback?code=abc%2F123&state=state-xyz",
                "state-xyz"
            ),
            Ok(Callback::Code("abc/123".into()))
        );
        assert!(parse_callback("?code=abc&state=wrong", "state-xyz").is_err());
        assert_eq!(
            parse_callback("?error=access_denied&state=state-xyz", "state-xyz"),
            Ok(Callback::Error {
                error: "access_denied".into(),
                description: String::new()
            })
        );
    }

    #[test]
    fn token_bodies_and_response() {
        let pkce = Pkce::from_entropy(&[2u8; 32]);
        let body = token_exchange_body("client-123", "code-1", &loopback_redirect_uri(8765), &pkce);
        assert!(body.contains("grant_type=authorization_code"));
        assert!(body.contains(&format!("code_verifier={}", pkce.verifier)));
        let refresh = refresh_body(&MICROSOFT, "client-123", "refresh-1");
        assert!(refresh.contains("grant_type=refresh_token"));
        assert!(refresh.contains("offline_access"));

        let tokens = parse_token_response(
            r#"{"access_token":"ya29.fake","expires_in":3599,"refresh_token":"1//fake","scope":"https://mail.google.com/","token_type":"Bearer"}"#,
            1_000,
            None,
        )
        .unwrap();
        assert_eq!(tokens.expires_at_unix, 4_599);
        assert!(!tokens.needs_refresh(1_000));
        assert!(tokens.needs_refresh(4_500));
        assert!(tokens.can_refresh());
        assert!(!format!("{tokens:?}").contains("ya29.fake"));
        // Refresh response without a new refresh token keeps the old.
        let refreshed = parse_token_response(
            r#"{"access_token":"ya29.new","expires_in":3600}"#,
            5_000,
            tokens.refresh_token.clone(),
        )
        .unwrap();
        assert_eq!(refreshed.refresh_token.as_deref(), Some("1//fake"));
        assert!(parse_token_response(
            r#"{"error":"invalid_grant","error_description":"expired"}"#,
            0,
            None
        )
        .is_err());
    }

    #[test]
    fn provider_guess_and_xoauth2() {
        assert_eq!(provider_for_email("a@gmail.com"), Some(GOOGLE));
        assert_eq!(provider_for_email("a@outlook.com"), Some(MICROSOFT));
        assert_eq!(provider_for_email("a@yahoo.co.uk"), Some(YAHOO));
        assert_eq!(provider_for_email("a@example.com"), None);
        let initial = xoauth2_initial_response("demo@gmail.com", "token-1");
        let decoded = crate::base64_decode(&initial).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&decoded),
            "user=demo@gmail.com\x01auth=Bearer token-1\x01\x01"
        );
    }
}
