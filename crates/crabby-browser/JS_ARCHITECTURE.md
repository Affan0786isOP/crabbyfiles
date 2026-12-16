# Crabby Browser JS architecture decision

Status: first slice implemented on `gap/browser-js`
(`src/js.rs`, `src/gzip.rs`, engine subresource fetch).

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

## What the slice does

- Lexer, recursive-descent/Pratt parser, tree-walking evaluator.
- ES5 core + practical ES6: `let`/`const`, arrow functions,
  template literals, `for-of`, spread in calls/arrays (passed
  through), method shorthand, `??`/`?.`.
- Values with JS coercion rules (`==` vs `===`, string/number
  `+`, truthiness), closures, hoisting of `var`/functions,
  `try`/`catch`/`throw`, `switch`, labels are not supported.
- Builtins: `console`, `Math`, `JSON`, string/array/object
  methods, `parseInt`/`parseFloat`, `encodeURIComponent`,
  `Promise` (then/catch/finally, resolve/reject/all over settled
  inputs), timers and `requestAnimationFrame` drained after load,
  synchronous `fetch()` returning a settled promise with
  `text()`/`json()`, in-memory `localStorage`/`sessionStorage`.
- DOM: `getElementById`, `querySelector(All)` (same selector
  subset as CSS), `getElementsByTagName/ClassName`, `textContent`,
  `innerHTML` get/set, attributes, `classList`, `style` proxy
  writing into the `style` attribute, `createElement`,
  `createTextNode`, `appendChild`, `remove`, `document.title`,
  `document.write`, `addEventListener` with `DOMContentLoaded`
  and `load` fired, programmatic `click()` dispatch.
- Scripts: inline and external `src=` in document order, shared
  globals, per-script error isolation, caps (64 scripts,
  512 KiB each, 5M steps, call depth 256, string/array caps).
  The outcome is summarized in the in-page banner via
  `ScriptReport` (ran/failed/skipped, first error).
- Subresources: `fetch_subresource` for external CSS/JS and JS
  `fetch()` (text payloads only); external stylesheets rebuild
  the sheet list in document order; `gzip`/`deflate`
  content-encoding decoded by the own DEFLATE inflate in
  `src/gzip.rs` (CRC32/Adler-32 verified, output capped).

## Honest limits (labeled in UI/banner)

- Not spec-complete: no classes, modules (`type=module` skipped
  and counted), regex literals (`RegExp` is a labeled
  substring-match stub), generators, `async`/`await`, proxies,
  symbols, BigInt, destructuring, getters/setters, prototypes
  beyond constructor-object markers, or JIT.
- `let`/`const` are function-scoped like `var` (no TDZ/block
  scope); default parameters are parsed but not applied.
- Scripts run after the whole document is parsed, not during
  parsing; a head script can see body elements.
- Element handles are child-index paths into the DOM tree; after
  heavy tree surgery a stale handle can point at a different
  node. Detached `createElement` nodes live in an interpreter
  store until appended.
- Shell mouse/keyboard events do not dispatch into the page yet;
  only `DOMContentLoaded`/`load` and programmatic `click()` fire.
- `location.href = ...` is recorded and surfaced in the status
  bar, not followed yet. `alert()` is recorded, not shown.
  Storage is per-load memory, not persisted. `Math.random` is a
  deterministic xorshift per load. Fetch/timers are synchronous
  (delay ignored, interval fires once).

## Next steps, in order

1. Dispatch shell clicks/keys to page listeners; follow
   script-requested navigation with a redirect-loop guard.
2. Form model + GET/POST submission (still the biggest non-JS
   gap), then cookies/cache so sessions survive navigation.
3. Images (own PNG/JPEG decode or audited pure-Rust crate) and
   flex/grid layout slices.
4. JS depth as real pages demand it: classes, destructuring,
   regex engine, block scoping; re-evaluate Boa if the subset
   ceiling becomes the bottleneck.
