# Crabby Calculator

Standalone calculator for the Crabby suite: standard and
scientific keypads over a real expression engine, a history
tape, memory register, unit converter, programmer mode
(bases, word sizes, bitwise ops, clickable bit grid),
graphing of expressions in x, and a date/statistics/loan
tab — on the
shared Crabby UI engine (own platform/render/text/theme
crates, pure Rust, no frameworks, no webview, no new
dependencies, no emojis).

The crate is intentionally standalone for now: it carries its
own empty `[workspace]` table so it builds without touching
the root workspace. Suite integration only needs to add
`crates/crabby-calculator` to the root members list (and drop
that table and this crate's `Cargo.lock`).

## Run

```sh
cargo run --manifest-path crates/crabby-calculator/Cargo.toml
cargo run --manifest-path crates/crabby-calculator/Cargo.toml -- --demo
cargo run --manifest-path crates/crabby-calculator/Cargo.toml -- --theme glass --tab programmer --render out.png
```

## Window

Light, Dark and Glass themes (display/history content stays
opaque in Glass). Tabs: Standard, Scientific, Units,
Programmer, Graphing, Date & Stats. History tape on the
right; click an entry to reuse its result.

- Type expressions on the keyboard (`2pi`, `sin(30)`,
  `3(1+2)`, `10 mod 3`, `50%`), Enter evaluates, Backspace
  deletes a token, Esc clears, Ctrl+C copies the result,
  Ctrl+V pastes an expression.
- Function keys wrap the current expression after an operand
  (`2+3` then `sqrt` gives `sqrt(2+3)`), or insert an open
  call at an operand start. Equals auto-closes parentheses.
- Units: Length, Mass, Temperature (affine), Area, Volume,
  Speed, Data, Time, Energy.
- Programmer: HEX/DEC/OCT/BIN, 8/16/32/64-bit words with
  two's-complement DEC display, AND/OR/XOR/NOT/shifts, and a
  64-bit grid you can click to toggle bits in the word.
- Graphing: type `y = f(x)` (radians, implicit multiplication,
  presets, zoom); asymptotes break the curve instead of
  drawing through them.
- Date & Stats: Gregorian date difference/breakdown, add-days,
  fixed-rate loan payment, and dataset statistics (mean,
  median, mode, quartiles, population/sample stdev).

## Honest limits

- Factorial uses the gamma function for non-integers
  (Lanczos approximation); negative integers are poles and
  error. Graphing is single-function `y = f(x)` only.
- No currency conversion: live exchange rates need a network
  service, and invented rates would be dishonest.
- The agent API is a library facade with permissions,
  confirmation and audit; it is not a network endpoint until
  a suite agent bus with caller authentication exists.

## Core (`src/lib.rs`)

- `engine` — tokenizer + recursive-descent evaluator:
  precedence, right-associative power, implicit
  multiplication, percent-vs-modulo disambiguation, trig in
  DEG/RAD, typed domain errors (never NaN leaks), display
  formatting with ~12 significant digits.
- `calc` — keypad state machine: token-wise editing, live
  preview, history tape (capped), memory register.
- `convert` — unit categories and programmer integer math.
- `analysis` — dataset statistics, linear regression, date
  arithmetic, loan/compound-growth maths.
- `agent` — semantic facade: `evaluate` / `convert` /
  `history` / `memory` reads, `clear_history` / `set_memory`
  control behind permissions + confirmation, audit trail.
- `png` — dependency-free PNG writer for screenshot QA.

## Tests

```sh
cargo test --manifest-path crates/crabby-calculator/Cargo.toml
```
