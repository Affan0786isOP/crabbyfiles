# Crabby Browser JS architecture decision

Status: first slice on `gap/browser-js`; second slice
(classes/modules/regex/async, SVG decode, webfonts design) on
`next/browser-js2-svg-webfonts` (`src/js.rs`, `src/regex.rs`,
`src/webfonts.rs`, `crates/render/src/svg.rs`).

## Decision

Crabby Browser gets its own tree-walking JavaScript subset
interpreter in pure Rust, in-crate, with no new dependencies.
Rejected alternatives:

- **Embed an existing engine** (V8/SpiderMonkey/JavaScriptCore):
  C/C++ dependency, violates the pure-Rust/no-frameworks policy,
  and dwarfs the browser's lightweight budget.
- **Adopt a pure-Rust JS crate** (e.g. Boa): plausible later, but
  it is a large dependency tree to audit under the dependency
  policy (justification + pin + cargo-audit per dep), and its DOM
  bindings would still be ours to write. Revisit if the subset
  ceiling hurts real pages more than the audit cost.
- **No JS, only forms/external resources**: leaves JS-rendered
  pages as empty shells, which is the single biggest real-page
  gap. External CSS/JS fetching and gzip were done in the same
  slice because they unblock real pages regardless of JS depth.

## What the slices do

- Lexer, recursive-descent/Pratt parser, tree-walking evaluator.
- ES5 core + practical ES6: `let`/`const`, arrow functions,
  template literals, `for-of`, spread in calls/arrays (passed
  through), method shorthand, `??`/`?.`.
- **Classes**: declarations and expressions, constructor,
  methods, static methods/fields, instance fields,
  getters/setters, `extends` (including `extends Error`),
  `super(...)` and `super.method()`, `instanceof` up the chain,
  async methods. Instances are objects carrying a hidden class
  marker; method lookup walks the class chain, own properties
  shadow methods, setters run on assignment.
- **Modules**: `type=module` inline and external, deferred
  after classic scripts; `import` (default/named/namespace/
  side-effect), `export` (declarations, lists, default,
  re-export, `export *`), dynamic `import()` returning a
  promise, `import.meta.url`, top-level `await`. Each module
  runs in its own scope; namespaces are cached by resolved URL
  and inserted before execution so cycles see the partial
  namespace. Relative/absolute/data: specifiers only.
- **Regex**: own backtracking engine (`src/regex.rs`): literals
  (division-vs-regex by previous token), `RegExp` constructor,
  classes, quantifiers (greedy/lazy/`{n,m}`), capturing/
  non-capturing/named groups (`(?<name>...)`, `match.groups`,
  `$<name>` and `$n` replacement, groups argument to function
  replacers), alternation, backreferences (`\1`..`\9`,
  `\k<name>`, Annex B literal-`\k` reading when the pattern has
  no named groups), lookahead (`(?=...)`/`(?!...)`, atomic,
  quantifiable as in JS, positive captures persist and
  negative-probe captures are discarded), lookbehind
  (`(?<=...)`/`(?<!...)`, variable length, atomic, body
  evaluated backwards as in JS),
  `\d\w\s\b`, anchors, flags `i m s g y` with `lastIndex`
  semantics, `test`/`exec`, and string
  `match`/`matchAll`/`search`/`replace`/`replaceAll`/`split`
  with `$`-expansion and function replacers. Duplicate/invalid
  group names and unknown `\k<name>` are SyntaxErrors; group
  names approximate Unicode IdentifierName (see `src/regex.rs`
  module docs for the exact subset). A step budget bounds
  catastrophic backtracking, including inside assertions
  (ReDoS guard).
- **Async**: `async` functions/arrows/methods always return a
  promise (throws become rejections); `await` unwraps settled
  promises and pumps the microtask/timer drain until a pending
  promise settles, which covers synchronous `fetch()` and
  timer-backed promises in this engine.
- Values with JS coercion rules (`==` vs `===`, string/number
  `+`, truthiness), closures, hoisting of `var`/functions,
  `try`/`catch`/`throw`, `switch`, labels are not supported.
- Builtins: `console`, `Math`, `JSON`, string/array/object
  methods, `parseInt`/`parseFloat`, `encodeURIComponent`,
  `Promise` (then/catch/finally, resolve/reject/all over settled
  inputs), timers and `requestAnimationFrame` drained after load,
  synchronous `fetch()` returning a settled promise with
  `text()`/`json()`, per-origin persistent `localStorage`
  (`src/storage.rs`, 5 MiB quota) and separate per-load
  `sessionStorage`, both with `length`/`key()`/`clear()`.
- DOM: `getElementById`, `querySelector(All)` (same selector
  subset as CSS), `getElementsByTagName/ClassName`, `textContent`,
  `innerHTML` get/set, attributes, `classList`, `style` proxy
  writing into the `style` attribute, `createElement`,
  `createTextNode`, `appendChild`, `remove`, `document.title`,
  `document.write`, `addEventListener` with `DOMContentLoaded`
  and `load` fired, programmatic `click()` dispatch. The
  shell retains the runtime (`PageRuntime`) after load and
  dispatches real click/keydown/input/change/submit/reset
  events with capture/bubble, inline `on*` and property
  handlers, `once`/`capture`, `removeEventListener`,
  `dispatchEvent` and `preventDefault`.
