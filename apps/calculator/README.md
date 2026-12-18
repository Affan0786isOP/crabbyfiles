# Crabby Calculator

Standard and scientific calculator with unit converter and
programmer mode. Tier 3 companion app; manifest:
`apps/calculator/app.toml` (schema: `docs/APP_MANIFEST.md`),
crate: `crates/crabby-calculator`, binary/package id:
`crabby-calculator`.

## What it does

- Standard/scientific keypads over a real expression engine,
  history tape, memory register, unit converter, programmer
  mode (bases, word sizes, bitwise ops, clickable bit grid),
  multi-function graphing in x, and a date/statistics/loan tab.
- Chrome localized en/es/fr/de (`--locale`/`--lang`,
  `CRABBY_CALCULATOR_LANG`, `CRABBY_LANG`, `LC_ALL`/`LANG`);
  expression syntax and numbers stay canonical ASCII.
- Agent verbs (`calculator.evaluate`, `convert`,
  `convert_typed`, `stats`, `graph_roots`, `graph_integrate`,
  `date_diff`, `programmer`, `history`, `memory`, `health`
  reads; `clear_history`/`set_memory` confirmation-gated):
  gated, audited, expression size/depth bounded.

## Honest limits

- No currency conversion (live rates need a network service).
- Graphing/roots/integrals are numeric, not symbolic.
- No file associations claimed; no document format opened.
- Not yet released as a standalone download; unsigned, and
  real Windows/macOS/Linux + screen-reader proof is owed.

Generated listing/website data lives in `generated/` and is
regenerated from `app.toml`, never hand-edited.
