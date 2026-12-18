# Crabby Browser service workers design

Status: **wired (Leap-17), clients/messaging/sync/preload
(Leap-18), MessageChannel ports + statechange/updatefound
(Leap-19)** -- phases 1-4 of the plan below landed: `navigator.serviceWorker`
(register/getRegistration(s)/ready/controller) in secure
contexts, script fetch with interception bypass + JS
content-type/scope/`Service-Worker-Allowed` validation,
install/activate lifecycle (`waitUntil`, `skipWaiting`,
waiting updates), a worker realm with no DOM
(`self`/`registration`/`clients.claim`/`importScripts`/
`caches`/`fetch`; `document`/`window`/storage absent), Cache
Storage in page + worker realms (open/has/delete/keys/match,
add/addAll-atomic/put/match/matchAll/delete/keys, quota),
fetch interception at the engine `fetch_kind` choke point for
controlled navigations/subresources/JS `fetch()`
(respondWith re-enters content-type gating; fallthrough on no
respondWith; rejected respondWith is a network error; worker
responses never set cookies or enter the HTTP cache),
persistence under the profile (`service-workers.txt`, atomic,
owner-only), and clear-data/clear-on-exit removal. The
sections below are the original design, kept for the
remaining phases.

Leap-18 landed: live client registry (`clients.matchAll`
with `includeUncontrolled`/`type`, `clients.get`, `claim()`
queueing `controllerchange`, `WindowClient`
id/url/type/frameType/focused/visibilityState/focus;
`client.navigate`/`clients.openWindow` reject
NotSupportedError, labeled), `postMessage` both ways
(page -> worker `message` event with `data`/`origin`/
`source`, worker -> client over a bounded per-client
mailbox delivered at page synchronous checkpoints --
register/postMessage/`startMessages` return), background sync
(`registration.sync.register/getTags`, tags persisted and
de-duplicated, `sync` event dispatched on the next online
opportunity in this synchronous subset -- register call,
activation, controlled fetch -- removed only on fulfilled
waitUntil), navigation preload
(`registration.navigationPreload.enable/disable/
setHeaderValue/getState`, persisted; preload fetch runs
before dispatch with the
`Service-Worker-Navigation-Preload` header, resolves
`preloadResponse`, and serves the navigation when the
worker does not respondWith), a retained worker realm per
scope on the dispatching thread (top-level state and
listeners survive between events; killable on script
update/unregister/clear-data/bounded-cache eviction, per
spec), agent-facade registration listing behind the history
grant plus a confirmed unregister verb, and the `--page sw`
screenshot fixture (seeded offline worker, labeled).

