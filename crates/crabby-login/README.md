# Crabby Login

Login-screen **preview** for the Crabby suite: user list,
session picker, masked password entry, failure/lockout
preview, power-action stubs and accessibility toggles — on the
shared Crabby UI engine (own platform/render/text/theme crates,
pure Rust, no frameworks, no webview, no new dependencies, no
emojis).

> **This does not authenticate anyone.** It is a normal window
> with a permanent PREVIEW banner. It does not start a session
> or handle real credentials: typed characters are discarded at
> the input boundary and only the entry length is tracked so
> masked dots can be drawn. Without `--demo`, sign-in always
> **fails closed** (no authentication backend is wired). With
> `--demo`, a labelled demo stub accepts any entry so the flow
> can be previewed, and its reject toggle previews failure and
> lockout. Power buttons are refused stubs — a preview window
> must never sleep, restart or shut down the machine. Real
> sign-in belongs to the OS (PAM, Winlogon, loginwindow) and
> the display manager.

The crate is intentionally standalone for now: it carries its
own empty `[workspace]` table so it builds without touching the
root workspace. Suite integration only needs to add
`crates/crabby-login` to the root members list (and drop that
table and this crate's `Cargo.lock`).

## Run

```sh
cargo run --manifest-path crates/crabby-login/Cargo.toml
cargo run --manifest-path crates/crabby-login/Cargo.toml -- --demo
cargo run --manifest-path crates/crabby-login/Cargo.toml -- --theme glass --state entry --render out.png
```

States for QA: `signin`, `entry`, `failed`, `lockout`,
`signed-in` (all imply `--demo`). Users and sessions are sample
data, labelled in the window; unavailable sessions stay listed
with their reason.

## Window

Light, Dark and Glass themes (the login dialog stays opaque in
Glass). Left: sample user list with account kind, hint and
running-session dot. Center: avatar initials, length-only
masked entry, Caps Lock simulation, sign-in button with
lockout countdown, announcement line. Right: session picker
(each user remembers their default), keyboard-layout label,
Caps Lock simulation. Bottom: power stubs (always refused
with the reason) and accessibility chips (large text, high
contrast applied to this window; reduce-motion/screen-reader
are preview settings). Tab switches user, Enter submits,
Escape clears.

## Honest limits

- **Not a greeter.** No authentication, no session launch, no
  credential storage or verification, no AccountsService/OS
  user enumeration, no avatar photos.
- Lockout counters are in-memory preview state; production
  throttling belongs to PAM `faillock` / OS account policy.
- Keyboard layout and screen-reader toggles are labels/preview
  settings, not applied to the OS.
- The agent API is read-only by construction: no sign-in,
  switch-user or power action exists; attempts are refused and
  audited. It is a library facade, not a network endpoint.
- No timezone database: fixed offsets, DST not applied.

## Core (`src/lib.rs`)

- `model` — users, sessions with availability reasons,
  length-only entry, authenticator trait with fail-closed
  unavailable stub + labelled demo stub, lockout/backoff,
  power-action stubs, accessibility settings.
- `agent` — read-only semantic facade; no credential surface.
- `time` — civil date/time conversion and offset discovery
  (suite copy).
- `png` — dependency-free PNG writer for screenshot QA.

## Tests

```sh
cargo test --manifest-path crates/crabby-login/Cargo.toml
```

Includes the fail-closed guarantee (missing backend never
counts as a user failure), lockout backoff/cap, entry
length-only rules, and the agent API's no-sign-in guarantee.
