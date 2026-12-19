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
| Protection overview | Firewall, updates, disk encryption, account sign-in, app permissions, agent API, malware scanning, kernel hardening, backup — weighted score, grade, worst-first recommendations |
| Firewall probe | ufw enable state from `/etc/ufw/ufw.conf`; firewalld/nftables/iptables presence is reported as not-verified (rules need admin rights) |
| Updates probe | apt stamp age, pending-reboot flag, auto-upgrades config; other package managers detected, freshness not yet probed |
| Disk encryption | LUKS volumes via `/sys/block/*/dm/uuid` `CRYPT-` targets; BitLocker/FileVault not probed yet (labeled) |
| Account | root sign-in and gdm/lightdm autologin are verified findings; password/lock/2FA labeled not-verified |
| App permissions | Flatpak/Snap runtime + app counts; individual grants not enumerated yet (labeled) |
| Backup signal | Aggregated from the Crabby Backup jobs file (`CRABBY_BACKUP_JOBS`, else XDG/APPDATA/`~/.config/crabby/backup-jobs.txt`): no file = Not verified, unreadable/oversized/non-UTF8 file = Not verified (named as such), malformed entries Crabby Backup would reject = Needs attention, no/disabled/manual-only jobs = Needs attention, enabled+scheduled = still Not verified (configuration is not proof of a successful run; destination history is not read) |
| Scan | ClamAV detection (`clamdscan`/`clamscan` + `--version`), real scan of a chosen/dropped file, engine-scoped verdicts, `--scan` exit code 3 on detection; signature freshness probed from the daily (else main) database mtime in standard ClamAV dirs — bytecode alone never counts and a future-dated database is not verified (≤2 days fresh, 3–7 attention, >7 at risk, none found = not verified) |
| Hash | Streamed SHA-256, `--hash FILE`, drop-a-file in the GUI |
| Quarantine | Real move into a quarantine dir under a unique full-hash name reserved with `create_new` (never overwrites an existing held file), `0600` + no execute bits on unix, copy verified by re-hash before the original is removed, restore/delete state machine, tab-escaped persistence format. Guard judges paths lexically normalized, canonicalized, and via canonical parent — relative traversal, symlinks into system dirs, `/usr` itself, case variants, and `C:\Windows` are refused; symlink/non-regular sources are refused. Restore/delete/verify validate the stored path (quarantine-shaped name, inside the known quarantine directory) so a tampered registry cannot delete/restore arbitrary files; restore is no-clobber including dangling-symlink destinations |
| Privacy toggles | Model with locked product promises (no telemetry, audit logging always on), opt-in crash reports, update checks, nearby discoverable, agent-API master switch; system settings are labeled "model only" and do not claim to apply |
| Agent API | Semantic catalog (`security.status`, `security.checks.list`, `security.scan.file`, …), deny-by-default scopes, writes always require per-action human confirmation, permission-changing scope is never delegable, master switch in Privacy |
| Audit log | Append-only, SHA-256 hash-chained entries (edit/delete breaks the chain and is detected), viewer in the Agent tab, tab-escaped persistence with verification on load |
| SSH server | `sshd_config` global section: root/empty-password sign-in is At risk, password auth is Attention, key-only is Protected, unset defaults are Not verified; `Match` blocks are not evaluated |
| SSH keys | `~/.ssh` and private-key permission bits; group/other access is At risk with a rotate recommendation |
| Passwordless sudo | `NOPASSWD` grants in readable sudoers/sudoers.d; unreadable sudoers (the unprivileged norm) is Not verified |
| Command search path | Relative, empty, current-directory, or world-writable PATH entries are At risk |
| Durable state | Privacy toggles, agent grants, quarantine registry, and the audit log persist under the per-user state dir (`$CRABBY_SECURITY_HOME`, else XDG/APPDATA/Application Support); quarantined bytes live there, not in shared temp. Writes stage through unique `create_new` temp files (`0600` at creation on unix), fsync, rename, parent-directory fsync — a planted temp symlink is never followed — and all four files are staged before any rename, so a staging failure changes nothing (the rename phase is sequential; no multi-file transaction is claimed). Loads are size-capped per file (privacy/policy 64 KiB, quarantine 4 MiB, audit 16 MiB). A state file that fails verification (tampered audit chain, hand-edited non-delegable grant, corrupt/oversized/symlinked privacy file, locked-toggle flip) puts the app in labeled session-only mode instead of being silently reset or overwritten |

