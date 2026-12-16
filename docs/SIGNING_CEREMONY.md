# Signing ceremony runbook

How the first CrabbyFiles Ed25519 signing key is created, backed
up, used, rotated, and — if it ever leaks — retired. This is the
human procedure behind the mechanism in `docs/UPDATES.md` and the
key inventory in `docs/SIGNING.md`.

**Status: not yet performed.** No production seed exists,
`UPDATE_PUBLIC_KEY` and `STORE_PUBLIC_KEY` are still `None`, and
nothing in this document authorizes spending money. Authenticode
and Apple Developer ID are separate ceremonies with separate
owners; see `docs/SIGNING.md`.

## Decisions to record before touching a keyboard

Write the answers into the release notes / commit that pins the
key. Changing any of them later is a rotation, not an edit.

1. **One seed or two?** Core self-update
   (`crates/core/src/update.rs`) and the store manifest
   (`crates/crabby-store/src/remote.rs`) can share a seed or use
   separate ones. Separate limits blast radius (a store-key leak
   cannot forge a CrabbyFiles self-update); shared is one backup
   to protect. Recommendation: **separate seeds**, generated in
   the same ceremony, stored in separate envelopes/files.
2. **Who are the custodians?** At minimum the person generating
   (operator) and one witness who reads back the fingerprint.
   Solo is acceptable for a hobby-scale project, but then say so
   in the record instead of pretending there were two people.
3. **Where do backups live?** Two offline locations that do not
   share a failure mode (e.g. encrypted USB in a drawer + printed
   hex in a sealed envelope elsewhere). Never a server, never
   cloud storage, never the repo, never chat, never CI secrets
   for the *seed* — CI only ever sees signed manifests.
4. **Where will manifests/artifacts be hosted?** HTTPS only.
   The URL is pinned next to the key; a URL alone is never
   trusted, and the key alone has nothing to fetch.

## Rehearsal (do this first, with a throwaway key)

The whole flow is exercisable today with a test key so the real
ceremony is boring:

```sh
# In a scratch directory, NOT the repo:
crabby-store --generate-signing-key ./rehearsal-seed.hex
#   prints: public key + key fingerprint
crabby-store --write-test-manifest ./test-manifest.txt
crabby-store --check-manifest ./test-manifest.txt --pubkey <test pubkey>
# Sign an unsigned manifest and verify what users will verify:
crabby-store --sign-manifest manifest-unsigned.txt \
  --seed-file ./rehearsal-seed.hex --out manifest.txt
crabby-store --check-manifest manifest.txt --pubkey <rehearsal pubkey>
crabby-store --key-fingerprint --pubkey <rehearsal pubkey>
# Delta tooling rehearsal:
crabby-store --make-delta old-artifact new-artifact --out update.crabdlt \
  --app-id com.crabbyfiles.files --from-version 0.1.3 \
  --delta-url https://<host>/update.crabdlt
#   prints the exact `delta:` manifest line to paste
crabby-store --apply-delta old-artifact update.crabdlt --out rebuilt
# Then delete the rehearsal seed. It must never sign a real release.
```

If any step surprises you, fix the tooling/docs now — that is
what the rehearsal is for.

## The ceremony

Environment: a machine you trust, ideally offline (airplane mode
at minimum), no screen sharing, no recording, terminal scrollback
treated as sensitive until cleared. The seed is 32 random bytes
from the OS RNG; the tool refuses to overwrite an existing file
and creates it mode `0600` on Unix.

1. **Generate** (once per seed):
   ```sh
   crabby-store --generate-signing-key ~/crabby-store-signing-seed.hex
   crabby-store --generate-signing-key ~/crabby-update-signing-seed.hex
   ```
   Each prints the public key and its **fingerprint**
   (SHA-256 of the public key, grouped in fours for read-back).
2. **Read back.** The witness independently runs
   `crabby-store --key-fingerprint --pubkey <printed pubkey>` on
   a second machine (or recomputes from the pinned constant
   after step 4) and confirms the fingerprint matches what the
   operator recorded. A mismatch means stop: someone transcribed
   the wrong key, and pinning it would brick updates.
