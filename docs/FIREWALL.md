# Crabby Firewall

Standalone firewall status + rules manager on the Crabby UI engine
(own platform/render/text/theme crates, pure Rust, no new external
dependencies, vector icons, no emojis). Crate: `crates/crabby-firewall`.

> Status: whole-vertical bundle complete (2026-12-17). The crate is a
> root-workspace member (`crates/crabby-firewall` in root `Cargo.toml`).

## Run

```sh
cargo run --manifest-path crates/crabby-firewall/Cargo.toml            # GUI (Glass)
cargo run --manifest-path crates/crabby-firewall/Cargo.toml -- --theme light
cargo run --manifest-path crates/crabby-firewall/Cargo.toml -- --once [--json]
cargo run --manifest-path crates/crabby-firewall/Cargo.toml -- --demo --render out.png
cargo run --manifest-path crates/crabby-firewall/Cargo.toml -- --once --log /var/log/ufw.log  # read-only log summary
cargo run --manifest-path crates/crabby-firewall/Cargo.toml -- --locale fr   # en/fr/de/es chrome
cargo test --manifest-path crates/crabby-firewall/Cargo.toml
```

Env: `CRABBY_FW_THEME`, `CRABBY_FW_RENDER`, `CRABBY_FW_DEMO`,
`CRABBY_FW_DIALOG=new|delete` (screenshot previews of the dialogs).

## What it does

- **Status card** — backend, on/off/unknown, default inbound/outbound
  policy, privilege state, and a Turn on/off button where the backend
  has a real switch (ufw, Defender, pf). nftables/iptables honestly
  report that rules + chain policies *are* the state.
- **Profiles** — All / Home / Public filter, with the profile meaning
  spelled out. On Windows these map to Private/Public natively; on
  Linux they are a Crabby-side preset/filter (Linux backends have no
  OS profile concept) and rules created for a profile are tagged in
  the backend comment.
- **Rules table** — action pill (Allow/Block/Limit/Log), name,
  direction, target (port/range/app), profile, remote scope. Search
  matches name, port, app, action, direction, raw backend line;
  multi-term queries AND together. Selecting a rule shows its exact
  raw backend line in the footer — nothing the parser did not
  understand is hidden.
- **New rule** (`N` or button) — port or app rule, Allow/Block,
  Inbound/Outbound, TCP/UDP, profile, optional source/destination
  IP/CIDR. Validation reports every problem at once (bad ports,
  backwards ranges, invalid CIDR, unsafe names).
- **Delete rule** (button or Delete key) — by exact identity only:
  ufw rule number, nftables handle (`nft -a`), iptables spec match.
  If the identity is unknown, deletion is refused with instructions
  instead of guessing.
- **Themes** — Light / Dark / Glass, same tokens as CrabbyFiles.
  Dialogs are always opaque (`Theme::dialog_surface`), including in
  Glass, so table text never bleeds through a confirmation.

## Safety model

1. **Reading never fabricates.** Linux probing tries `ufw status
   numbered`, then `nft -a list ruleset`, then `iptables -S`; the
   first backend that actually answers wins. Missing binaries,
   permission failures (no root / no CAP_NET_ADMIN in a container),
   and unparseable output are shown in plain words with the exact
   error. An unavailable backend shows zero rules, never invented ones.
2. **Mutations are planned, then confirmed.** Create/delete/toggle
   first produce a `PlannedCommand` (exact argv). The confirmation
   dialog shows the summary, the exact command, safety warnings
   (SSH lockout, opening RDP/SMB/SSH to anywhere, allowing inbound on
   Public), and whether root/admin will be requested. Confirm requires
   a click — Enter never confirms a destructive action.
3. **Privilege is escalated, not assumed.** Plans that need root run
   through `pkexec` when present (the OS shows its own auth dialog);
   otherwise the app fails with the exact `sudo …` command to run.
   Nothing runs unconfirmed: `execute_plan(plan, false)` always errors.
4. **App rules are honest per backend.** Only Windows Defender can
   scope a rule to an application; ufw/nftables/iptables refuse app
   rules with an explanation instead of silently making a port rule.

## Backends

| Backend | Read | Create | Delete | On/off |
|---|---|---|---|---|
| ufw (Linux) | `status numbered` parser | port rules + comment tag | by number | yes |
| nftables (Linux) | `nft -a list ruleset` parser (chains, policies, sets, handles, comments) | `inet filter` input/output/forward | by handle | n/a (policies) |
| iptables (Linux) | `iptables -S` parser | `-A` with comment | `-D` same spec | n/a (policies) |
| Windows Defender | `netsh advfirewall show allprofiles` + `show rule name=all` | `netsh advfirewall` plan (port + app, profile mapping) | plan | plan |
| macOS | `socketfilterfw --getglobalstate/--listapps` + `pfctl -s info/-sr` | app rules via `socketfilterfw`; pf port rules refused (anchor file + root reload) | app rules via `socketfilterfw --remove`; pf rules refused | `socketfilterfw --setglobalstate` plan |

Windows/macOS backends are implemented and parser-tested and
cross-checked for windows-gnu/macos-arm64, but **not yet verified on
real Windows/Mac hardware** (see WINMAC_BACKENDS.md). Tool failures
surface as warnings with partial/unavailable snapshots.

