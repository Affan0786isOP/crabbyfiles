# Crabby Store

The Crabby suite catalog and updater — signed manifests and
verified install staging. Tier 2 standalone app; manifest:
`apps/store/app.toml` (schema: `docs/APP_MANIFEST.md`), crate:
`crates/crabby-store`, binary/package id: `crabby-store`.

## What it does

- Catalog of the 19 core suite apps plus Shell and Widgets:
  category filter, multi-token search, scrolling grid/list,
  per-app detail with an install-plan panel (steps, blockers,
  disk-space preflight).
- Updates only from an Ed25519-signed manifest verified against
  a host-pinned key on the expected channel, with anti-rollback,
  publisher expiry, staged-rollout waves, pin/skip/hold policy,
  signed security floors and version revocation/yank.
- Artifacts must match the signed size and SHA-256 before
  staging; staging never executes an installer. Library
  integrity audit with two-step reclaim of superseded/orphan
  artifacts.
- Chrome localized en/es/fr/de (`--locale`, `CRABBY_LOCALE`,
  `LC_ALL`/`LANG`); catalog content and engine status text stay
  English for now.
- Agent verbs (`store.catalog`, `store.search`,
  `store.install_plan`, `store.installed`,
  `store.update_offers`, `store.revoked_installed`,
  `store.load_manifest`, `store.install`, `store.uninstall`):
  reads and the plan-only preview need no confirmation;
  manifest load/install/uninstall are confirmation-gated, and
  install refuses without a verified manifest under a
  host-pinned key.

## Honest limits

- No production signing key or remote catalog/update server
  yet: the shipped app pins no key, GUI downloads are labeled
  simulated, and real installs are refused until a verified
  manifest is configured. Verification is proven locally with
  test keys only.
- Suite catalog only — not a general third-party app store.
- Not yet released as a standalone download; real
  Windows/macOS/Linux install/update/rollback and screen-reader
  proof are owed (see `docs/TESTING_BACKLOG.md`, Store section).
- No file associations are claimed; signed manifests load only
  via explicit CLI flags with a pinned key.

Generated listing/website data lives in `apps/store/generated/`
and is regenerated with
`python3 tools/app-manifest/app_manifest.py generate store` —
never hand-edited.
