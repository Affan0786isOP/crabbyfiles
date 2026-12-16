//! Service worker registry / lifecycle / cache *model* -- the
//! design slice for service workers. See `SERVICE_WORKER.md`
//! for the full design (worker global scope, fetch
//! interception, Cache Storage persistence, security, phased
//! wiring plan).
//!
//! What is real today: registration validation (secure
//! context, same-origin script, scope rules incl.
//! `Service-Worker-Allowed`), the registration/worker
//! lifecycle state machine, longest-scope controller matching,
//! fetch-interception decision, and a Cache Storage entry
//! model with `put` validation. All pure, all unit-tested.
//!
//! What is *not* done yet: nothing is wired into JS
//! (`navigator.serviceWorker` does not exist, so pages
//! feature-detect and degrade honestly), no worker script is
//! fetched or run, and no fetch is intercepted. Wiring this
//! model to the JS interpreter and engine fetch is the phased
//! plan in SERVICE_WORKER.md; until then this module must not
//! be described as service worker support.

use std::collections::HashMap;

use crate::url::parse_absolute;

/// Secure context for service workers: https anywhere, http
/// only on localhost / loopback. `file:`/`data:`/`crabby:`
/// pages cannot register workers.
pub fn is_secure_context(url: &str) -> bool {
    let Some(parsed) = parse_absolute(url) else {
        return false;
    };
    match parsed.scheme.as_str() {
        "https" => true,
        "http" => {
            parsed.host == "localhost"
                || parsed.host.ends_with(".localhost")
                || parsed.host == "127.0.0.1"
                || parsed.host == "::1"
        }
        _ => false,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SwError {
    /// Page is not a secure context.
    InsecureContext,
    /// Script URL is not same-origin with the page.
    CrossOriginScript,
    /// Scope is not same-origin, or wider than the script's
    /// directory without a `Service-Worker-Allowed` header
    /// permitting it.
    ScopeTooWide,
    /// Malformed URL / fragment in scope or script.
    BadUrl(String),
}

impl std::fmt::Display for SwError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SwError::InsecureContext => {
                write!(f, "service workers require a secure context (https or localhost)")
            }
            SwError::CrossOriginScript => {
                write!(f, "service worker script must be same-origin with the page")
            }
            SwError::ScopeTooWide => write!(
                f,
                "scope is wider than the script directory and no Service-Worker-Allowed header permits it"
            ),
            SwError::BadUrl(why) => write!(f, "bad service worker URL: {why}"),
        }
    }
}