- Scripts: inline and external `src=` in document order
  (modules deferred), shared globals for classics, per-script
  error isolation, caps (64 scripts, 512 KiB each, 5M steps,
  call depth 256, string/array caps, weighted parse-depth
  budget, per-activation eval/exec nesting caps, DOM
  appendChild depth/cycle guards; deep values drop
  iteratively). The outcome is summarized
  in the in-page banner via `ScriptReport`
  (ran/failed/skipped, first error).
- Subresources: `fetch_subresource` for external CSS/JS and JS
  `fetch()` (text payloads only); external stylesheets rebuild
  the sheet list in document order; `gzip`/`deflate`
  content-encoding decoded by the own DEFLATE inflate in
  `src/gzip.rs` (CRC32/Adler-32 verified, output capped).
- **SVG images**: `crates/render/src/svg.rs` rasterizes a static
  SVG subset (shapes, paths incl. arcs, transforms, gradients,
  `<use>`, fill-rule, opacity) with supersampling, hooked into
  `render::decode_image` sniffing so `<img>` SVG and
  `data:image/svg+xml` just work. No text/filters/masks/script/
  external references; caps on bytes/elements/output size.
- **Webfonts**: `@font-face` WOFF/TTF/OTF fetched and decoded
  (`src/webfonts.rs`, `Document::load_webfonts`), measured and
  rasterized as the serving face; WOFF2/`local()` fail honestly
  in the banner note. See `WEBFONTS.md`.
- **Byte/text web APIs** (`src/webapi.rs` pure rules, wired
  in `js.rs` as marker objects with dynamic properties):
  `atob`/`btoa`, `TextEncoder`/`TextDecoder`
  (utf-8/utf-16le/utf-16be/windows-1252 labels, BOM, fatal,
  streaming), `ArrayBuffer`, the nine numeric typed arrays
  (shared buffers, conversion rules, full method surface),
  `DataView`, `Blob`/`File` (also real fetch bodies and
  `Response.arrayBuffer()`/`blob()`/`bytes()`),
  `AbortController`/`AbortSignal` (incl. `timeout`/`any`;
  fetch honours pre-aborted signals), `DOMException`,
  `structuredClone` with cycles, `crypto`
  (getRandomValues/randomUUID/subtle.digest SHA-256),
  `history.pushState`/`replaceState`/`state`,
  `getComputedStyle` (inline + defaults), `performance.now`,
  and init-honouring Event constructors. Limits: no BigInt
  typed arrays, no resizable/detachable buffers (transfer
  copies), no Blob.stream(), subtle is digest-only, other
  TextDecoder labels throw RangeError, AbortSignal.timeout
  fires on the post-load timer drain regardless of delay,
  fetch cannot abort mid-flight (synchronous).
- **Service workers**: registry/lifecycle/cache model in
  `src/service_worker.rs`, not wired into JS yet
  (`navigator.serviceWorker` absent). Plan: `SERVICE_WORKER.md`.
- **Service workers**: wired (Leap-17/18/19) --
  `navigator.serviceWorker` register/install/activate/fetch/
  message/sync in a no-DOM worker realm, Cache Storage,
  live clients, postMessage with transferred MessageChannel
  ports, `statechange`/`updatefound` firing, background
  sync, navigation preload, retained killable realm.
  Messaging (`structuredClone`, `BroadcastChannel`,
  `window.postMessage`, ports) shares the owned `Send`
  clone graph in `src/message_clone.rs`; dispatch stays
  synchronous on the calling thread. Design + remaining
  phases: `SERVICE_WORKER.md`.

## Honest limits (labeled in UI/banner)

- Not spec-complete: no generators, proxies, symbols, BigInt,
  private `#fields`, static blocks, unicode property escapes,
  import maps (bare specifiers are a labeled error), live module
  bindings (imports are value snapshots), or JIT.
- `await` on a promise that never settles during the drain is a
  labeled TypeError, not a suspended continuation; async bodies
  otherwise run synchronously.
- Regex indices are char indices (equal to JS UTF-16 indices
  for BMP text; astral characters count once here).
- `let`/`const` are function-scoped like `var` (no TDZ/block
  scope). Destructuring (declarations, parameters, for-of,
  catch, assignment; nested/defaults/rest/computed keys),
  spread (calls, array/object literals) and rest/default
  parameters are desugared at parse time and applied.
  `matchMedia`/`innerWidth`/`innerHeight` read the document
  media env the shell sets from canvas + theme; listeners are
  accepted but not fired on resize/theme change yet. A
  derived constructor that never calls `super()` still gets its
  fields initialized (lenient, instead of a TDZ error).
- Scripts run after the whole document is parsed, not during
  parsing; a head script can see body elements.
- Element handles are child-index paths into the DOM tree; after
  heavy tree surgery a stale handle can point at a different
  node. Detached `createElement` nodes live in an interpreter
  store until appended.
- `location.href = ...` is followed by the shell with loop
  protection; `alert()` queues a modal dialog.
  `confirm()`/`prompt()` cannot block the synchronous
  interpreter and return the cancel answer (labeled).
  `Math.random` is a
  deterministic xorshift per load. Fetch/timers are synchronous
  (delay ignored, interval fires once).

## Next steps, in order

1. Brotli decision for WOFF2 webfonts (`WEBFONTS.md`).
2. JS depth as real pages demand it: block scoping/TDZ,
   generators, optional-call short-circuiting;
   re-evaluate Boa if the subset ceiling becomes the bottleneck.
3. Worker-thread dispatch once the interpreter value model
   is `Send` (payloads already cross as `Send` clone graphs);
   push/periodic-sync only with a push service + permission UX.
