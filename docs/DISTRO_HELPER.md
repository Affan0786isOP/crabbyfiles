# Privileged installer helper — design (gate 1)

Status: **validation/IPC/audit/polkit implemented, plus the
sandbox execution backend** (2026-12-18, gate 1). `crates/crabby-installer/src/helper.rs`
is the validation core and
`crates/crabby-installer/src/bin/crabby-installer-helper.rs`
the binary: strict sealed-manifest parsing (unknown/duplicate
keys refuse even with a recomputed digest), the job
allowlist/order/destructive-flag table, partition-geometry and
generated-file containment checks, typed-device/approved-digest
binding, helper-side target re-probing with identity match and
the probe refusal rules, one-request Unix-socket IPC (plus
request-file/stdin), a structured progress-event stream, and
an append-only audit log with symlink guards. The polkit
policy ships in the live image
(`org.crabbyfiles.installer.policy`, `auth_admin` in every
slot, never `auth_admin_keep`/`yes`) and `stage-suite.sh`
stages the helper binary beside the suite; `validate-distro.sh`
pins both. Nothing in this document authorises writing a real
disk: destructive execution is still refused in code
(`--execute` validates, then enumerates the QEMU gate,
real-hardware gate and prototype-build refusals). The
execution backend exists in sandbox form
(`helper_exec.rs`, `--execute-sandbox <image> --target-root
<dir>`): behind the same envelope binding, it runs the
validated jobs against a file-backed image and target-root
directory only — real GPT bytes (protective MBR, primary and
backup headers/entries, CRC32s) at the manifest geometry,
mount-point tree, machine-id, fstab, locale, keyboard, a
user account whose shadow entry carries a real
SHA-512-crypt (`$6$`) hash of the fd-transported user
password (root stays locked; see "Two-secret protocol"),
display-manager, GRUB and persistence config. It never opens
a block device, refuses symlinked/non-regular images,
non-empty target roots and LUKS manifests (no cryptsetup path;
never an unencrypted root dressed as encrypted), creates no
filesystem inside partitions and unpacks no packages
(generated files materialise empty at their sealed mode
unless a config job writes real content). Peer-credential
(`SO_PEERCRED`) checks and the two-secret fd plumbing are
implemented in the core/client: socket peers must match
`--allow-uid` (or `PKEXEC_UID` under polkit) exactly,
checked before the request is read and recorded in the
audit log; the user password (always, at execute) and the
LUKS passphrase (iff the plan encrypts) arrive only on
separate inherited fds, held in redacted in-memory
wrappers, with per-secret presence refusals
(`user-password-missing`, `luks-passphrase-missing`,
`*-unexpected`, `*-too-short`). The helper binary's
argument parser and read order are wired to the two fds
(`--secret-fd` remains only as the legacy LUKS alias), and
the sandbox executor consumes the user password: it hashes
it into the target shadow entry and refuses if hashing
fails. The GUI-side invocation client
exists (`helper_client.rs`, `crabby-installer
--invoke-helper validate|execute`): it preflights the sealed
manifest locally so a plan that cannot pass never triggers a
polkit prompt, launches the helper under `pkexec` with a
one-shot socket in a private 0700 directory, sends the
request envelope, passes the user password and any LUKS
passphrase only on their inherited pipe fds, and parses
the event stream strictly
into a verdict. Gates 3 (QEMU install test) and 5 (real
hardware) remain unmet; the real execution backend and
security review are owed before any destructive job can
run.

## Two-secret protocol

An install needs two distinct secrets. They are not
interchangeable and neither substitutes for the other:

| Secret | Required | Forbidden | Transport |
| --- | --- | --- | --- |
| User password | every execute dispatch | validation | `--user-password-fd <fd>` (client: fd 3) |
| LUKS passphrase | execute iff the plan encrypts root | validation; unencrypted plans | `--luks-passphrase-fd <fd>` (client: fd 4; legacy alias `--secret-fd`) |

Rules, enforced helper-side (`helper::secret_presence_refusals`
/ `install_secrets_refusals`) and identically in client
preflight (`helper_client::preflight_secrets`) and wizard
dispatch (`WizardRun::run_execute`):

- Validation carries neither secret; supplying either
  refuses (`user-password-unexpected` /
  `luks-passphrase-unexpected`).
- Execution carries exactly the required set; a missing
  one refuses (`user-password-missing` /
  `luks-passphrase-missing`) before any gate opens, and an
  unneeded LUKS passphrase refuses
  (`luks-passphrase-unexpected`). The helper never accepts
  secret material it has no use for.
- Each secret is a single bounded line (≤ 4096 bytes, no
  NUL/newline), at least 8 characters
  (`*-too-short` re-checked helper-side), held only in the
  redacted `Secret` wrapper (Debug shows neither value nor
  length), cleared after transport/use and overwritten on
  drop. Secrets never appear in argv, the manifest, the
  request envelope, events, the audit log, or rendered
  views; the sealed `etc/crabby/install-secrets.conf`
  records only the presence rules, never values.
