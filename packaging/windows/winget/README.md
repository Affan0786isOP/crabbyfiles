# winget manifest plan (not yet submitted)

No winget manifest exists yet, deliberately: a manifest needs a
real, stable `InstallerUrl` and its SHA-256, and no
`crabbyfiles-<version>-setup.exe` has been published as a GitHub
release asset yet (releases so far ship portable zips). Do not
submit a manifest with a placeholder hash or a zip URL dressed
up as an installer.

## Blockers, in order

1. Compile `../crabbyfiles.iss` with ISCC on Windows/CI (never
   compiled yet; it now also needs every suite exe present, see
   the build list in its header) and smoke-test
   install/upgrade/uninstall, including Full/Compact/Custom
   component selection, deselect-on-upgrade cleanup, and the
   silent `/TYPE` + `/COMPONENTS` switches in
   `../installer-notes.md`.
2. Publish `crabbyfiles-<version>-setup.exe` on the GitHub
   release with its line in `SHA256SUMS.txt`. That URL + hash
   are the manifest's `InstallerUrl` / `InstallerSha256`.
3. Signing: winget does not require Authenticode signing, but an
   unsigned installer still triggers SmartScreen. Preferred
   order is sign first (Azure Trusted Signing / SignPath /
   OV-EV cert — Roshan's spend decision, see
   `../installer-notes.md`), then submit; submitting unsigned is
   possible but a worse first impression.
4. Submit the three-file manifest (version / installer / locale,
   schema 1.6+) as a PR to `microsoft/winget-pkgs` under
   `manifests/r/RoshanKumarSingh/CrabbyFiles/<version>/`, or use
   `wingetcreate new <installer-url>`.

## Manifest values to use

- `PackageIdentifier: RoshanKumarSingh.CrabbyFiles`
- `PackageName: CrabbyFiles`, `Publisher: Roshan Kumar Singh`
- `PackageVersion`: must equal `AppVersion` in
  `../crabbyfiles.iss` and `crates/app/Cargo.toml` (0.1.3 now)
- `InstallerType: inno`, `Scope: user` (per-user default;
  `InstallModes: [interactive, silent, silentWithProgress]`)
- `Architecture: x64`
- Silent switches are Inno's defaults, which winget already
  knows for `InstallerType: inno`
  (`/VERYSILENT /SUPPRESSMSGBOXES /NORESTART`); no
  `InstallerSwitches` override needed. The app is not launched
  after a silent install (`skipifsilent` in the `.iss`), and
  uninstall runs `--unregister-shell` to clean shell
  registration (see `../installer-notes.md`).
- `AppsAndFeaturesEntries` / product code: Inno registers under
  the `AppId` GUID in `../crabbyfiles.iss`
  (`{8F3A2C41-6D5E-4B7A-9C1D-2E4F6A8B0C12}_is1`); let
  `wingetcreate` / validation confirm the exact
  `ProductCode` from a real install rather than guessing.
- `License: MIT`, `PackageUrl: https://crabbyfiles.com`,
  `PublisherSupportUrl:
  https://github.com/crabbyfiles/crabbyfiles/issues`
- Description must not claim zero-dependency: pure Rust, own UI
  engine, audited pure-Rust crypto crates (ADR 0002).

Per release after the first: publish the new setup.exe, then
`wingetcreate update RoshanKumarSingh.CrabbyFiles -v <version>
-u <installer-url>` and submit the PR.

## Generating the manifest (real asset only)

Once a real `crabbyfiles-<version>-setup.exe` is published, generate
the three files from that exact asset (hash computed locally,
cross-checked against `SHA256SUMS.txt` and the repo version;
refuses placeholder/mismatched inputs):

```sh
tools/signing/generate-winget-manifest.py \
  --version <version> \
  --installer-file dist/crabbyfiles-<version>-setup.exe \
  --installer-url https://github.com/crabbyfiles/crabbyfiles/releases/download/v<version>/crabbyfiles-<version>-setup.exe \
  --sha256sums dist/SHA256SUMS.txt --repo-root . --out /tmp/winget-out
```

Signing status and blockers: `docs/SIGNING.md`.
## Suite installer: draft update needs

The installer is now a suite installer (CrabbyFiles core fixed +
selectable suite apps/tools, Crabby Shell opt-in only; catalog in
`../../suite-apps.tsv`). No manifest values change identity:
same `PackageIdentifier`, `AppId`/product code, per-user scope
and output filename, so a future manifest still describes an
in-place upgrade of the same package. What a draft manifest
must get right once a real `setup.exe` exists — do not fill any
of this in with invented values before then:

- `InstallerUrl` / `InstallerSha256`: only from the published
  GitHub release asset and its `SHA256SUMS.txt` line. There is
  still no published `setup.exe`, so there is still no URL or
  hash to write down; any draft carrying one is fabricated.
- Default silent behavior is now the **Full** type (core + 14
  suite apps + 10 tools = 24 extra exes; the 9-exe shell layer
  stays opt-in via `/COMPONENTS=...,shell` and is never in a
  silent default). Decide before submitting
  whether the winget package should keep that default or pin
  core-only via `InstallerSwitches.Custom: /TYPE=compact`, and
  say which in the locale description either way — winget users
  must not silently receive those 24 extra apps unexpectedly,
  nor silently miss suite apps the description promised.
  (Documenting the `/COMPONENTS="core,apps,apps\terminal,..."`
  form for `winget install --custom` is the middle path.)
- Locale `Description` / `ShortDescription` must describe the
  suite selection honestly (core always; apps/tools selectable;
  shell layer opt-in, not a shell replacement) and must not
  claim zero-dependency (see above) or signing (still unsigned;
  SmartScreen warning stands until Roshan approves signing
  spend).
- `AppsAndFeaturesEntries`: still the single CrabbyFiles entry
  (one uninstaller for the whole selection); confirm
  `ProductCode` and `DisplayVersion` from a real Full and a
  real Compact install, since both must upgrade/uninstall
  cleanly under winget.
- Per release: re-run the Full/Compact/Custom silent smoke
  tests before `wingetcreate update`, because a component-list
  change (new suite app in `suite-apps.tsv`) changes what a
  silent winget upgrade installs.