## CLI

```sh
crabby-security [--theme light|dark|glass]          # GUI
crabby-security --once                              # text report
crabby-security --json                              # status + checks + actions JSON
crabby-security --hash FILE                         # SHA-256
crabby-security --scan FILE                         # hash + ClamAV if installed
crabby-security --render out.png [--page overview|scan|privacy|agent|vault] [--theme ...]
```

Env: `CRABBY_SEC_THEME`, `CRABBY_SEC_RENDER`, `CRABBY_LOCALE`.
`--locale en|es|fr|de` localizes the window chrome (title, pages,
category/status labels, subtitles); probe detail/evidence text
stays English because it names files/commands verbatim. Keys:
`1`–`5` switch pages, `R`/`F5` re-checks, `Esc` closes dialogs,
`Tab`/`Shift+Tab`/arrows move keyboard focus (SuiteA11y semantic
hits with names/roles/states, roving nav/theme groups, modal
focus containment, status announcements via live region),
`Enter`/`Space` activate the focused control through the same
click path as the pointer. Dropping a file on the window
hashes/scans it.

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
JSON payload renderers (`api_status`, `api_health`,
`api_list_checks`, `api_recommendations`, `api_list_actions`,
`api_audit_tail`) are host-internal and do not
check permissions themselves — never expose them directly as
agent/MCP tools. On the agent bus (`crabby-agent`) the read verbs are dispatched:
`security.actions/evaluate/status/checks/health/recommendations/audit`
(health/recommendations refuse until the same read scopes are
granted; `healthy` is never true while anything is unverified).
There is no socket/IPC/MCP transport yet, and no
agent execution path for the write catalog actions
(scan/quarantine/privacy) — they exist as gated catalog entries
only. Audit entries are SHA-256 hash-chained over a
length-prefixed canonical form (format v2; v1 logs will not
verify), append-only through the API, and in-memory in the GUI
until persistence is wired; tail truncation needs an externally
anchored head hash to detect. `--json` is a local-user CLI dump,
not an agent call, and prints status/checks without a grant.

## Vault & sign-in (page 5)

Password vault, authenticator codes and passkeys, with the same
honesty contract as the rest of the tool: what is implemented is
labeled implemented, what is a model or stub says so in the UI.

### Password vault (`crates/crabby-security/src/vault.rs`)

Real encrypted-at-rest store; **no homebrew crypto**.
Composition from pure-Rust crates (ADR 0002; see
DEPENDENCY_AUDIT.md for the honest audit status of each):

| Piece | Construction |
| --- | --- |
| Key derivation | Argon2id (RFC 9106 v0x13) via RustCrypto `argon2 =0.6.0`, OWASP defaults 19 MiB / t=2 / p=1, 128-bit random salt; verified against vectors cross-checked with the reference implementation. Legacy PBKDF2-HMAC-SHA256 vaults (600,000 iterations) still unlock and migrate to Argon2id on unlock/password change, with the password verified in constant time before re-keying |
| Encryption | ChaCha20-Poly1305 AEAD (RFC 8439, RustCrypto `chacha20poly1305`), fresh 96-bit nonce per save, full file header (magic, version, KDF id, KDF parameters, salt, nonce) as AEAD additional data so KDF-parameter tampering fails authentication; header KDF parameters are also range-capped before derivation so a hostile file cannot force unbounded CPU/memory work |
| Randomness | OS RNG (`/dev/urandom`, `BCryptGenRandom` on Windows) via `foundation::tls::fill_random`; generation refuses to proceed without it |
| Entries | Logins, secure notes, passkey references (no secret — the private key stays on the authenticator), optional TOTP secret with explicit parameters (algorithm/digits/period; versioned payload-v2 block, strict parsing, payload-v1 secret-only entries mean the otpauth defaults SHA-1/6/30s and stay byte-compatible), favorites, timestamps; strict length-prefixed payload parser with caps |
| Behavior | Lock/idle auto-lock (5 min), master-password change re-salts and upgrades the work factor, `needs_rehash` flags below-default vaults, reuse/weak/stale/no-TOTP health counts, case-insensitive search (never over secrets), CSV import (browser/manager shape), atomic `0600` save under an inter-process advisory session lock (below), header readable without the password for the locked UI |
| Generator | OS-RNG passwords with rejection sampling (no modulo bias), per-class guarantee + shuffle, approximate entropy readout; heuristic strength estimator labeled as an estimate |