- The wizard captures the user password at
  `WizardRun::prepare` (validated by the manifest build),
  keeps it only in the wrapper, takes it at execute
  dispatch, and clears it on cancel or a refused dispatch.
  The LUKS passphrase comes from the Install-step entry
  (`PassphraseEntry`, fully redacted Debug) at dispatch.
- Argument discipline for the helper binary (strict usage
  errors, exit 2): each fd flag at most once, fd ≥ 3,
  `--secret-fd` and `--luks-passphrase-fd` mutually
  exclusive, the two secret fds distinct. Read order
  mirrors the client write order: request, user password,
  LUKS passphrase, each to EOF, bounded.

**Password hashing is implemented in the sandbox
backend.** The sealed plan text still carries
`user:!CRABBY-PASSWORD-PENDING:...` — a placeholder, not a
set password: the hash cannot be sealed into the plan
because its salt is drawn at execute time. At execute
dispatch the helper hashes the fd-transported password
helper-side (`crates/crabby-installer/src/shadow_crypt.rs`)
and the installed shadow entry is
`user:$6$rounds=200000$<16-char salt>$<86-char hash>:...`;
the marker never reaches the installed tree, and a hashing
failure (too-short password, no OS randomness for the
salt) refuses the whole run before any write or journal
creation rather than falling back to the marker or a
locked account. The plaintext is cleared immediately
after the executor returns; it never appears in argv, the
manifest, events, the audit log, or the target tree
(fixture tests assert the marker is gone from the written
shadow, the hash verifies against the transported
password and not a wrong one, and the plaintext is absent
from the written shadow and install-secrets.conf; the
manifest's no-password property is pinned in configgen
tests).

