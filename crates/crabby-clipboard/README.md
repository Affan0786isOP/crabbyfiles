# Crabby Clipboard

Standalone clipboard-history app for the Crabby suite:
capture on demand or poll-while-open, kind detection
(URL/email/path/colour/number/code/text), search, pins,
dedupe, and sensitive-entry masking — on the shared Crabby
UI engine (own platform/render/text/theme crates, pure Rust,
no frameworks, no webview, no new dependencies, no emojis).

The crate is intentionally standalone for now: it carries its
own empty `[workspace]` table so it builds without touching
the root workspace. Suite integration only needs to add
`crates/crabby-clipboard` to the root members list (and drop
that table and this crate's `Cargo.lock`).

## Run

```sh
cargo run --manifest-path crates/crabby-clipboard/Cargo.toml
cargo run --manifest-path crates/crabby-clipboard/Cargo.toml -- --demo
cargo run --manifest-path crates/crabby-clipboard/Cargo.toml -- --store ~/clipboard.crabby
cargo run --manifest-path crates/crabby-clipboard/Cargo.toml -- --theme glass --render out.png
cargo run --manifest-path crates/crabby-clipboard/Cargo.toml -- --store ~/clipboard.crabby --census sql
```

Capture/copy go through the platform clipboard
(`request_clipboard_text` / `set_clipboard_text`). Search
supports words (AND, Unicode case-insensitive),
`"quoted phrases"`, `-exclude`, `kind:url` (also
`kind:color`), `source:manual` and `#pin`; the GUI's
ranked search adds fuzzy subsequence matching. Ctrl+F search,
Up/Down select, Enter copy, Ctrl+P pin, Ctrl+T /
Ctrl+Shift+T cycle transforms, Ctrl+U apply, Delete
removes. Revealing a sensitive entry auto-hides after
30 seconds.
The detail pane previews the selected transform (case and
line operations, extraction, JSON pretty-print/minify,
Base64/hex/URL encode-decode, and more; or its refusal for
sensitive entries) before Apply adds a new entry; Insights
shows the kind breakdown, most-copied entries, storage
(store path or memory-only, unpinned byte-budget use) and
retention, with prune-now and a two-step-confirm clear-all
(pinned included). Headless screenshot states:
`CRABBY_CLIPBOARD_RENDER_STATE=empty|code-filter|url-detail`
(plus the earlier insights/search/sensitive/pinned/watch/
revealed/a11y-focus/no-matches/manual-entry/color-detail/
transform-preview states).

Rich payloads (library surface): HTML
clipboard payloads can be sanitised to a safe tag/attribute
allowlist with scheme-checked links (`sanitize_html`; the
StripHtml transform only extracts text and is not a
sanitizer), RTF payloads convert to/from plain text
(`rtf_to_plain_text` / `plain_text_to_rtf`, non-text
destinations skipped), and image payloads report header
metadata — format, dimensions, bit depth, frame count,
EXIF orientation — with a content fingerprint for dedupe
(`sniff_image`; headers only, no pixel decoding). Transforms
chain into pipelines (`trim | dedupe-lines | sort-lines`)
with a per-step dry-run preview that refuses sensitive
entries and sensitive-producing steps, exposed to agents as
the read-gated `pipeline_preview` verb.

## Privacy and honest limits

- Entries that look like secrets (known token prefixes,
  JWTs, private keys, Luhn-valid card numbers and SSNs
  embedded in text, embedded-password URLs, high-entropy
  tokens, `api_key = ...` shapes including env-style
  `DB_PASSWORD=...` / `oauth_client_secret=...`,
  `X-Api-Key:` / `Authorization:` headers, and long
  pure-alpha bearer tokens) are masked in lists,
  excluded from search content matching, and **never
  written to the store file**. Reveal is explicit per entry.
  Sensitivity is re-detected from the text wherever the
  model masks, searches, merges, prunes or counts, so a
  cleared stored flag cannot unmask a secret.
- Detection is heuristic and cannot catch everything. The
  store file is plain text (owner-only `0600` on Unix);
  point `--store` somewhere private. A sensitive-looking
  entry found in a hand-edited store is dropped on load,
  never resurrected. Every save also refreshes a last-good
  backup beside the store (`<store>.bak`, same protections,
  sensitive entries withheld from both); deleting the store
  to erase history means deleting the backup too, while an
  in-app clear empties both. The load status line itemises
  what did not load — unreadable lines, sensitive and
  duplicate entries dropped, entries over the history cap
  (once the persist layer reports them), and retention
  pruning — including on backup recovery, counts only,
  never contents. GUI masking re-detects sensitive-looking
  text instead of trusting the stored flag alone, so
  previews, accessible names, detail facts and transform
  previews stay masked even if a flag is stale.
- No background watcher service: Capture is on-demand and
  Watch polls only while the window is open, so copies made
  while the app is closed are not recorded.
- The agent API is a library facade with permissions
  (including a separate sensitive-read permission, which
  only widens an existing read grant), confirmation for
  destructive actions, and audit; it is not a network
  endpoint until a suite agent bus with caller
  authentication exists. List/search always mask sensitive
  entries, sensitivity is re-detected from the text rather
  than trusted from the stored flag, search cannot probe
  secret contents, and agents cannot add sensitive-looking
  text at all (so `add` cannot plant a secret or confirm
  one is already present via dedupe, including a
  hand-built flagged entry whose text evades detection).
  Agent `list` uses the full search grammar; `pin`,
  confirmation-gated `clear_sensitive`, and content-free
  `stats` complete the facade. The only reveal is
  an audited `get` with the sensitive permission. Masked
  views still expose metadata: kind, pinned state,
  creation time, and character count. Audit details never
  contain entry text; the in-memory trail is bounded
  (1,024 entries, oldest dropped with a dropped count a
  host can check), so a host that needs a complete trail
  must export it before it wraps.

## Core (`src/lib.rs`)

- `model` — entries, classification, sensitive detection,
  history with dedupe/pin/cap/search, relative times, demo
  seed (fake token, labelled, shows masking). Unpinned
  entries are bounded by count (200) *and* by total text
  bytes (16 MiB default byte budget, oldest unpinned
  dropped first; pinned exempt from both, sensitive
  entries count toward the budget while in memory).
- `persist` — line-oriented store v2 (v1 still loads;
  source now preserved), durable atomic save (unique temp
  with collision retry, owner-only file and freshly
  created directories, fsync, rename, directory fsync),
  per-line corruption recovery with a `LoadReport`
  (skipped, sensitive, duplicate and cap-evicted drops all
  counted) instead of losing the whole history, bounded
  regular-file loads, sensitive entries withheld on save
  and dropped on load, and saves refused up front when a
  mutated history holds entries the loader would drop or
  merge. A store written by a newer format version is
  never treated as corruption: it does not fall back to
  the older backup and saving stays off rather than
  overwriting newer data. Each save also writes a
  last-good backup (`<store>.bak`); a primary that is
  missing, oversized or fatally corrupt (bad header) loads
  from that backup with the recovery reported in the
  status line and saving left on, while a primary that
  parses at all always wins as the newer file. Only when
  neither file can be read is the store left untouched
  with saving disabled for the session rather than
  overwritten. Both loaders (GUI and agent host) go
  through `load_history_for_session`, which classifies
  Fresh (neither file exists) / Loaded (incl. backup
  recovery) / Unreadable (something exists, neither copy
  readable, saving off) so no host can start empty with
  saving on over a store it never read — including a
  corrupt backup whose primary is gone. A save whose
  serialised form would exceed the 64 MiB load bound
  (possible only via many large pinned entries, which are
  cap-exempt) is refused before either file is touched, so
  the previous loadable store and backup survive.
- `transform` — 36 pure text transforms (case incl.
  Pascal/CONSTANT, slug/snake/camel, line sort/dedupe/
  natural sort/blank/trim/join, HTML strip/escape/unescape
  with single-pass entity decoding, URL/email/number
  extraction, JSON pretty-print/minify (strict validation,
  tokens copied verbatim), base64/base64url, hex (unseparated
  even-length only) and URL encode/decode with strict
  padding/alphabet validation, quoting, Markdown link,
  line-ending normalisation). Sensitive entries are refused,
  re-detected from the text rather than trusting the stored
  flag; input/output caps bound expansion and are enforced
  during generation (deep JSON pretty-printing cannot
  allocate past the cap before refusing). Results are added
  as new entries, the original is never destroyed.
- `insights` — history intelligence over the model without
  mutating it: near-duplicate grouping (case/whitespace/
  punctuation twins and URLs differing only in tracking
  parameters, keeper named, reclaimable bytes reported,
  sensitive entries never grouped), retention forecasting
  (dry-run prune: expired-now, next expiry, pinned-exempt),
  search diagnostics (`explain_query` names malformed
  filters/contradictions search would silently match
  nothing on; `explain_match` explains one entry without
  quoting its text or probing sensitive content), detailed
  content-free reporting (per-kind/source, age/size/copy
  distributions, size percentiles), and HTML/RTF
  conversion-fidelity reports (tags/attributes/links
  stripped, RTF destinations skipped, plain-text round-trip
  differences; sensitive entries refused). Agents get these
  as read-gated `insights` / `explain_query` /
  `explain_match` / `conversion_report` verbs, computed
  over non-sensitive entries only so the sensitive count
  stays withheld. Nothing here deletes: redundant ids and
  expiry schedules are advice for a caller to act on.
- `share` — share-safety depth: redaction policies
  (email/phone/IP/URL-query/home-path-user/UUID/long-hex
  spans masked placeholder/partial/fingerprint style,
  per-category content-free report; sensitive text is
  refused, never laundered, and a still-sensitive result
  is refused), snippet templates (`{{name}}`,
  `{{name|default}}`, built-in UTC date/time,
  `{{entry:ID}}` for non-sensitive entries only; values
  never re-expanded, sensitive output refused), format
  negotiation (plain/HTML/RTF/Markdown payload for a
  target's capabilities and byte budget, rejected
  alternatives and truncation named), and import-conflict
  planning (dry-run new/exact/near/in-batch/sensitive/
  invalid classification under a near-duplicate policy,
  plan carries no candidate text; apply re-validates
  against current history and never unpins). Agents get
  these as read-gated `redact_preview` /
  `negotiate_format` / `expand_template` / `import_plan`
  verbs. Redaction is heuristic: names, street addresses
  and free-form account numbers are not attempted, and
  fingerprint masks are non-cryptographic.
- `codec` — extra strict codecs: RFC 4648 base32/base32hex,
  Bitcoin base58, Ascii85, quoted-printable, RFC 3492
  punycode/IDNA labels (not full UTS-46), and HTML entities
  (named subset + numeric, single-pass decode). Non-canonical
  forms, bad padding and overflow are errors; named input/
  output caps bound every direction, and
  `decode_looks_sensitive` flags decoded secrets so a codec
  cannot launder a sensitive entry.
- `structured` — CSV/TSV/semicolon/pipe tables with dialect
  detection and RFC 4180 quoting, CSV <-> JSON (flat objects
  only, nested values refused), Markdown table <-> CSV/JSON,
  XML pretty/minify (tag-balance validated, DTDs refused, no
  entity expansion), and INI/.env -> JSON. Entry wrappers
  refuse sensitive entries and sensitive-looking output.
- `metrics` — content-free text metrics: counts, syllable
  heuristic, Flesch/Flesch-Kincaid/Gunning fog (flagged
  `likely_prose` so UIs can hide scores for code/URLs),
  reading/speaking time, lexical diversity, script and
  character-class breakdowns, byte entropy, top words.
  Sensitive entries are refused outright.
- `collections` — tag collections (normalised tags, export
  withholds sensitive entries), ranked search (exact/prefix/
  word-prefix/substring/subsequence + pin/frequency/recency,
  sensitive excluded unprobed), LCS line diff and merge
  strategies, retention-policy dry-run planner (age/sensitive
  expiry/count/byte rules, pinned exempt), sync planner over
  content fingerprints (sensitive withheld), and content-free
  accessibility announcements.
- `mime` — MIME canonicalisation/aliasing (incl. platform
  clipboard format names like `UTF8_STRING`), extension
  mapping, RFC 9110 `Accept` parsing and negotiation
  (q=0 excludes even via wildcard, specificity breaks ties).
- `agent` — semantic facade: masked list/search (full
  search grammar) with re-detected sensitivity, audited
  sensitive reads, sensitive-add refusal,
  add/pin/delete/clear/clear-sensitive behind permissions
  (+ confirmation for destructive actions), content-free
  stats, bounded audit with dedupe/eviction notes.
- Leap-12 depth: `markdown` (safe Markdown<->HTML/plain,
  outline/TOC, link audit), `cards` (vCard/iCalendar
  parse/validate/render), `fuzzy` (typo-tolerant search +
  suggestions), `handoff` (cross-device handoff planning:
  channels, frames, resume, expiry), `schedule`
  (retention scheduling: per-kind TTLs, grace, quiet
  hours, pin review). Sensitive entries are refused or
  excluded-and-uncounted in all of these; read-gated agent
  verbs: `markdown_convert`, `card_summary`,
  `fuzzy_search`, `handoff_plan`, `schedule_report`.
- Leap-13 depth: `compress` (LZ77 + length-limited
  Huffman container with stored fallback, CRC-checked,
  history compression-potential report), `cronlite`
  (five-field cron + aliases, L/W/# specials, UTC
  projection, gap stats, collision scans), `transcribe`
  (braille grade 1/2-subset with back-translation, Morse
  with Farnsworth timing, NATO spelling, spoken form),
  `dataquery` (JSON/YAML/TOML conversion plus
  JSONPath-lite queries; YAML includes block scalars,
  anchors/aliases with merge keys under an expansion
  budget, and core tags, TOML includes multiline
  strings). Sensitive entries are refused or
  excluded-and-uncounted in all of these; read-gated
  agent verbs: `compress_history`, `transcribe_entry`,
  `data_query`.
- Leap-14 depth: `tables` (HTML/RTF table+list
  extraction), `imagemeta` (PNG/JPEG-EXIF metadata, pixel
  stats), `smartpaste` (URL cleaning, reindent, wrap,
  punctuation pipelines), `ranksearch` (BM25 with typo
  expansion), `crdtmerge` (conflict-free history merge).
  Agent verbs: `table_report`, `bm25_search`,
  `smart_pipeline`.
- Leap-15/16 depth: temporal rhythm/TF-IDF/containment/
  encoding forensics/eviction simulation, and shell-lint,
  link census, tagging rules, log mining, embedded-
  payload forensics, date agenda. Agent verbs include
  `rhythm_report`, `topic_report`, `shell_lint`,
  `link_census`, `date_agenda`.
- Leap-17..23 depth: forty report-only inventory
  subsystems (numeric/identifier/network/geo/env/SQL;
  patch/HTTP/JSON-schema/path/CSS; regex/manifest/ngram/
  fence/shortcut; git-log/Docker/semver/SPDX/SVG/BibTeX;
  QR/systemd/crontab/CSV/JSON-Schema-validation/email;
  INI/Makefile/zone/GraphQL/Proto/Prometheus; OpenAPI/
  Kubernetes/Terraform/nginx/PGN/subtitles). Nothing is
  executed, fetched, applied or mutated; sensitive
  entries are excluded before scanning and never
  counted, secret-shaped values refuse whole inputs
  where a subsystem reads values, and reports carry
  counts/kinds/shapes only. All forty are wired into the
  agent facade as read-gated `inventory_entry` /
  `inventory_census` (plus `inventory_schema_entry` /
  `inventory_schema_census`) returning content-free
  summary lines / normalised censuses, and into the CLI
  as `--census <kind>`.
- `vault` ETH addresses: mixed-case addresses are
  verified against the EIP-55 checksum (dependency-free
  Keccak-256); a failed checksum is labelled, never
  upgraded, and unchecksummed addresses stay shape-only.
- `png` — dependency-free PNG writer for screenshot QA.

- Localisation: window chrome ships in English, French,
  German and Spanish (`--locale en|fr|de|es`, regional tags
  accepted, unsupported explicit locale exits 2; native-
  speaker review still owed). Entry content, status
  messages, transform names and relative times stay as
  written. Store tokens are stable and never localised.

## Tests

```sh
cargo test --manifest-path crates/crabby-clipboard/Cargo.toml
```
