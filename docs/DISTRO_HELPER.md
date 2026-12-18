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
locked user account (no secret travels in the protocol),
display-manager, GRUB and persistence config. It never opens
a block device, refuses symlinked/non-regular images,
non-empty target roots and LUKS manifests (no cryptsetup path;
never an unencrypted root dressed as encrypted), creates no
filesystem inside partitions and unpacks no packages
(generated files materialise empty at their sealed mode
unless a config job writes real content). Peer-credential
(`SO_PEERCRED`) checks and secret-fd plumbing are
implemented: socket peers must match `--allow-uid` (or
`PKEXEC_UID` under polkit) exactly, checked before the
request is read and recorded in the audit log; a LUKS
passphrase arrives only on an inherited `--secret-fd`, is
held in a redacted in-memory wrapper, and execution refuses
without it (`secret-missing`) or with one the plan does not
need (`secret-unexpected`). The GUI-side invocation client
exists (`helper_client.rs`, `crabby-installer
--invoke-helper validate|execute`): it preflights the sealed
manifest locally so a plan that cannot pass never triggers a
polkit prompt, launches the helper under `pkexec` with a
one-shot socket in a private 0700 directory, sends the
request envelope, passes any LUKS secret only on the
inherited pipe fd, and parses the event stream strictly
into a verdict. Gates 3 (QEMU install test) and 5 (real
hardware) remain unmet; the real execution backend and
security review are owed before any destructive job can
run.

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
- **Helper (privileged, does not exist yet):** a small,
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
  approved_digest }` plus secrets on a separate inherited fd
  (user password, LUKS passphrase) — secrets never travel in
  the manifest, argv, environment, or the audit log, matching
  the existing "password never in plan text" rule.
- Response: a stream of structured progress events
  (`job_started`, `job_progress`, `job_done`, `refused`,
  `failed`, `finished`) with stable machine-readable codes,
  mirroring the `Refusal { code, message }` shape already used
  by preflight. The GUI renders; it cannot steer. Cancellation
  is a single `cancel` message honoured only between jobs
  (never mid-format), and a cancelled/failed run leaves the
  audit log saying exactly how far it got.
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
  step consuming `WizardRun` is still owed.
- Peer-credential checking on the socket is implemented
  (SO_PEERCRED via direct `getsockopt`, exact-match
  `--allow-uid`/`PKEXEC_UID` policy checked before the
  request is read, peer recorded in the audit log;
  platforms without SO_PEERCRED fail closed), on top of the
  0600 socket in a private directory plus polkit.
- The polkit action is shipped in the live image but has
  never been exercised against a real polkit daemon.
- Secure Boot, dual-boot shrink safety, LUKS recovery, and
  interrupted-install recovery are out of scope here and
  remain gates 4–5 work.
- Nothing here is a hardware claim: probing verdicts are
  fixture- and VM-proven only until gate 5.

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
- **Client/bridge:** secret pipe is `pipe2(O_CLOEXEC)` with
  single-owner fds (double-close fixed); pkexec and helper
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