Honest limits:

- **Argon2id audit status:** the RustCrypto `argon2` crate
  carries no formal-audit statement we can cite. It is adopted
  under ADR 0002's "audited OR widely deployed" criterion, the
  same basis as `sha2`/`hmac` in the tree — a deployment-trust
  argument, not an audit claim. Format v2 / KDF id 2 is
  Argon2id; v1 / KDF id 1 PBKDF2 files remain readable and
  migrate forward, but older builds cannot open v2 vaults.
- In-memory hygiene is best-effort overwrite on lock/drop; memory
  is not `mlock`ed and swap/hibernation are out of scope.
- **No plaintext export, by design.** Encrypted backup = copy the
  sealed file. CSV import exists for migration in; delete the
  source CSV afterwards.
- Wrong password and corrupted/tampered file are
  indistinguishable (single AEAD failure) and reported as such.
- The GUI page shows locked-vault header metadata, a live TOTP
  demo and the real generator. **Creating a vault, unlocking it,
  browsing entry summaries (id/kind/title/username — never
  secrets), adding a login entry, revealing one entry's secret,
  and editing/deleting entries in the window are wired**
  (`vault_gui.rs` form over the same vault core; masked fields
  wiped after every attempt, create is create-exclusive and
  refuses to overwrite any existing vault file in any form —
  regular file, dangling symlink, directory, FIFO — and a
  non-regular or symlinked vault path is reported as
  unreadable/tampered, never as "no vault yet"):
  - **Idle auto-lock is enforced**, not just modeled: 5 minutes
    without a key/click/operation in the dialog locks the form
    (fields, summaries and any reveal wiped, session lock
    released) even if the dialog is left open untouched; the
    window also locks on close/Escape/Lock. A backwards clock
    neither locks early nor extends the deadline.
  - **Reveal is explicit and brief**: secrets are masked by
    default and in summaries; revealing one entry shows it for
    15 seconds, then it re-masks (also on navigation, typing,
    Escape, edit/delete, and lock). The secret is borrowed from
    the vault's own copy and never enters a message, summary,
    or audit label (fixed labels only). There is still no
    secret export.
  - **Edit/delete persist before claiming success**: edit
    (title/username, secret replaced only if typed — blank
    keeps the current secret; kind/URL/notes/TOTP/favorite/
    creation time preserved) rolls memory back to the original
    entry if sealing/saving fails. Delete needs an explicit
    request-then-confirm pair; if its save fails the form
    fails closed and locks rather than claiming a deletion
    disk may not have, so re-unlocking shows what is stored.
    Add-entry likewise rolls back in memory on save failure.
    One named ambiguity: a parent-directory sync failure after
    the atomic rename reports failure even though the new file
    is already in place (the error says so); no success is
    claimed either way.
  - **Inter-process session lock**: create/unlock acquire an
    advisory OS file lock on `vault.crabvault.lock` beside the
    vault before touching the file, hold it for the whole
    unlocked session, and save only through the locked save
    paths under it. A second CrabbyFiles window/process
    unlocking or creating the same vault waits a bounded
    5 seconds, then fails closed with a fixed "open in another
    window" message (no path or secret in the message or audit
    label) instead of racing or silently overwriting entries.
    Manual lock, auto-lock, and closing/dropping the dialog
    release it (after wiping). The lock file itself is left in
    place — the kernel releases the lock when the holder's
    handle closes, including on process death, so a leftover
    lock file is not a stale lock. **Advisory-only limit**: a
    hostile process running as the same user can ignore or
    unlink the lock; it prevents accidental lost updates
    between cooperating CrabbyFiles processes and is not a
    security boundary against same-uid malware. Read-only
    header display takes no lock (atomic-rename saves mean it
    always sees a complete old or new vault).
  - **File hardening on Unix**: vault and lock files are
    `0600` (created so and verified/tightened before use),
    saves stage a unique `create_new` temp (`0600`, fsync,
    rename, parent-directory fsync; a planted temp symlink is
    never followed), and symlinked/non-regular/multi-hardlink/
    group-or-other-accessible vault or lock files, symlinked
    parent-directory components, and other-writable vault
    directories are refused rather than followed or silently
    replaced. `O_NOFOLLOW` open is used on Linux/macOS; on
    other Unix targets a stat/open swap race remains.
  - **Still owed / not claimed**: live-window proof of the
    dialog flows (evidence so far is the form state machine's
    unit tests over real files, not a driven window), a dialog
    screenshot, and Windows proof — on non-Unix targets there
    is no `0600` mode or `O_NOFOLLOW` here (the created file
    inherits the directory's ACLs; `create_new` exclusivity
    and the OS file lock still apply), so Windows ACL behavior
    is unverified. TOTP enroll/verify entry is likewise wired
    (masked fields, cleared after every attempt) over the same
    core as the headless path.

