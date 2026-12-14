# Community — CrabbyFiles

**One file explorer. Every OS.**

CrabbyFiles is pre-release and built in the open. This page is the single
directory of official channels, so you can tell the real accounts from
anyone else using the name. If an account is not listed here (or on
[crabbyfiles.com](https://crabbyfiles.com)), it is not us.

## Platform directory

| Platform | Handle | URL | Purpose |
|---|---|---|---|
| Website | crabbyfiles.com | https://crabbyfiles.com | Downloads, overview, changelog links |
| GitHub | crabbyfiles/crabbyfiles | https://github.com/crabbyfiles/crabbyfiles | Source, releases, bug reports, feature requests |
| Discord | CrabbyFiles server | https://discord.gg/wnRcmRS4hj | Chat, support, feature discussion, announcements |
| X | @CrabbyFiles | https://x.com/CrabbyFiles | Daily build updates, demos, release notes |
| Reddit | u/crabbyfiles | https://www.reddit.com/user/crabbyfiles | Community posts, launch threads, feedback |
| YouTube | @CrabbyFiles | https://www.youtube.com/@CrabbyFiles | Demo videos, walkthroughs, release tours |
| Bluesky | @crabbyfiles.com | https://bsky.app/profile/crabbyfiles.com | Build updates, mirrored announcements |
| Mastodon | @crabbyfiles@mastodon.social | https://mastodon.social/@crabbyfiles | Build updates, open-source community |
| Instagram | @crabbyfiles | https://www.instagram.com/crabbyfiles | Short demos, screenshots, visual updates |
| Product Hunt | @crabbyfiles | https://www.producthunt.com/@crabbyfiles | Launch listing and maker updates |
| Hacker News | crabbyfiles | https://news.ycombinator.com/user?id=crabbyfiles | Show HN and technical discussion |
| Email | hello@crabbyfiles.com | mailto:hello@crabbyfiles.com | Press, partnerships, anything not suited to a public thread |

## Support channels

Pick the channel that matches the problem — it gets you a faster answer
and keeps the answer findable for the next person.

- **Bugs and feature requests:** [GitHub Issues](https://github.com/crabbyfiles/crabbyfiles/issues).
  Include your OS and version, the CrabbyFiles version, steps to
  reproduce, and what you expected. Crash logs live in the data
  directory under `crashes/` — attach them if you are comfortable doing
  so, after checking they contain nothing private.
- **Questions, setup help, and "is this a bug?":** Discord
  [`#support`](https://discord.gg/wnRcmRS4hj). Feature ideas can start
  in `#feature-requests`; anything that turns into real work gets moved
  to a GitHub issue so it is tracked.
- **Announcements:** Discord `#announcements`, X, and GitHub Releases
  carry the same release news. Watch the repo or join Discord if you
  only want release pings.
- **Email:** [hello@crabbyfiles.com](mailto:hello@crabbyfiles.com) for
  press, partnerships, and private matters. For security issues, email
  first and do not attach private files — describe the input class and
  we will arrange a safe reproduction (see [`SECURITY.md`](../SECURITY.md)).

Please do not report the same issue in several places at once. One
thread, linked from the others, is easier to follow and to fix.

## Contributing

- Read [`CONTRIBUTING.md`](../CONTRIBUTING.md) first: pure Rust,
  own engine, audited pure-Rust crates only by justified exception
  (ADR 0002), spec-first, honest limits, and parser-hardening
  rules.
- Product spec: [`docs/spec/BLUEPRINT.md`](spec/BLUEPRINT.md) and
  [`docs/spec/FEATURES.md`](spec/FEATURES.md). Current status:
  [`docs/TRACKER.md`](TRACKER.md). Measured numbers and caveats:
  [`docs/PERFORMANCE.md`](PERFORMANCE.md).
- Especially valuable right now: testing on a real Mac, a real Wayland
  compositor, and nearby sharing over a real LAN — those paths are
  built and type-checked but not yet proven on hardware. Reports with
  OS/version and screenshots are gold.
- Translations are not native-reviewed yet; corrections from native
  speakers of the shipped languages are very welcome.
- By contributing, you agree your contributions are licensed under the
  MIT terms in [`LICENSE`](../LICENSE).

## Community expectations

Be direct and be kind. Criticism of the software — including "this is
slower/buggier than Explorer here, and here is the evidence" — is
welcome and useful. Personal attacks, spam, and fake engagement are
not. We disclose "we built this" wherever we post, and we expect the
same honesty from anyone promoting forks or builds.