3. **Back up before anything else.** Copy each seed file to both
   backup locations, verify each copy by deriving its public key
   (`--pubkey-from-seed-file`) and comparing fingerprints, then
   decide whether the working copy is deleted or kept in the
   encrypted offline store. Unverified backups are not backups.
4. **Pin only the public halves.** Paste the store public key
   into `STORE_PUBLIC_KEY` (`crates/crabby-store/src/remote.rs`),
   the update key into `UPDATE_PUBLIC_KEY`
   (`crates/core/src/update.rs`), and the manifest URLs beside
   them, in one commit whose message records: date, custodians,
   one-vs-two-seeds decision, fingerprints (public, safe to
   publish), and backup locations *by description only*
   ("encrypted USB, home safe" — not anything that helps a thief).
   The seed itself never appears in the commit, the diff, or CI.
5. **First signed manifest.** Build the unsigned manifest
   (channel, `generated-at` in UTC, one `app:` line per artifact
   with real size + SHA-256 + HTTPS URL, optional `delta:` lines
   from `--make-delta`), sign it offline, publish manifest +
   artifacts over HTTPS, then verify from a *different* machine
   exactly as a user would:
   ```sh
   crabby-store --check-remote https://<host>/manifest.txt \
     --pubkey <pinned pubkey> --cache-dir ./cache
   crabby-store --download com.crabbyfiles.files \
     --manifest-url https://<host>/manifest.txt --pubkey <pinned pubkey> \
     --stage-dir ./stage --install-dir ./install
   ```
6. **Announce honestly.** Release notes say builds are signed
   *for update/store manifests* and still unsigned for
   Authenticode/Gatekeeper until those exist. Do not let
   "signed" blur across the three kinds in `docs/SIGNING.md`.

## Signing a release (steady state)

1. Build artifacts; record size + SHA-256 for each.
2. For each app with a previous release, `--make-delta` from the
   previous artifact; include the printed `delta:` line only
   when the tool reports the delta worthwhile (< 90% of full).
3. Assemble the unsigned manifest with a fresh `generated-at`
   (clients refuse manifests older than the last one they
   accepted — anti-rollback — so never reuse or backdate).
4. Sign offline with `--sign-manifest`; verify with
   `--check-manifest` against the pinned public key.
5. Publish artifacts first, manifest last (a manifest pointing
   at missing artifacts fails downloads; artifacts without a
   manifest are inert).
6. Verify remotely (`--check-remote`) before announcing.

## Rotation (planned)

There is no in-band rotation, by design: a manifest cannot
introduce its own successor key, or a leaked key could rotate
users onto an attacker's key.

1. Run a new ceremony for the successor seed.
2. Ship a release **signed by the old key** whose binary pins
   the **new** public key.
3. After that release is the floor (no supported install still
   pins only the old key), sign manifests with the new seed and
   retire the old one (keep the backup; mark it retired with the
   date, in case a straggler install needs a final old-key
   manifest).

## Compromise (unplanned)

Assume anyone holding the seed can sign manifests every installed
copy trusts. There is no revocation channel — that is the cost of
the offline design, and why the seed never touches a server.

1. Stop signing with the leaked seed immediately; do not publish
   a "revocation manifest" signed by it (the attacker can too).
2. Generate a successor seed (new ceremony), pin it in a new
   release, and distribute that release through channels that do
   not depend on the leaked key: the website over HTTPS,
   GitHub releases, package managers — with the new fingerprint
   published in at least two places.
3. Tell users plainly: which key leaked, what it could sign
   (store/update manifests — not Authenticode/Apple identity),
   and that updating through the in-app updater is unsafe until
   they install the successor release from the website.
4. Rotate anything else the seed touched (it should have touched
   nothing else; if it shared a backup medium with other
   secrets, rotate those too).

## Checklist (copy into the ceremony record)

- [ ] Decisions recorded: one/two seeds, custodians, backup
      locations (by description), hosting URL
- [ ] Rehearsal completed with a throwaway key; seed deleted
- [ ] Seed(s) generated offline; fingerprint read back by witness
- [ ] Both backups written and verified by fingerprint
- [ ] Public key(s) + URL pinned in one commit; seed absent
- [ ] First manifest signed, published artifacts-first, verified
      remotely from a second machine
- [ ] Release notes distinguish manifest signing from
      Authenticode/Gatekeeper state