impl std::error::Error for SwError {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegistrationRequest {
    /// Absolute scope URL (always ends in `/`).
    pub scope: String,
    /// Absolute script URL.
    pub script_url: String,
}

fn directory_of(path: &str) -> &str {
    match path.rfind('/') {
        Some(i) => &path[..=i],
        None => "/",
    }
}

/// Validate a `navigator.serviceWorker.register(script, {scope})`
/// call the way the spec's Register algorithm does, minus the
/// fetch itself: secure context, same-origin script, default
/// scope = script directory, explicit scope must be
/// same-origin and no wider than the script directory unless
/// `service_worker_allowed` (the response header value, a
/// path) widens the maximum scope.
pub fn validate_registration(
    page_url: &str,
    script_url: &str,
    scope: Option<&str>,
    service_worker_allowed: Option<&str>,
) -> Result<RegistrationRequest, SwError> {
    if !is_secure_context(page_url) {
        return Err(SwError::InsecureContext);
    }
    let page = parse_absolute(page_url).ok_or_else(|| SwError::BadUrl(page_url.into()))?;
    let script = parse_absolute(script_url).ok_or_else(|| SwError::BadUrl(script_url.into()))?;
    if script.fragment.is_some() {
        return Err(SwError::BadUrl("script URL has a fragment".into()));
    }
    if script.origin() != page.origin() {
        return Err(SwError::CrossOriginScript);
    }
    // Maximum scope path: script directory, or the
    // Service-Worker-Allowed path when it is a prefix of it.
    let script_dir = directory_of(&script.path).to_string();
    let max_scope_path = match service_worker_allowed {
        Some(allowed) if script_dir.starts_with(allowed) => allowed.to_string(),
        _ => script_dir.clone(),
    };
    let scope_path = match scope {
        None => script_dir,
        Some(scope_url) => {
            let scope =
                parse_absolute(scope_url).ok_or_else(|| SwError::BadUrl(scope_url.into()))?;
            if scope.fragment.is_some() {
                return Err(SwError::BadUrl("scope URL has a fragment".into()));
            }
            if scope.origin() != page.origin() {
                return Err(SwError::ScopeTooWide);
            }
            let mut path = scope.path.clone();
            if !path.ends_with('/') {
                path.push('/');
            }
            if !path.starts_with(&max_scope_path) {
                return Err(SwError::ScopeTooWide);
            }
            path
        }
    };
    Ok(RegistrationRequest {
        scope: format!("{}{}", page.origin(), scope_path),
        script_url: script.display(),
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerState {
    Installing,
    /// Installed, waiting for existing clients to close (or
    /// `skipWaiting()`).
    Waiting,
    Activating,
    Activated,
    Redundant,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worker {
    pub id: u64,
    pub script_url: String,
    /// Hash of the script bytes this worker was installed
    /// from; an update check compares against it.
    pub script_hash: u64,
    pub state: WorkerState,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Registration {
    pub scope: String,
    pub script_url: String,
    pub installing: Option<Worker>,
    pub waiting: Option<Worker>,
    pub active: Option<Worker>,
}

impl Registration {
    /// The worker controlling pages under this scope, if any.
    pub fn controller(&self) -> Option<&Worker> {
        self.active
            .as_ref()
            .filter(|w| w.state == WorkerState::Activated)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegisterOutcome {
    /// First registration for this scope; worker installing.
    New,
    /// Script changed; new worker installing (will wait
    /// behind the active worker unless it skips waiting).
    Updated,
    /// Same script hash as the newest worker; no install.
    Unchanged,
}

/// In-memory registration registry. Persistence (profile dir)
/// and client tracking are wiring-phase work; see
/// SERVICE_WORKER.md.
#[derive(Clone, Debug, Default)]
pub struct Registry {
    registrations: Vec<Registration>,
    next_id: u64,
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn registrations(&self) -> &[Registration] {
        &self.registrations
    }

    /// Register (or update) a worker. `script_hash` is over
    /// the fetched script bytes; the caller fetches with
    /// cache bypass per the update algorithm.
    pub fn register(&mut self, request: &RegistrationRequest, script_hash: u64) -> RegisterOutcome {
        self.next_id += 1;
        let worker = Worker {
            id: self.next_id,
            script_url: request.script_url.clone(),
            script_hash,
            state: WorkerState::Installing,
        };
        match self
            .registrations
            .iter_mut()
            .find(|r| r.scope == request.scope)
        {
            None => {
                self.registrations.push(Registration {
                    scope: request.scope.clone(),
                    script_url: request.script_url.clone(),
                    installing: Some(worker),
                    waiting: None,
                    active: None,
                });
                RegisterOutcome::New
            }
            Some(reg) => {
                let newest_hash = reg
                    .installing
                    .as_ref()
                    .or(reg.waiting.as_ref())
                    .or(reg.active.as_ref())
                    .map(|w| w.script_hash);
                if newest_hash == Some(script_hash) && reg.script_url == request.script_url {
                    return RegisterOutcome::Unchanged;
                }
                reg.script_url = request.script_url.clone();
                // A superseded installing/waiting worker goes
                // redundant; the active worker keeps serving.
                reg.installing = Some(worker);
                reg.waiting = None;
                RegisterOutcome::Updated
            }
        }
    }

    fn registration_mut(&mut self, scope: &str) -> Option<&mut Registration> {
        self.registrations.iter_mut().find(|r| r.scope == scope)
    }

    /// `install` event succeeded. First worker for a scope
    /// activates immediately; an update waits unless
    /// `skip_waiting` (from `self.skipWaiting()`) or there
    /// are no controlled clients left.
    pub fn install_succeeded(
        &mut self,
        scope: &str,
        skip_waiting: bool,
        has_clients: bool,
    ) -> Option<WorkerState> {
        let reg = self.registration_mut(scope)?;
        let mut worker = reg.installing.take()?;
        if reg.active.is_none() || skip_waiting || !has_clients {
            worker.state = WorkerState::Activating;
            // Replaced active worker is dropped here; in the
            // wired version it goes redundant once its last
            // client unloads.
            reg.active = Some(worker);
            reg.waiting = None;
            Some(WorkerState::Activating)
        } else {
            worker.state = WorkerState::Waiting;
            reg.waiting = Some(worker);
            Some(WorkerState::Waiting)
        }
    }

    /// `install` event failed (`waitUntil` rejected): the
    /// installing worker goes redundant; a first registration
    /// with no other worker is removed entirely.
    pub fn install_failed(&mut self, scope: &str) {
        if let Some(reg) = self.registration_mut(scope) {
            reg.installing = None;
            if reg.active.is_none() && reg.waiting.is_none() {
                self.registrations.retain(|r| r.scope != scope);
            }
        }
    }

    /// `activate` event succeeded: worker now controls its
    /// scope.
    pub fn activate_succeeded(&mut self, scope: &str) -> Option<WorkerState> {
        let reg = self.registration_mut(scope)?;
        let active = reg.active.as_mut()?;
        if active.state == WorkerState::Activating {
            active.state = WorkerState::Activated;
        }
        Some(active.state)
    }

    /// Promote a waiting worker (all clients closed, or
    /// `skipWaiting()` called from the waiting worker).
    pub fn promote_waiting(&mut self, scope: &str) -> bool {
        let Some(reg) = self.registration_mut(scope) else {
            return false;
        };
        let Some(mut worker) = reg.waiting.take() else {
            return false;
        };
        worker.state = WorkerState::Activating;
        reg.active = Some(worker);
        true
    }

    /// `registration.unregister()`. Returns whether a
    /// registration existed. In the wired version the active
    /// worker keeps controlling already-open clients until
    /// they unload; the model drops it immediately and the
    /// design doc calls out the difference.
    pub fn unregister(&mut self, scope: &str) -> bool {
        let before = self.registrations.len();
        self.registrations.retain(|r| r.scope != scope);
        self.registrations.len() != before
    }

    /// Registration whose scope is the longest prefix of
    /// `url` (same origin, path prefix), per spec matching.
    pub fn registration_for_url(&self, url: &str) -> Option<&Registration> {
        let parsed = parse_absolute(url)?;
        self.registrations
            .iter()
            .filter(|reg| {
                parse_absolute(&reg.scope).is_some_and(|scope| {
                    scope.origin() == parsed.origin() && parsed.path.starts_with(&scope.path)
                })
            })
            .max_by_key(|reg| reg.scope.len())
    }

    /// The activated worker controlling `url`, if any.
    pub fn controller_for_url(&self, url: &str) -> Option<&Worker> {
        self.registration_for_url(url)?.controller()
    }
}

/// Whether an engine fetch should be offered to a worker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FetchDecision {
    /// No controller, non-http(s), or bypass: fetch normally.
    Passthrough,
    /// Offer to this worker's `fetch` event; if it does not
    /// call `respondWith`, the fetch falls through to network.
    Intercept { scope: String, worker_id: u64 },
}

/// Decide interception for one fetch. The worker script
/// update fetch itself always bypasses (a worker must not
/// intercept its own update), as do non-http(s) URLs.
pub fn decide_fetch(
    registry: &Registry,
    url: &str,
    is_worker_script_update: bool,
) -> FetchDecision {
    if is_worker_script_update || !is_secure_context(url) {
        return FetchDecision::Passthrough;
    }
    match registry.registration_for_url(url) {
        Some(reg) => match reg.controller() {
            Some(worker) => FetchDecision::Intercept {
                scope: reg.scope.clone(),
                worker_id: worker.id,
            },
            None => FetchDecision::Passthrough,
        },
        None => FetchDecision::Passthrough,
    }
}

/// One Cache Storage entry (request URL -> response). Bodies
/// are bytes; headers are (name, value) pairs as fetched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CachedResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Cache Storage model for one named cache. Persistence,
/// quota and origin partitioning are wiring-phase work.
#[derive(Clone, Debug, Default)]
pub struct Cache {
    pub name: String,
    entries: HashMap<String, CachedResponse>,
}

impl Cache {
    pub fn new(name: &str) -> Self {
        Cache {
            name: name.to_string(),
            entries: HashMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `cache.put(request, response)` validation: only GET,
    /// no 206 partial content, no `Vary: *` -- the spec
    /// rejects all three with a TypeError.
    pub fn put(&mut self, method: &str, url: &str, response: CachedResponse) -> Result<(), String> {
        if !method.eq_ignore_ascii_case("GET") {
            return Err("Cache.put only accepts GET requests".into());
        }
        if response.status == 206 {
            return Err("Cache.put rejects 206 partial responses".into());
        }
        if response
            .headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("vary") && value.trim() == "*")
        {
            return Err("Cache.put rejects Vary: * responses".into());
        }
        self.entries.insert(url.to_string(), response);
        Ok(())
    }

    /// `cache.match(request, {ignoreSearch})`.
    pub fn match_url(&self, url: &str, ignore_search: bool) -> Option<&CachedResponse> {
        if let Some(hit) = self.entries.get(url) {
            return Some(hit);
        }
        if ignore_search {
            let base = url.split('?').next().unwrap_or(url);
            return self
                .entries
                .iter()
                .find(|(key, _)| key.split('?').next() == Some(base))
                .map(|(_, value)| value);
        }
        None
    }

    pub fn delete(&mut self, url: &str) -> bool {
        self.entries.remove(url).is_some()
    }

    pub fn keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.entries.keys().cloned().collect();
        keys.sort();
        keys
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(scope: &str, script: &str) -> RegistrationRequest {
        RegistrationRequest {
            scope: scope.into(),
            script_url: script.into(),
        }
    }

    #[test]
    fn secure_context_rules() {
        assert!(is_secure_context("https://example.com/"));
        assert!(is_secure_context("http://localhost:8080/"));
        assert!(is_secure_context("http://127.0.0.1/"));
        assert!(!is_secure_context("http://example.com/"));
        assert!(!is_secure_context("file:///tmp/page.html"));
        assert!(!is_secure_context("data:text/html,hi"));
    }

    #[test]
    fn registration_validation_scope_rules() {
        // Default scope = script directory.
        let ok = validate_registration(
            "https://example.com/app/page.html",
            "https://example.com/app/sw.js",
            None,
            None,
        )
        .unwrap();
        assert_eq!(ok.scope, "https://example.com/app/");
        // Narrower explicit scope is fine.
        let ok = validate_registration(
            "https://example.com/app/page.html",
            "https://example.com/app/sw.js",
            Some("https://example.com/app/sub/"),
            None,
        )
        .unwrap();
        assert_eq!(ok.scope, "https://example.com/app/sub/");
        // Wider scope rejected without the header, allowed with.
        assert_eq!(
            validate_registration(
                "https://example.com/app/page.html",
                "https://example.com/app/sw.js",
                Some("https://example.com/"),
                None,
            ),
            Err(SwError::ScopeTooWide)
        );
        let ok = validate_registration(
            "https://example.com/app/page.html",
            "https://example.com/app/sw.js",
            Some("https://example.com/"),
            Some("/"),
        )
        .unwrap();
        assert_eq!(ok.scope, "https://example.com/");
        // Cross-origin script and insecure page rejected.
        assert_eq!(
            validate_registration(
                "https://example.com/",
                "https://cdn.example.com/sw.js",
                None,
                None,
            ),
            Err(SwError::CrossOriginScript)
        );
        assert_eq!(
            validate_registration(
                "http://example.com/",
                "http://example.com/sw.js",
                None,
                None,
            ),
            Err(SwError::InsecureContext)
        );
    }

    #[test]
    fn lifecycle_first_install_activates_update_waits() {
        let mut registry = Registry::new();
        let request = req("https://example.com/", "https://example.com/sw.js");
        assert_eq!(registry.register(&request, 1), RegisterOutcome::New);
        assert_eq!(
            registry.install_succeeded("https://example.com/", false, true),
            Some(WorkerState::Activating)
        );
        assert_eq!(
            registry.activate_succeeded("https://example.com/"),
            Some(WorkerState::Activated)
        );
        assert!(registry
            .controller_for_url("https://example.com/page")
            .is_some());
        // Same script: no update. Changed script: waits.
        assert_eq!(registry.register(&request, 1), RegisterOutcome::Unchanged);
        assert_eq!(registry.register(&request, 2), RegisterOutcome::Updated);
        assert_eq!(
            registry.install_succeeded("https://example.com/", false, true),
            Some(WorkerState::Waiting)
        );
        // Old worker still controls until promotion.
        assert_eq!(
            registry
                .controller_for_url("https://example.com/page")
                .unwrap()
                .script_hash,
            1
        );
        assert!(registry.promote_waiting("https://example.com/"));
        registry.activate_succeeded("https://example.com/");
        assert_eq!(
            registry
                .controller_for_url("https://example.com/page")
                .unwrap()
                .script_hash,
            2
        );
        // skipWaiting path.
        assert_eq!(registry.register(&request, 3), RegisterOutcome::Updated);
        assert_eq!(
            registry.install_succeeded("https://example.com/", true, true),
            Some(WorkerState::Activating)
        );
        assert!(registry.unregister("https://example.com/"));
        assert!(registry
            .controller_for_url("https://example.com/page")
            .is_none());
    }

    #[test]
    fn failed_first_install_removes_registration() {
        let mut registry = Registry::new();
        let request = req("https://example.com/", "https://example.com/sw.js");
        registry.register(&request, 1);
        registry.install_failed("https://example.com/");
        assert!(registry.registrations().is_empty());
    }

    #[test]
    fn longest_scope_wins_and_fetch_decision() {
        let mut registry = Registry::new();
        for (scope, script) in [
            ("https://example.com/", "https://example.com/sw.js"),
            ("https://example.com/app/", "https://example.com/app/sw.js"),
        ] {
            registry.register(&req(scope, script), 1);
            registry.install_succeeded(scope, false, false);
            registry.activate_succeeded(scope);
        }
        let reg = registry
            .registration_for_url("https://example.com/app/page")
            .unwrap();
        assert_eq!(reg.scope, "https://example.com/app/");
        match decide_fetch(&registry, "https://example.com/app/page", false) {
            FetchDecision::Intercept { scope, .. } => {
                assert_eq!(scope, "https://example.com/app/")
            }
            other => panic!("expected intercept, got {other:?}"),
        }
        // Script update fetch and insecure URLs bypass.
        assert_eq!(
            decide_fetch(&registry, "https://example.com/app/sw.js", true),
            FetchDecision::Passthrough
        );
        assert_eq!(
            decide_fetch(&registry, "http://example.com/app/page", false),
            FetchDecision::Passthrough
        );
        assert_eq!(
            decide_fetch(&registry, "https://other.example.com/", false),
            FetchDecision::Passthrough
        );
    }

    #[test]
    fn cache_put_validation_and_match() {
        let mut cache = Cache::new("v1");
        let resp = CachedResponse {
            status: 200,
            headers: vec![("content-type".into(), "text/html".into())],
            body: b"hi".to_vec(),
        };
        assert!(cache
            .put("POST", "https://example.com/", resp.clone())
            .is_err());
        let mut partial = resp.clone();
        partial.status = 206;
        assert!(cache.put("GET", "https://example.com/", partial).is_err());
        let mut vary = resp.clone();
        vary.headers.push(("Vary".into(), "*".into()));
        assert!(cache.put("GET", "https://example.com/", vary).is_err());
        cache
            .put("GET", "https://example.com/page?v=1", resp)
            .unwrap();
        assert!(cache
            .match_url("https://example.com/page?v=1", false)
            .is_some());
        assert!(cache
            .match_url("https://example.com/page?v=2", false)
            .is_none());
        assert!(cache
            .match_url("https://example.com/page?v=2", true)
            .is_some());
        assert!(cache.delete("https://example.com/page?v=1"));
        assert!(cache.is_empty());
    }
}
