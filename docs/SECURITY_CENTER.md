# Crabby Security Center

Standalone system tool in `crates/crabby-security`, on the Crabby UI
engine (own platform/render/text/theme crates). Light / Dark / Glass
themes, vector-drawn icons (no emojis, no icon font), opaque modal
dialogs even in Glass. No new external dependencies; hashing reuses
`foundation`'s audited SHA-256 (ADR 0002).

## Honesty contract

**This is not an antivirus**, and it says so in the sidebar, the CLI
help, the JSON API (`"antivirus": false`) and this document.

- Every check names its **evidence source** (file, config, PATH
  lookup) so a claim can be checked by hand.
- Anything that cannot be verified unprivileged — firewall rulesets,
  password strength, per-app grants, BitLocker/FileVault state in
  this build — is **"Not verified"**, never silently upgraded.
- Unverified checks are excluded from the score denominator, and if
  more than half are unverified the grade is **Incomplete** rather
  than a flattering letter.
- The only scan verdicts are an installed engine's own words
  (ClamAV, when found on PATH) or **"Not scanned"**. A SHA-256 hash
  identifies a file; it does not judge it. "No detection by ClamAV"
  is never worded as "safe".
- Probes are **read-only**. Nothing changes firewall rules, system
  settings or other apps' permissions.

## What it does

| Area | State |
| --- | --- |
| Protection overview | Firewall, updates, disk encryption, account sign-in, app permissions, agent API, malware scanning — weighted score, grade, worst-first recommendations |
| Firewall probe | ufw enable state from `/etc/ufw/ufw.conf`; firewalld/nftables/iptables presence is reported as not-verified (rules need admin rights) |
| Updates probe | apt stamp age, pending-reboot flag, auto-upgrades config; other package managers detected, freshness not yet probed |
| Disk encryption | LUKS volumes via `/sys/block/*/dm/uuid` `CRYPT-` targets; BitLocker/FileVault not probed yet (labeled) |
| Account | root sign-in and gdm/lightdm autologin are verified findings; password/lock/2FA labeled not-verified |
| App permissions | Flatpak/Snap runtime + app counts; individual grants not enumerated yet (labeled) |
| Scan | ClamAV detection (`clamdscan`/`clamscan` + `--version`), real scan of a chosen/dropped file, engine-scoped verdicts, `--scan` exit code 3 on detection |
| Hash | Streamed SHA-256, `--hash FILE`, drop-a-file in the GUI |
| Quarantine | Real move into a quarantine dir under a hash name, `0600` + no execute bits on unix, copy verified by re-hash before the original is removed, restore/delete state machine, system paths and directories refused, tab-escaped persistence format |
| Privacy toggles | Model with locked product promises (no telemetry, audit logging always on), opt-in crash reports, update checks, nearby discoverable, agent-API master switch; system settings are labeled "model only" and do not claim to apply |
| Agent API | Semantic catalog (`security.status`, `security.checks.list`, `security.scan.file`, …), deny-by-default scopes, writes always require per-action human confirmation, permission-changing scope is never delegable, master switch in Privacy |
| Audit log | Append-only, SHA-256 hash-chained entries (edit/delete breaks the chain and is detected), viewer in the Agent tab, tab-escaped persistence with verification on load |
| SSH server | `sshd_config` global section: root/empty-password sign-in is At risk, password auth is Attention, key-only is Protected, unset defaults are Not verified; `Match` blocks are not evaluated |
| SSH keys | `~/.ssh` and private-key permission bits; group/other access is At risk with a rotate recommendation |
| Passwordless sudo | `NOPASSWD` grants in readable sudoers/sudoers.d; unreadable sudoers (the unprivileged norm) is Not verified |
| Command search path | Relative, empty, current-directory, or world-writable PATH entries are At risk |
| Durable state | Privacy toggles, agent grants, quarantine registry, and the audit log persist under the per-user state dir (`$CRABBY_SECURITY_HOME`, else XDG/APPDATA/Application Support), atomic `0600` writes; quarantined bytes live there, not in shared temp. A state file that fails verification (tampered audit chain, hand-edited non-delegable grant) puts the app in labeled session-only mode instead of being silently reset |

## CLI

```sh
crabby-security [--theme light|dark|glass]          # GUI
crabby-security --once                              # text report
crabby-security --json                              # status + checks + actions JSON
crabby-security --hash FILE                         # SHA-256
crabby-security --scan FILE                         # hash + ClamAV if installed
crabby-security --render out.png [--page overview|scan|privacy|agent] [--theme ...]
```

Env: `CRABBY_SEC_THEME`, `CRABBY_SEC_RENDER`. Keys: `1`–`4` switch
pages, `R`/`F5` re-checks, `Esc` closes dialogs. Dropping a file on
the window hashes/scans it.

## Agent API shape

Scopes: `security.status.read`, `security.checks.list`,
`security.audit.read` (read-only); `security.scan.run`,
`security.quarantine.manage`, `security.privacy.change` (write,
confirm each time); `security.permissions.change` (never
delegable). `AgentPolicy::evaluate` is the single decision point —
master switch, grant and confirmation are checked there.
`AgentPolicy::authorize(action_id, …)` is the enforceable gate a
host/transport must call first: it resolves the catalog action,
denies unknown actions, and audit-logs allow/confirm/deny alike;
only `Allow` may proceed (`NeedsConfirmation` is not a token and
must not be treated as covering a different action/target). The
JSON payload renderers (`api_status`, `api_list_checks`,
`api_list_actions`, `api_audit_tail`) are host-internal and do not
check permissions themselves — never expose them directly as
agent/MCP tools. There is no socket/IPC/MCP transport yet, and no
agent execution path for the write catalog actions
(scan/quarantine/privacy) — they exist as gated catalog entries
only. Audit entries are SHA-256 hash-chained over a
length-prefixed canonical form (format v2; v1 logs will not
verify), append-only through the API, and in-memory in the GUI
until persistence is wired; tail truncation needs an externally
anchored head hash to detect. `--json` is a local-user CLI dump,
not an agent call, and prints status/checks without a grant.

## Integration

The crate is intentionally **detached from the root workspace**
(its own empty `[workspace]` table, same pattern as
`crates/tls-rustls`) so parallel suite work does not churn the root
`Cargo.toml`/`Cargo.lock`. To integrate: add
`"crates/crabby-security"` to the root workspace members, remove
the detached `[workspace]` table from its `Cargo.toml`, and delete
its local `Cargo.lock`/`target`. No dependency or allowlist changes
are needed (path deps only: foundation, platform, render,
crabby-text, ui).

## Known stubs / next steps

- Windows probes (netsh firewall, Defender, BitLocker, Get-HotFix)
  and macOS probes (socketfilterfw, FileVault, SIP, Gatekeeper,
  softwareupdate history) are implemented and parser-tested but
  **unverified on hardware** (see WINMAC_BACKENDS.md). Per-app
  privacy grants still return labeled "not verified".
- No IPC transport for the agent API yet. GUI persistence is
  wired (see Durable state above); the CLI `--once`/`--json`
  paths remain read-only and do not load or write state.
- Per-app permission enumeration (Flatpak portals, TCC, Windows
  privacy) and firewall ruleset reading behind an explicit
  elevation prompt.
- Scheduled scans / signature freshness are not claimed; ClamAV
  presence is detected, its update state is not.