Format decision: SHA-512-crypt (`$6$`, Drepper's spec) is
the glibc/libxcrypt format every Debian PAM stack
verifies, including ones too old for yescrypt. Yescrypt
(`$y$`, the current Debian default) has no audited
pure-Rust implementation in this workspace, and writing
one from scratch here would be a far larger primitive to
trust; argon2id exists in the workspace
(`crabby-security`'s vault) but `$argon2id$` is not a
stock Debian shadow format — it needs libargon2 plus PAM
support in the target, which nothing here establishes.
`$6$` needs only SHA-512, already exposed by
`foundation::crypto` from the exact-pinned RustCrypto
`sha2` crate (ADR 0002), so no dependency was added.
Known-answer tests pin published Drepper vectors
(cross-checked against system libxcrypt during
development), so the output is glibc-verifiable by
construction. Honest limits: SHA-512-crypt is not
memory-hard and is GPU-friendly — the 200,000 rounds
(libxcrypt's legacy default is 5,000; the count is
recorded explicitly in the entry) are the mitigation, and
PAM rehash-on-login to yescrypt at first password change
remains the stronger end state, not claimed here. No live
Debian login against a written entry has been proven;
that is gate 3 (QEMU) evidence, still owed, and real
`--execute` remains gate-refused.

**Binary wiring status:** the core rules, client transport
(two pipes, fd 3/4), wizard dispatch, and the helper
binary (`src/bin/crabby-installer-helper.rs`) are wired end
to end: the binary parses `--user-password-fd` /
`--luks-passphrase-fd` (legacy `--secret-fd` alias for the
LUKS fd only), reads request then user password then LUKS
passphrase in protocol order, enforces
`install_secrets_refusals` (execute and execute-sandbox
both count as executing), passes the user password to the
sandbox executor for shadow hashing, and clears both
secrets immediately afterwards. The LUKS passphrase still
has no consumer (no cryptsetup path; LUKS manifests refuse
in sandbox preflight) and real `--execute` is still
gate-refused, so in those modes the secrets are cleared
unused.

## Boot configuration (generated plan text)

`configgen` generates Debian-shaped boot config; the
helper re-validates the sealed shape (firmware/partition/
file agreement) before any backend runs:

- **LUKS root:** `/etc/crypttab`
  (`crabby-root UUID=<container> none luks`),
  `/etc/cryptsetup-initramfs/conf-hook` (`CRYPTSETUP=y`),
  kernel `cryptopts=target=crabby-root,source=UUID=<container>,luks`
  (Debian initramfs-tools form; Arch `cryptdevice=` is
  refused by validation), exactly one
  `root=UUID=<inner-fs>`, GRUB `insmod cryptodisk` +
  `insmod luks2` + `cryptomount -u <container>` +
  `GRUB_ENABLE_CRYPTODISK=y`, search by inner-fs UUID.
  Container, inner-filesystem, and ESP UUID placeholders
  are distinct layers and must stay distinct when the
  helper substitutes read-back UUIDs. The recovery entry
  carries the identical unlock/root tokens as the main
  entry (parity is validated).
- **Firmware:** UEFI plans carry an ESP and no bios_grub;
  BIOS+GPT plans carry a bios_grub (EF02, no filesystem,
  never formatted/mounted) partition and no ESP, in erase,
  alongside, and manual modes. GRUB insmods the module for
  the actual root filesystem (`ext2` driver for ext4,
  `btrfs`, `xfs`) plus `part_gpt`; a wrong-fs module
  refuses validation.
- **Kernel path:** Debian versioned
  `/boot/vmlinuz-CRABBY-KERNEL-VERSION` /
  `/boot/initrd.img-CRABBY-KERNEL-VERSION` placeholders;
  the helper substitutes the installed kernel version read
  back from the target. No `/vmlinuz` symlink is assumed.
- **Manual mode:** MiB-precision sizes end to end (a
  512 MiB ESP no longer floors to 0 GiB), distinct
  root/ESP-or-bios_grub/home/swap selections with
  filesystem checks (ESP fat32 never reformatted, home
  ext4/btrfs/xfs kept or formatted by explicit choice,
  swap must be an existing swap partition). Core
  model/layout/validation is implemented; the Partitions
  step rows that set the selections are GUI wiring.
- **Usernames:** one shared reserved list
  (`model::RESERVED_USERNAMES`, incl. `sudo`, `admin`,
  `systemd-*`) for wizard and helper; the helper re-checks
  the sealed username.

All of this is fixture/plan-text evidence only. Booting
the generated config (LUKS unlock at GRUB and initramfs,
BIOS bios_grub boot, recovery parity) is gate 3 (QEMU)
and gate 5 (real hardware) proof, still owed.

## Why a helper at all

Partitioning, formatting, mounting and bootloader installation
need root. The installer GUI must never run as root: it parses
untrusted input (disk labels, filesystem headers, locale data),
renders with a large UI engine, and is exactly the code most
likely to have bugs. So execution splits in two, Calamares/
polkit-style:

- **GUI (unprivileged, exists today):** probes read-only
  (`probe.rs`, `hardware.rs`), collects choices, builds the
  digest-sealed install manifest (`manifest.rs`) and generated
  config bundle (`configgen.rs`), shows the Summary, and asks
  the user to type the target device and approve the digest.
- **Helper (privileged, exists — validation/IPC/audit plus sandbox backend; real destructive execution still gate-refused):** a small,
  single-purpose, auditable binary that receives *only* a sealed
  manifest plus the user's typed confirmation, re-validates
  everything itself, and executes the job list with argv-vector
  subprocesses (never a shell string). It has no UI, no network,
  no plugin surface, and no general-purpose command channel:
  the manifest schema *is* its entire input language.

The helper trusts nothing from the GUI. A compromised or buggy
GUI must not be able to talk it into writing a different disk,
a different layout, or arbitrary files. Every fact that matters
is re-established by the helper at execution time (below).

## Authorisation (polkit-style)

- The helper is activated per-install, not a long-running
  daemon: the GUI asks the system authorisation service
  (polkit on the Debian base) for the action
  `org.crabbyfiles.installer.execute`, with the manifest digest
  and target device as action details so the prompt can show
  exactly what is being approved.
- The action requires admin authentication
  (`auth_admin_keep` is **not** acceptable for the destructive
  step; use `auth_admin` so each install re-authenticates, and
  never `yes` for active/local subjects). On the live session
  this means the live user must set/know an admin credential
  first — autologin must not silently imply install rights.
- Authorisation is bound to one manifest digest + one target
  device + one helper invocation. A second install, a changed
  plan, or a changed target needs a fresh prompt. There is no
  "remember this approval" for destructive jobs.
- The helper also checks its caller: the invoking uid/session
  must match the authorisation result, and the manifest must
  arrive over the IPC channel below — not via a world-writable
  file another process could swap between approval and use.

## IPC surface

Deliberately tiny, one request per helper invocation:

- Transport: a Unix socket (or D-Bus system-bus method, if the
  base image already carries it for polkit) with peer-credential
  checks (`SO_PEERCRED`). No TCP, no abstract-namespace socket
  without credentials, no environment-variable input.
- Request: `{ schema, manifest_text, typed_device,
  approved_digest }` plus secrets on separate inherited fds
  (user password, LUKS passphrase — see "Two-secret
  protocol") — secrets never travel in the manifest, argv,
  environment, events, or the audit log, matching the
  existing "password never in plan text" rule.
- Response: a stream of structured progress events
  (`job_started`, `job_progress`, `job_done`, `refused`,
  `failed`, `finished`) with stable machine-readable codes,
  mirroring the `Refusal { code, message }` shape already used
  by preflight. The GUI renders; it cannot steer. There is
  no cancel message: the helper is one-shot per invocation,
  so cancellation exists only before dispatch (the wizard
  drops the run and clears the captured password). Once
  execute is dispatched it cannot be recalled; a transport
  failure after dispatch renders as outcome unknown, and
  the audit log/journal say how far it got. (An earlier
  draft designed a between-jobs `cancel` message; it was
  never implemented and is not part of the protocol.)
- Size/rate limits: one manifest (bounded, e.g. 1 MiB), one
  execution at a time (install lock, as the model already
  sketches), no retries inside the helper.

## Plan validation inside the helper

In order; any failure refuses the whole run before the first
destructive job, with every applicable refusal reported (the
`evaluate_preflight` enumeration style):

1. **Digest-sealed manifest verification.** Recompute the
   SHA-256 of the canonical body and compare with both the
   manifest's own `digest_sha256` line (`verify_rendered`) and
   the digest the user approved. Mismatch, truncation, unknown
   schema, or unknown fields refuse. Placeholder UUIDs must
   still be labelled placeholders; the helper substitutes real
   UUIDs read back after formatting and never trusts supplied
   ones.
2. **Typed confirmation.** `typed_device` must equal the
   manifest target exactly (no basename/abbreviation matching).
3. **Target re-probing at execution time.** The helper re-runs
   the read-only probe (`probe.rs` classification) itself, at
   execution time — GUI-supplied probe results are display
   data, not evidence. The probed target must match the
   manifest identity (device, model, size, removable flag);
   any plan/target mismatch refuses, because the disk may have
   been swapped since the Summary step. The manifest also
   seals the target's serial/WWN (`disk_serial`, empty when
   the probe exposed none; the helper parser accepts only the
   probe-normalised form), and the re-probe is bound to it in
   both directions, failing closed:
   - sealed serial present but the probed disk reports a
     different serial, or none at all — `target-serial-mismatch`
     (a same-model disk swapped onto the same device node does
     not inherit the approval);
   - sealed serial empty but the helper's probe can see one —
     `target-serial-unbound`: the plan was sealed without an
     identity the helper can see, so it must be re-approved
     with the current probe (a GUI/probe downgrade cannot
     silently drop the binding);
   - neither side has a serial (demo, file-backed and some
     virtual disks) — no serial refusal; identity rests on
     device+model+size+removable as before.
   Serial values appear in these local refusal messages, as
   model/device already do — the user is about to erase that
   disk and must be able to tell which one refused. The audit
   log carries only sanitised refusal codes, never messages,
   so a serial containing spaces cannot forge a log field or
   line. The sandbox execution backend (`helper_exec.rs`)
   runs only against a file-backed image with no probed disk,
   so there is no serial to bind there; it keeps the envelope
   binding (typed device, approved digest, boot-medium and
   size-floor manifest facts) and the image-size check, and
   invents no identity check of its own.
4. **Refusal rules** (same vocabulary as `probe.rs`
   `TargetRefusal`, re-checked by the helper, not inherited):
   - live boot medium;
   - host of the running root filesystem;
   - any mounted partition on the target;
   - virtual devices (loop/ram/zram/device-mapper and friends);
   - unknown/zero size, or size below the plan's requirement
     or the 16 GiB floor;
   - plan/target mismatch (identity, geometry beyond the disk,
     overlapping partitions, duplicate mounts — the
     `configgen::validate_partition_plan` rules re-run
     helper-side);
   - options the mode would silently ignore (the
     `manifest::option_errors` rules), so a sealed plan always
     means what the user picked.
5. **Job allowlist.** Job modules must be exactly the known
   Calamares-shaped set (`partition`, `luks`, `mount`,
   `unpackfs`, `machineid`, `fstab`, `locale`, `keyboard`,
   `users`, `displaymanager`, `grub`, `persistence`,
   `umount`) in a sane order with destructive flags matching
   the helper's own table. Generated files must match the
   manifest's per-file SHA-256 and land only under the target
   mount root with the manifest's modes; path traversal,
   absolute paths and symlink escapes refuse.
6. **Subprocess discipline.** External tools (partitioning,
   mkfs, cryptsetup, grub-install, efibootmgr) run as argv
   vectors with a scrubbed environment, absolute paths, and
   captured output into the audit log. No shell, ever. Values
   interpolated into argv or config text come only from
   validated tokens (the existing kernel-command-line and
   locale/zone validation is the model).

Only after all of that may the first destructive job run, and
the mounted/medium checks are re-run immediately before it
(the world can change between validation and execution).

## Audit log

- Append-only, root-owned log (e.g.
  `/var/log/crabby-installer/helper.log` on the live system,
  copied into the installed system) recording: timestamp,
  authorising uid, manifest digest, target identity as probed
  by the helper, every refusal, each job started/finished with
  exit status, and the final verdict. Secrets and passwords
  are never logged; generated-file hashes are.
- The log is evidence, not a control: a failed install must be
  diagnosable from it, and a successful one reproducible
  (manifest digest + helper version + tool versions).
- The sandbox executor's report (actions taken/refused,
  deterministic, no timestamps) is the prototype of this
  shape; the real log adds timestamps and identity.

## The sandbox executor (what exists today)

`crates/crabby-installer/src/sandbox.rs` is gate-1/3
groundwork, not the helper: it applies a sealed plan's layout
**only** to a pre-sized regular file (an image), writing inert,
documented, deterministic layout metadata (magic-headed header
blocks, explicitly "not a real partition table, not bootable").
It never opens a real device, never mounts, never formats, and
refuses — each refusal tested — block/char devices, symlinks,
paths under `/dev`, `/proc`, `/sys`, system directories,
mounted paths, non-regular files, images smaller than the
plan requires, non-erase modes, and digest mismatches. It
proves the validation/refusal/reporting shape end to end
without any privilege. It proves nothing about real disks,
real partitioning, or booting; the QEMU install harness
(gate 3) is still owed and is the next execution-shaped step.

## Honest limits

- **Destructive execution is not implemented.** The helper
  validates and audits; `--execute` refuses, and only the
  sandbox backend runs jobs, against a file-backed image and
  target-root directory. `execute_real`
  still refuses unconditionally. The GUI side is wired:
  `helper_client` invokes the helper under polkit, and
  `wizard_run::WizardRun` bridges the wizard model to it
  (seal, typed-device/digest confirmation binding checked
  through the helper's own parser, validate/execute
  dispatch, helper events mapped onto Install progress,
  refusal explanations, cancel only before dispatch — the
  one-shot helper cannot be recalled). The rendered Install
  step consumes `WizardRun::install_step_view_with`
  (masked LUKS entry, execute blocked until ready) in the
  GUI; manual home/swap/bios_grub selection rows in the
  Partitions step are the remaining GUI wiring for the
  manual-mode core.
- Peer-credential checking on the socket is implemented
  (SO_PEERCRED via direct `getsockopt`, exact-match
  `--allow-uid`/`PKEXEC_UID` policy checked before the
  request is read, peer recorded in the audit log;
  platforms without SO_PEERCRED fail closed), on top of the
  0600 socket in a private directory plus polkit.
- The polkit action is shipped in the live image but has
  never been exercised against a real polkit daemon.
- Secure Boot, dual-boot shrink safety and LUKS recovery
  are out of scope here and remain gates 4–5 work.
  Interrupted-install recovery has a journal and classifier
  (next section), sandbox execution writes the journal as
  it runs (`--journal`), and an interrupted journaled
  sandbox run can be resumed (`--journal <path> --resume`);
  the wizard surfaces a probed journal on its Welcome step
  (`recovery_surface`, `--recovery-journal` /
  `CRABBY_INSTALL_JOURNAL`, read-only `--recovery-notice`),
  with resume disabled until identity is re-probed
  verified. Journal placement is canonical
  (`journal_placement`): discovery is explicit flag, then
  `CRABBY_INSTALL_JOURNAL`, then
  `/var/lib/crabby-installer/install-journal.txt`
  (relocatable via `CRABBY_INSTALL_STATE_DIR`, absolute
  only); the wizard probes the canonical journal by
  default on GUI launch (missing = no notice; renders
  never probe it), and the helper journals there in
  sandbox form via `--journal-state-dir PATH` (conflicts
  with `--journal`, `--resume` allowed), preparing the
  parent directory guarded (0700 creation, symlinked
  components refused, and the immediate parent pinned:
  no group/other permission bits and owned by the
  effective uid where knowable — a pre-planted loose or
  foreign-owned state directory is refused, never
  silently repaired). Recovery identity re-probe matches
  serial-first, so device-node renumbering across a
  reboot does not hide the target; duplicate serial (or
  duplicate path when no serial was sealed) is
  `target-ambiguous` manual intervention, never a guessed
  first match. Real-execution journaling and
  recovery proof remain gates 4–5 work.
- Nothing here is a hardware claim: probing verdicts are
  fixture- and VM-proven only until gate 5.

## Interrupted-install recovery journal

`crates/crabby-installer/src/install_journal.rs` is the
record an interrupted install is judged from, plus the
classifier that judges it. It exists so that a power loss,
crash or cancelled run never has to be reconstructed from
guesswork about how far the helper got: either the journal
proves a safe resume point, or recovery refuses and a human
decides. The journal and classifier resume nothing by
themselves; resume execution exists only in the sandbox
form described below.

What the journal records, and nothing else (no secrets, no
passphrases, no generated-file contents):

- the sealed manifest digest the run was approved under;
- the target binding: disk device plus the sealed disk
  serial/WWN (empty when the probe exposed none, matching
  the manifest's `disk_serial` rule above);
- the install mode and the journal phase (`Planned`,
  `Validated`, `Dispatched`, `Running`, `Completed`,
  `Failed`, `Aborted`);
- one entry per job, in plan order: module, the helper
  table's destructive flag, and the job phase (`Pending`,
  `Started`, `Done`, `Failed`);
- a stable failure code when the run failed, if one was
  recorded.

Storage is guarded the same way as the audit log: writes
are atomic (same-directory temp file created owner-only
`0600`, synced, then renamed over the target, so a reader
sees the old journal or the new one, never a torn half),
symlinked parent components and symlinked or non-regular
targets (fifo, device, directory) refuse on both save and
load, the read is size-bounded, and corrupt, truncated or
unknown content refuses at parse. A journal that cannot
be parsed exactly is evidence of nothing; it is refused,
never repaired by guessing.

The classifier (`classify`) takes the journal plus freshly
established recovery facts (the digest and serial the
recovery flow re-probed, and whether the target is still
present) and returns exactly one verdict:

- `NotStarted` — the journal is still `Planned` or
  `Validated`, or the run aborted/failed before any
  destructive-flagged or destructive-class job started
  or finished; the install can
  simply be planned and approved afresh.
- `Resume { from_job }` — resume at the first job not
  `Done`; earlier jobs, destructive ones included, are
  recorded done and skipped, and a started or failed job
  at the resume point is one the idempotency table below
  proves safe to re-run. Resume still means full
  re-validation, target re-probing and a fresh
  authorisation for the same digest and device; the
  journal is not a standing approval.
- `Completed` — the journal phase is `Completed`; there
  is nothing to resume. (Every job `Done` under any other
  phase is `journal-inconsistent` manual intervention,
  not silently completed.)
- `ManualIntervention { reason }` — the recorded state
  cannot be proven safe to continue (below), including
  the target no longer being present.
- `IdentityMismatch { reason }` — a presented manifest
  digest differs from the sealed one, or the present
  target does not report the sealed serial. Recovery
  refuses: the disk now attached does not inherit the
  interrupted run, however similar it looks.

The never-guess rule governs everything between those
verdicts. A job recorded `Started` or `Failed` may have
done none, some or all of its work, and the journal
cannot tell which. So a started/failed job whose module
is in the destructive idempotency class (`partition`,
`luks`), a started/failed job whose module this build
does not know, and an inconsistent journal (above) all
classify as `ManualIntervention`, with a stable reason
code naming the module. The class is a property of the
module, decided in the classifier, not read off the
journal's sealed destructive flag — a manifest that
mislabels `partition` as non-destructive cannot talk
recovery into resuming past it. Conversely `grub` and
`persistence` carry the destructive flag in the helper's
authorisation table yet are idempotent-class here:
re-running them converges to the sealed state, so an
interrupted one resumes by re-running, still under the
fresh authorisation above. The classifier never invents
a resume point past an unknown outcome, and never treats
"probably finished" as `Done`.

Idempotency by module (`job_idempotency`) — what a
`Started`/`Failed` (interrupted) job may do on resume.
`Done` jobs are never re-run; a `Pending` destructive
job may still run on resume, but only after the
re-validation and fresh authorisation above.

| Module | Destructive flag | Class | Interrupted (`Started`/`Failed`) |
| --- | --- | --- | --- |
| `partition` | yes | destructive | manual intervention |
| `luks` | yes | destructive | manual intervention |
| `mount` | no | transient | resume: re-establish mounts from the sealed plan (runtime state only, nothing persistent to corrupt) |
| `unpackfs` | no | restartable | resume: re-unpack from the start; the copy overwrites its own output |
| `machineid` | no | idempotent | resume: re-run converges (no identity is established before first boot) |
| `fstab` | no | idempotent | resume: rewrite generated config from the sealed plan |
| `locale` | no | idempotent | resume: rewrite generated config from the sealed plan |
| `keyboard` | no | idempotent | resume: rewrite generated config from the sealed plan |
| `users` | no | idempotent | resume: recreate the account from the sealed plan, re-hashing the re-transported user password into the shadow entry (no secret or hash is in the journal; a fresh salt is drawn, so the entry differs from the interrupted run's) |
| `displaymanager` | no | idempotent | resume: rewrite generated config from the sealed plan |
| `grub` | yes | idempotent | resume: re-running converges to the sealed bootloader state |
| `persistence` | yes | idempotent | resume: re-running converges to the sealed persistence config |
| `umount` | no | transient | resume: unmount what the recovery flow mounted and verify nothing is left mounted |
| anything else | unknown | unknown | manual intervention |

`crabby-installer --journal-status PATH` is the read-only
window onto this: it loads a journal (refusing exactly as
above, exit 1, file untouched), prints the recorded
digest, device, serial (or `unprobed`), mode, journal and
per-job phases and any failure code, then prints the
classifier's verdict. It does not re-probe the target, so
when the journal sealed a serial it classifies against
that recorded value and says so (`identity: not re-probed
(journal values trusted for classification)`) — the
printed verdict is about recorded progress, not proof
that the same disk is still attached. Exit 0 means the
journal was read, whatever the verdict; the mode writes
and resumes nothing.

### Resume execution (sandbox form)

`execute_sandbox_resume` (helper `--execute-sandbox <image>
--target-root <dir> --journal <path> --resume`; `--resume`
is a strict rc2 usage error without `--execute-sandbox` and
`--journal`, given twice, or with `--validate`/`--execute`)
is the only resume path, and it is sandbox-only: it runs
against the file-backed image and target-root directory,
never a real device, and `--execute` stays gate-refused.
The presented sealed manifest is re-validated as usual
before dispatch; the journal is not a standing approval.

Resume is allowed only on a `Resume { from_job }` verdict,
and only when the journal is identity-bound to the
presented run: the sealed manifest digest, the target
device and sealed serial, and the recorded job sequence
(module and destructive flag, in plan order) must all match
the presented manifest. Anything else refuses before any
write, with the journal left untouched:

- no journal at the path: `journal-missing`;
- a journal that cannot be loaded exactly (corrupt,
  truncated, symlinked or non-regular, as above):
  `journal-unreadable`, never repaired by guessing;
- digest, device/serial or job-sequence mismatch:
  `journal-identity-mismatch` — a different plan or a
  swapped target does not inherit the interrupted run;
- a `NotStarted`, `Completed` or `ManualIntervention`
  verdict (including a started/failed destructive-class or
  unknown job, per the never-guess rule above):
  `journal-not-resumable`. A not-started install is planned
  and approved afresh, a completed one has nothing to
  resume, and a manual-intervention state is a human's
  decision, not the helper's.

On an allowed resume, jobs recorded `Done` are skipped,
never re-run — destructive ones included, so when
`partition` is already done the GPT is not rewritten — and
execution continues from the first job not `Done`,
re-running a started/failed job only where the idempotency
table above proves that safe. The partially written target
tree (and image) left by the interrupted run is accepted
only under `--resume`; a fresh journaled run still refuses
a pre-existing journal, and resume never silently degrades
into a fresh run. The journal transitions back to running
on resume and is then saved atomically at every job
start/done/failure exactly as in a fresh journaled run,
marked `Completed` at the end or recording the failed job
and its failure code if the resumed run fails; a journal
save failure mid-resume fails the run rather than
continuing unjournaled. The helper emits a `journal` event
carrying `resume=true` so a resumed run is distinguishable
in the event stream from a fresh one.

Honest limits: the helper does not yet write this journal
during a real run, and resume does not run against a real
disk — destructive execution is still gate-refused, so
today the journal, classifier, status CLI and sandbox
resume are fixture-proven only. Placement is settled as
canonical state (`journal_placement`, above): not on the
target disk being partitioned, findable by both helper
and wizard without an operator naming it. The remaining
honest limit is persistence: on a live session
`/var/lib/crabby-installer` may be tmpfs, so the journal
survives a crash of the installer but not necessarily a
reboot or power loss without live persistence — that is
reported (`persistence_warning`), never claimed away,
and how the earliest phases are recorded before the
state directory is writable on real media is gate 3/5
proof work.
Power-loss proof — especially mid-destructive-job
classifying as manual intervention on QEMU (gate 3) and
real hardware (gate 5) — is owed, and until then no
interrupted install should be resumed on this evidence.

### Power-loss harness (gate 3 groundwork)

`packaging/distro/qemu-powerloss-test.sh` is the harness
shape for the owed gate-3 proof: boot the ISO with a blank
virtual disk, let the installer execute and journal as it
goes, cut power mid-install (SIGKILL to the whole QEMU
process group, no guest shutdown, journal left exactly as
last synced), then reboot and require the recovery surface
to classify the journal the power loss left behind. The
scenario matrix is the journal state at the moment of the
cut, and the expected `--journal-status` verdict for each:

| Scenario | Journal state | Expected verdict |
| --- | --- | --- |
| `resume` | `partition` done, `mount` started | `verdict: resume: continue the install from job …` |
| `manual-destructive` | `partition` started | `verdict: manual intervention required: destructive-job-interrupted: …` |
| `not-started` | phase `Validated`, nothing dispatched | `verdict: not started: …` |
| `completed` | phase `Completed`, every job done | `verdict: completed: …` |
| `corrupt` | truncated/garbage journal | load refuses, exit 1, no verdict line |

A swapped disk is deliberately not a harness scenario:
identity refusal stays with the recovery re-probe above
(`IdentityMismatch` when the re-probed serial or presented
digest differs from the sealed one), and
`--journal-status` does not re-probe, so no fixture here
can stand in for it.

Three modes, in the install harness's shape. `--dry-run
[work-dir] [scenario]` (default `resume`) writes the
scenario journal fixture and a manifest recording the
expected verdict, exit code and recovery marker, and
prints the install boot, power-loss kill and recovery
boot steps that would run, ending in `DRY-RUN OK`; it
refuses to overwrite an existing journal and refuses a
symlinked work dir. `--fixture-classify [work-dir]`
writes all five scenario journals and asserts the
`--journal-status` verdicts and exit codes against them,
ending in `FIXTURE-CLASSIFY OK`; it requires
`CRABBY_INSTALLER_BIN` to name an executable regular file
(symlinks refused) and exits 2 without one, never a fake
green. The distro validator runs that mode against a stub
installer, which proves the harness plumbing against the
classifier contract only; proving the classifier itself
takes the same mode with the real `crabby-installer`
binary. Real mode, `<iso> [log-dir] [scenario]`, refuses
with exit 1 on a missing ISO or missing qemu/xorriso, and
without `CRABBY_POWERLOSS_HARNESS_ACK=execute-real-owed`
exits 2: `execute_real` and guest journal writing do not
exist yet, so the run could only time out, and a timeout
is not evidence. With the ack it boots, cuts power and
asserts the recovery marker, expected red until the guest
work lands. Strict args and env (`QEMU_TIMEOUT_SECS`,
`QEMU_MEMORY_MB`, `KEEP_WORK`) refuse with exit 2, as in
the install harness.

Honest limits: nothing here has cut power to anything.
`execute_real`, the guest writing the journal during a
real install, the recovery boot surface and its markers,
and a green QEMU power-loss run are all still owed, and
the harness does not settle journal placement or
persistence across a reboot (the live-session tmpfs
caveat above). Dry-run and fixture-classify prove
fixture/plumbing and the classifier contract only; until
the green run exists, no interrupted install should be
resumed on this evidence.

## Security review (2026-12-18, glint)

Internal review of the validation core (`helper.rs`), sandbox
executor (`helper_exec.rs`), GUI client (`helper_client.rs`)
and wizard bridge (`wizard_run.rs` + call sites), against an
unprivileged local attacker controlling the manifest, request,
socket peer and planted filesystem objects. Findings were
fixed with regression tests in the same change; execution
remains gate-refused. Headline classes closed:

- **Manifest field injection:** username/hostname/timezone/
  locale/keyboard/bootloader/disk-device/mount/fs/role are
  allowlist-validated helper-side and again in the sandbox
  executor; partition devices must be partition nodes of the
  bound disk; geometry reserves GPT head/tail; generated
  files refuse special-bit/world-writable modes, bare-path
  duplicates, `.ssh`/sudoers paths (except the generated
  `etc/sudoers.d/<user>` 0440 admin drop-in), and symlink
  entries other than `etc/localtime`.
- **Sandbox escape:** symlinked parent components refuse on
  every target write, file-entry conflicts preflight before
  any write, GPT is written last (tree failure leaves the
  image untouched), image opens `O_NOFOLLOW` with fstat
  size/regular recheck, checked geometry arithmetic, and
  the GPT unique GUID now matches the fstab/GRUB PARTUUID.
- **Audit/event integrity:** audit log requires an absolute
  path, opens non-blocking/no-follow, and fstat-verifies a
  regular, single-link, owner-only file before appending
  (planted FIFO refuses instead of hanging); every audit and
  event field is sanitised against line forging; refusal
  collection and manifest cardinalities are capped.
- **Client/bridge:** secret pipes are `pipe2(O_CLOEXEC)`
  with single-owner fds (double-close fixed), one per
  secret, staged in the child so fd 3/4 assignment cannot
  clobber the other pipe; pkexec and helper
  paths are absolute and, under polkit, canonicalised and
  verified root-owned/non-writable against the policy path;
  the socket peer is credential-checked before the request
  is sent; verdicts are bound to mode, exit code, and the
  validated digest/target echo; one total deadline with
  drained stderr; post-dispatch failures render as outcome
  unknown, never "nothing was written"; the approved digest
  is the one shown on Summary, not re-derived at dispatch.

Residual, recorded honestly: per-component `openat2`-style
fd-relative traversal is not available in pure std, so a
narrow check-then-open window remains inside a target tree
that starts verified-empty; serial/WWN binding is now
implemented (sealed `disk_serial` checked against the
helper's re-probe, with the `target-serial-unbound` refusal
above), so the disk-identity residual narrows to devices
that expose neither a serial nor a WWN — for those, identity
is still path+model+size+removable and a same-model swap is
only mitigated by re-probing, not eliminated — plus the
real-disk proof still owed at gate 5 (fixture evidence only
so far); secret zeroing is best-effort (no mlock/zeroize
crate); and none of this substitutes for the real polkit
daemon run, gate 3, or gate 5.

Sandbox execution writes the journal: `execute_sandbox_journaled`
(helper `--execute-sandbox <image> --target-root <dir>
--journal <path>`) creates it validated/dispatched after
preflight passes and before any write — a preflight refusal
leaves no journal — then saves it atomically at every job
start/done/failure (partition is journaled in plan order
even though its GPT write runs last) and marks it
`Completed` at the end. A pre-existing journal is never
overwritten or deleted: its presence refuses with the
classifier's verdict for the presented manifest, and an
unreadable one refuses untouched. A journal save failure
mid-run fails the run rather than continuing unjournaled.
Resume execution is likewise sandbox-only:
`execute_sandbox_resume` (helper `--journal <path>
--resume`) continues an interrupted journaled sandbox run
only on a `Resume` verdict identity-bound to the presented
manifest (digest, device/serial, job sequence), skipping
`Done` jobs — GPT included when `partition` is done — and
accepting the partial target tree only under `--resume`;
missing, unreadable, identity-mismatched, not-started,
completed and manual-intervention journals refuse with the
journal untouched (see "Resume execution (sandbox form)"
above). This is the sandbox (file-backed image) form only;
where the journal lives during a real install (target vs
live medium), resume after interruption on QEMU and real
hardware, and power-loss proof remain gates 3/5 work, and
real execution stays refused.
