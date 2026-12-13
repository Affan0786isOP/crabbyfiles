# Privacy

Short version: **Unify Explorer has no telemetry.** No analytics,
no crash reporting service, no usage statistics, no advertising
IDs, no "anonymous" phone-home of any kind. There is no server of
ours for it to talk to.

## What stays on your machine

- Settings, search index (including indexed text content of small
  text files), tags/ratings/collections, session snapshot, trusted
  nearby devices, saved network connections (never passwords),
  staged updates, and crash logs all live in the per-user config /
  data directories — or beside the executable in portable mode.
- Crash logs (`<data>/crashes/crash-<unix>.log`) contain the app
  version, OS/architecture, the panic message and location, the
  thread name, command-line arguments, and a backtrace. They are
  written locally so *you* can attach one to a bug report if you
  choose. Nothing reads or sends them automatically.

## When the network is used

Only when you start it:

- **Nearby sharing** — discovery announcements on your local
  network while the receiver is on and visibility allows it;
  transfers are end-to-end encrypted between your devices.
- **Network locations** — connecting to an SMB/WebDAV/FTP/HTTP
  server you typed in. Passwords are held in memory for the
  session only and are never written to disk.
- **Update checks** — only if you press "Check for updates" or
  enable check-on-startup *and* an update server is configured.
  No server is configured in pre-release builds, and the check is
  a plain HTTPS GET of a signed manifest: no identifiers, no
  version telemetry beyond what any HTTPS request reveals to that
  server (your IP address and the request itself). See
  `docs/UPDATES.md`.

Opening a file or folder never triggers a network request. The
search index is built locally. Git badges run your local `git`.

## If this ever changes

Any future feature that sends data anywhere must be opt-in,
documented here first, and off by default. That is a design rule,
not a marketing line: it is why update checks default to off and
crash logs have no upload path in the code at all.