## Semantic agent API

In `src/lib.rs` (`AgentSession`). An agent never touches argv:

- **Discover**: `actions()` → `firewall.list_rules`, `get_rule`,
  `status`, `create_rule`, `delete_rule`, `set_enabled`, each with its
  required permission, confirmation and destructive flags.
- **Permissions**: `firewall.read`, `firewall.create_rule`,
  `firewall.delete_rule`, `firewall.toggle` — granted per session.
  `AgentSession::read_only(..)` is the safe default.
- **Mutations** need permission **and** explicit human confirmation;
  a granted request returns the `PlannedCommand` for the host to run
  via `execute_plan`. The agent layer executes nothing itself.
  `PlannedCommand` is sealed (only the planners construct one) and
  `execute_plan` additionally allowlists the backend programs
  (`ufw`/`nft`/`iptables`/`netsh`/`pfctl`), so neither an agent nor
  a host bug can hand it an arbitrary program/argv. Caveat: the
  `confirmed: bool` is still caller-asserted and is checked before
  the exact plan exists — a future transport must bind confirmation
  to the planned command (e.g. a one-shot token over its hash),
  and destructive actions have no typed-phrase step yet.
- **Audit**: every request — read, planned, denied, or
  needs-confirmation — is appended to `audit_log()` with sequence,
  timestamp, actor, action, target, outcome and detail (including
  the exact command that was planned). Entries are SHA-256
  hash-chained (`verify_audit()`); the log is in-memory until a
  host persists it, and tail truncation needs an externally
  anchored head hash to detect.
- **JSON**: `snapshot_to_json` / `rule_to_json` for host integration;
  `--once --json` prints the same shape.


## Bundle completion (2026-12-17)

- **i18n** en/fr/de/es, partial: profile segment, new/delete
  buttons and the demo subtitle localize in the GUI
  (`--locale`, `CRABBY_FW_LOCALE`, or prefs), and action/direction/
  profile label helpers exist for hosts/a11y; most other chrome,
  dialog/form strings, backend raw lines and rule names remain
  English — recorded in `docs/TESTING_BACKLOG.md`.
- **Persistence**: theme/profile/locale prefs at
  `$XDG_CONFIG_HOME/crabby-firewall/prefs.txt` (or `CRABBY_FW_PREFS`),
  atomic unique-tmp+fsync+rename (0600 on Unix), bounded
  garbage-tolerant load; demo mode neither reads nor writes prefs.
  Audit entries serialize to/from tab-escaped text
  (`bundle::save_audit`/`load_audit`, same atomic save, bounded
  load) so a host can persist the hash-chained log; loading
  verifies the chain, tail truncation still needs an anchored head.
- **Confirmation token**: `confirmation_token(plan)` is a SHA-256
  binding checksum over the exact argv; `execute_plan_with_token`
  refuses a token minted for any other command, so a confirmed plan
  cannot be swapped before execution. It is deterministic — not a
  secret, not single-use or expiring — so the host must mint it only
  after real user confirmation and never expose minting to the
  requesting agent (the bool path remains for the GUI dialog).
- **Rule enable/disable**: planned only where a real in-place toggle
  exists (Defender `netsh ... set rule new enable=`, macOS
  `socketfilterfw --blockapp/--unblockapp` for app rules);
  ufw/nftables/iptables refuse honestly (no delete+recreate identity
  loss). Local reordering/analysis stays analysis-only.
- **Log viewer (read-only)**: `bundle::parse_log` parses ufw/kernel
  `[UFW BLOCK] SRC=.. DST=.. PROTO=.. DPT=..` lines from text/a named
  file (`--once --log path`, bounded 16 MiB read, event/raw caps);
  junk lines are skipped, nothing is tailed or invented.
- **A11y semantics**: `bundle::a11y_tree`/`announcement` expose
  roles, non-colour-only row labels (action/direction/target/profile),
  selected/disabled state and unavailable alerts for a screen-reader
  bridge; real Orca/UIA/VoiceOver proof is still owed.
- **Agent verbs**: added read-only `firewall.health`,
  `firewall.analyze` (exposure warnings), `firewall.export_rules`,
  and confirmation+permission-gated `firewall.set_rule_enabled`.
  No enforcement claim: mutations still only return a sealed plan.

## Tests

Parser tests (ufw/nftables/iptables/pf/netsh fixtures), model
validation, lockout/exposure warnings, exact-argv plan tests per
backend, delete-identity refusals, unconfirmed-execution refusal,
search, agent permission/confirmation/audit flow, JSON + args + PNG,
and a probe-honesty test for the current machine.

## Known gaps / next steps

- Wire + verify Windows Defender (`netsh … show rule name=all`) and
  macOS pf (`pfctl -sr`, anchor file) on real hardware.
- nftables: rules are added to `inet filter` input/output/forward;
  if that table/chain does not exist the backend error is surfaced —
  creating the base table is a deliberate, separate confirmed action
  still to design.
- Backend rule reordering apply (analysis/local reorder exists;
  applying order to ufw/nft/iptables is a separate confirmed design).
- Full dialog/form i18n, live log tailing, typed-phrase step for
  destructive agent actions, anchored audit head hash.