Leap-19 landed: `MessageChannel`/`MessagePort` in page
and worker realms (entangled endpoints, `start()`/
`close()`, `onmessage` implicit start vs `addEventListener`
requiring `start()`, `once`/remove, transfer validation --
source/duplicate/detached/non-port are `DataCloneError`,
a failed clone does not neuter -- and neutering with
silent post on a neutered/closed port), transferred ports
in both SW `postMessage` directions (`event.ports`
materialized in the receiving realm, identity shared with
a port nested in the data), worker `statechange` and
registration `updatefound` firing over identity-cached
facades (same object across registration reads, live
`state` and live `controller`; `updatefound` fires while
the new worker is `installing` so the canonical
statechange-attach pattern works; transitions fire
installed/activating/activated and `redundant` for
superseded, replaced, install-failed and unregistered
workers; handlers only run under their own realm's
interpreter, queueing for that realm's drain otherwise),
container `onmessage`/`oncontrollerchange`/
`removeEventListener`, `skipWaiting()` promotion from a
waiting worker dispatching `activate` at the next
checkpoint with the retained realm (and its ports)
carrying over, and one structured-clone core for
`structuredClone`, `BroadcastChannel` (same name+origin,
page and worker realms, sender excluded, closed-channel
post throws) and origin-checked `window.postMessage`.
Payloads travel as the owned `Send` clone graph in
`src/message_clone.rs` (container node table: cycles and
shared identity survive; `undefined`/`NaN`/`Infinity`/`-0`,
`Map`/`Set`/`Date`/`RegExp` round-trip, getters are read,
class instances clone plain, functions/host objects are
`DataCloneError`) -- the payload half of the `Send` value
model a worker thread needs. Message tasks deliver
realm-correctly at the synchronous drain/checkpoints
(load finish, page-event dispatch, register/postMessage/
`startMessages` return, worker-event drain); a task for a
worker-owned port/channel spins the retained realm, a
task for another page document waits for its drain.
Ports/channels a killed worker realm owned disentangle/
close with it. Bounds, labeled: 64 KiB message payloads,
1 MiB `structuredClone`, 4096 ports, 1024 broadcast
channels, 256 queued messages per port/mailbox, 4096
message tasks; array holes clone as `undefined`.

Still not done, labeled: synchronous dispatch on the
calling (navigation) thread -- a worker thread still needs
the interpreter value model itself to be `Send` (today's
values are `Rc`-based; only message payloads cross as
`Send` data) and an async engine fetch; no push service,
periodic sync, or notifications (`PushManager`,
`registration.pushManager`, `registration.periodicSync`
are absent, pages feature-detect); `messageerror` never
fires (clone failures throw at post time instead);
`updateViaCache` bypasses the HTTP cache for the main
script and imports alike; register() settles after
install/activate in the synchronous subset (so a first
registration's installing->activated sequence is only
observable via `updatefound` on an already-held
registration object); one page document per thread is the
client model (the shell may report more clients through
`service_worker::sw_client_open` directly); real-site
proof against a production service worker is still owed.

## Why this is a big slice, in dependency order

A service worker is a second JS realm with a different global
scope, a persistent registration store, a programmable cache, and
a hook in front of every fetch. Crabby has pieces of all four
(JS subset interpreter, profile persistence, HTTP cache, engine
fetch), but each needs a deliberate extension; landing any one
alone produces a worker that registers and does nothing, which
is worse than no worker (sites then assume offline support).

### 1. Worker global scope in the JS subset (`src/js.rs`)

- A worker runs in its own `Interp` instance with no DOM:
  `self`/`globalThis` is a `ServiceWorkerGlobalScope`, and
  `document`/`window` must be absent (scripts feature-detect on
  this). `install_globals` needs a realm parameter instead of
  unconditionally installing `window`/`document`/`location`.
- Events: `install`, `activate`, `fetch`, `message`, plus
  `ExtendableEvent.waitUntil(promise)` and
  `FetchEvent.respondWith(promise)` / `request` / `clientId`.
  The interpreter already drains timers/promises after load;
  `waitUntil` extends that drain for the event being dispatched.
- APIs the scope needs before real workers run: `caches`
  (Cache Storage, below), `clients` (`matchAll`, `claim`,
  `get`), `registration` (`scope`, `update`, `unregister`,
  `navigationPreload`), `skipWaiting()`, `fetch()` (already in
  the subset, synchronous -- see limits), `importScripts()`
  (synchronous subresource fetch + evaluate in scope),
  `location` (script URL), `navigator` (userAgent/language),
  `console`, timers. `push`/`sync`/`periodicsync` are later;
  registering for them without permission UX would be a lie.
- Lifetime: workers are event-driven and terminable. The model
  keeps `Worker` records, not live interpreters; the wired
  version spins an `Interp` per event dispatch (script
  re-evaluated, top-level state lost -- which matches the spec's
  "workers can be killed at any time" contract and is how sites
  are supposed to write them). Step/depth caps from the JS
  subset apply per dispatch.

### 2. Registration + persistence

- `navigator.serviceWorker.register(script, {scope})` in the
  page realm: validate with `service_worker::validate_registration`
  (secure context, same-origin, scope rules incl.
  `Service-Worker-Allowed`), fetch the script through the engine
  fetch with cache bypass (`updateViaCache` honored: `imports`
  default, `all`, `none`), hash it, and drive
  `Registry::register` + install/activate events.
- Update checks: on navigation to a controlled page, on
  `registration.update()`, and at most once per 24h per
  registration in the background (spec). Byte-compare via the
  stored `script_hash`; identical script is `Unchanged`.
- Persistence: registrations + script bytes under the profile
  dir (`src/profile.rs` conventions: atomic tmp+rename, corrupt
  lines skipped and counted), e.g. `service-workers/` with one
  directory per origin+scope hash. Nothing is written before
  the shell opens a profile, matching the cookie/cache rule.
  Clear-data (`src/tools.rs` `ClearSelection`) gains a
  service-workers/cache-storage selection; clearing cookies for
  an origin must also drop its registrations (spec storage
  partitioning), or a "cleared" site keeps a worker.
- Clients: each tab/document under a scope is a client with an
  id; `controller` is set at navigation time from
  `Registry::controller_for_url` (a page that registers a
  worker is not controlled until reload or `clients.claim()`).
  Waiting workers promote when their scope's client count hits
  zero (`Registry::promote_waiting`) or on `skipWaiting()`.

### 3. Fetch interception (`src/engine.rs`)

- The single choke point is `fetch_kind`: document navigations,
  subresources (CSS/JS/images/webfonts), form submissions and
  JS `fetch()` all pass through it. Before the network/cache
  path, ask `service_worker::decide_fetch` for the document's
  controller; on `Intercept`, dispatch the `fetch` event with a
  `Request` (url, method, headers, mode, destination,
  credentials) and let `respondWith` supply a `Response`.
  No `respondWith` (or a rejected promise) falls through to
  the normal fetch -- never to a synthetic error page, except
  navigations where a rejected `respondWith` is a network
  error per spec.
- The worker's own script update fetch and `importScripts`
  bypass interception (`is_worker_script_update`), as do
  `file:`/`data:`/`crabby:` URLs (secure-context check inside
  `decide_fetch`).
- Responses from a worker re-enter the existing pipeline:
  content-type checks in `fetched_from_parts`, gzip decoding,
  cookie storage from `Set-Cookie` only for network responses
  (a cache-served response must not re-set cookies), HTTP
  cache storage only for network responses.
- Honest limit: engine fetch is synchronous, so a worker's
  `fetch` handler runs on the navigation thread and
  `respondWith(fetch(...))` is a nested synchronous fetch.
  That is functional but blocks the UI exactly like today's
  fetch does; async fetch is a separate engine slice and must
  not be faked here.

### 4. Cache Storage

- `caches.open(name)` / `match` / `has` / `delete` / `keys`,
  `cache.add/addAll/put/match/matchAll/delete/keys`, modeled in
  `service_worker::Cache` (put validation: GET only, no 206,
  no `Vary: *`). `addAll` is atomic: all fetches succeed or
  nothing is stored.
- Storage: per-origin directories under the profile, entries as
  hash-named files (same containment discipline as the HTTP
  cache disk store in `netstate.rs`), with a quota (start at
  64 MiB per origin, matching the HTTP cache cap) and LRU
  eviction that never evicts a cache an active worker just
  opened during install. Opaque (cross-origin no-CORS)
  responses are stored padded in real browsers; until CORS
  exists in the engine, cross-origin `cache.put` of a fetched
  response is refused rather than stored unpadded.
- Cache Storage is *not* the HTTP cache: it is script-visible,
  survives HTTP cache clears, and is cleared only by
  clear-data's storage selection or `caches.delete`.

### 5. Security rules (non-negotiable in the wiring)

- Secure contexts only (https, localhost/loopback http);
  script same-origin; scope no wider than the script directory
  without `Service-Worker-Allowed`; script served with a JS
  content type; `Service-Worker-Allowed` and update fetches
  bypass the HTTP cache per `updateViaCache`.
- A worker can only intercept its scope's URLs, can only read
  its own origin's Cache Storage, and gets no DOM, no cookies
  API (`document.cookie` does not exist in worker scope;
  credentialed `fetch` still sends cookies via the jar).
- CSP: `worker-src`/`script-src` governs registration once CSP
  exists in the engine; until then the page note must not claim
  CSP enforcement.
- The agent facade (`src/agent.rs`) gets read-only registration
  listing behind the history-style grant; unregistering or
  clearing storage is a confirmed control action, audited like
  other destructive verbs. Workers must not become a way for
  page script to act with agent permissions.

## Phased wiring plan

1. **Registry persistence + register()** -- DONE (Leap-17,
   with fetch events in the same bundle):
   page can register, install/activate run, `ready`/`controller`
   resolve, update/waiting lifecycle observable. Page note says
   fetch interception is not wired yet.
2. **Cache Storage** -- DONE (Leap-17): worker + page scope,
   quota + clear-data integration.
3. **Fetch interception** -- DONE (Leap-17) in `fetch_kind`
   for navigations, subresources and JS fetch, with
   `respondWith` fallthrough; navigation preload still owed.
4. **Clients/messaging**: DONE (Leap-18) -- live registry,
   `clients.claim/matchAll/get`, `postMessage` both ways,
   `controllerchange`, background sync tags, navigation
   preload, retained killable realm. Leap-19 completes the
   messaging surface: MessageChannel ports, transferred
   ports, `statechange`/`updatefound` firing,
   structuredClone/BroadcastChannel/window.postMessage on
   the `Send` clone graph.
5. Later, with permission UX and a push service: push,
   periodic sync, notifications. Not before; the APIs stay
   absent until then.

## Test plan for the wiring slices

- Model tests already cover validation/lifecycle/scope/cache
  rules; wiring adds: local-HTTP fixture registering a worker
  that caches an offline page, second navigation served from
  Cache Storage with the server stopped; update flow (v1
  active, v2 waiting, promotion after tab close and via
  `skipWaiting`); scope isolation (worker for `/app/` does not
  intercept `/other/`); insecure/cross-origin registration
  rejects with the modeled errors; clear-data removes
  registrations + caches.
- Screenshot fixture (`--page sw`, Leap-18/19): seeded
  offline worker on a fixture origin, rows computed by the
  page script from the real registration/controller/cache/
  fetch interception/postMessage/MessageChannel port echo/
  structuredClone/BroadcastChannel reply/worker identity,
  labeled as a fixture. Gallery trio remains a shared-lane
  step.