### Authenticator codes (`crates/crabby-security/src/totp.rs`)

HOTP (RFC 4226) and TOTP (RFC 6238) with HMAC-SHA-1 (the
otpauth default most services issue; HMAC is not broken by
SHA-1 collisions), HMAC-SHA-256 (RustCrypto) and HMAC-SHA-512
(RFC 2104 construction over the audited SHA-512, verified
against RFC 4231). The generator is verified against the
**RFC 6238 Appendix B** vectors. Base32 (RFC 4648) secrets,
`otpauth://` URI parse/build, 6–8 digits, configurable period,
constant-time verification with ±window drift tolerance and a
replay guard (an accepted counter is never accepted twice).

Production verification over the real vault is wired both
headlessly (`--totp-enroll ID` / `--totp-verify ID`, master
password and code on stdin only) and in the window (Enroll
TOTP / Verify code on the Vault page, masked fields cleared
after every attempt). Both call the same core
(`totp_verify.rs`): MAC-bound replay state persisted before
acceptance is reported, persisted throttling, fail-closed on
missing/corrupt/foreign state. Entries carry explicit TOTP
parameters (see the vault entry row above); legacy
secret-only entries verify with the otpauth defaults they
were enrolled under.

### Passkeys (`crates/crabby-auth/src/passkey.rs`)

WebAuthn model with honest stubs, zero dependencies like the
rest of `crabby-auth`:

- Real: creation/request options with WebAuthn validation
  (challenge ≥ 16 bytes, RP-id shape, origin-in-scope checks,
  timeout bounds, COSE algorithm preferences ES256/EdDSA/RS256),
  authenticator-data parser (rpIdHash, UP/UV/BE/BS/AT/ED flags,
  signCount, attested credential id; COSE key carried opaque),
  `clientDataJSON` build/parse with type/challenge/origin
  checks, base64url (RFC 4648 §5), credential registry with
  sign-counter clone detection, ceremony state machine with
  challenge expiry.
- Not implemented, fail closed: CTAP2 transport, platform
  authenticators (Windows Hello / Touch ID / Android),
  attestation verification, COSE key parsing, and assertion
  signature verification. `UnavailablePasskeyBackend` returns
  `BackendUnavailable` for every ceremony and
  `verify_assertion_signature` returns `NotImplemented` —
  never success. The UI says "Not available yet".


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
- Scheduled/real-time scans are not claimed; ClamAV presence and
  signature-database freshness are probed, scan scheduling is not.
- Backup success is not verified: only job configuration is read,
  not destination run history. Backups outside Crabby are invisible
  to the probe and reported as such.
- i18n covers window chrome only; probe evidence/detail, dialogs
  and vault text remain English. Screen-reader proof on a real AT
  stack is still owed (semantic hits/focus/announcements are wired
  and unit-visible, not AT-verified).
