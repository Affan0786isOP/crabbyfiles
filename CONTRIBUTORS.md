# Contributors

CrabbyFiles is built in the open. This page credits everyone who
helps — code, testing on real hardware, bug reports, translation,
docs, and ecosystem feedback. Roles are stated honestly: claiming
an issue, testing, or giving feedback is credited as exactly that,
not as merged code.

The avatar row in the [README](README.md#contributors) uses
GitHub profile avatars directly and is updated when a
contributor's first PR is merged (the previous contrib.rocks grid
lagged GitHub's contributor list by days). The full, always-current
list is GitHub's own
[contributors graph](https://github.com/crabbyfiles/crabbyfiles/graphs/contributors). People whose help is not
a commit — testers, reporters, reviewers — are credited here.

## Core

| Who | Role |
| --- | --- |
| [Roshan Kumar Singh](https://github.com/roshan1595) | Creator and maintainer. Product direction, scope and launch decisions, real-hardware testing (notably Windows). |
| [crabbyfiles](https://github.com/crabbyfiles) | Project account. Most commits land here: Muse (Meta's AI agent) writes most code, docs, website, and outreach under Roshan's direction — see the AI disclosure in the README. |

## Community contributors

| Who | Contribution | Status |
| --- | --- | --- |
| [Rutonzu](https://github.com/Rutonzu) | Verified the keyboard shortcuts table in the user guide against the key handlers (`Ctrl+Shift+V`, `F6` vs `Tab`, `Esc`) for [issue #6](https://github.com/crabbyfiles/crabbyfiles/issues/6). First community contributor — claimed the issue and landed the first external PR. | **Merged** in [PR #8](https://github.com/crabbyfiles/crabbyfiles/pull/8) (2026-12-15) |
| [u/zelenin](https://www.reddit.com/user/zelenin) | First real-user bug report: Arch Linux blank-text screenshot ([issue #1](https://github.com/crabbyfiles/crabbyfiles/issues/1)), then confirmed the v0.1.3 fix on Arch. Credited in the changelog. | Tester / reporter |

## Ecosystem feedback and collaboration

These projects and people have not contributed code to CrabbyFiles;
they are credited for substantive feedback and collaboration that
improved it.

| Who | Contribution |
| --- | --- |
| [Rivetsoft](https://github.com/rivetsoft) (maintainer [ulinaaron](https://github.com/ulinaaron)) | Mastodon feedback on the glass backdrop cache that shaped the region-sized downsampled snapshot work; reviewed our collaboration PR [rivetsoft/apps#521](https://github.com/rivetsoft/apps/pull/521). |
| [Glassloom](https://github.com/cloakyard/glassloom) (maintainer [sumitsahoo](https://github.com/sumitsahoo)) | Detailed glass-rendering discussion in [glassloom#7](https://github.com/cloakyard/glassloom/issues/7) — backdrop copies, blur LOD, refraction — that informed our CPU glass optimization. |
| [Glacex](https://github.com/artemtsitronov/glacex) | Peer discussion on text shaping, IME, and accessibility in [glacex#47](https://github.com/artemtsitronov/glacex/issues/47). |
| Tris Oaten ([No Boilerplate](https://www.youtube.com/@NoBoilerplate)) | Flagged the missing AI disclosure in our outreach, which led to the public AI disclosure and AI:X badge in the README and website. |

## How credit works

- **Merged PRs:** your GitHub avatar is added to the README
  contributor row, and you are named in `CHANGELOG.md` and the
  release notes for that release.
- **Testing and bug reports:** credited in this file and in the
  changelog entry for the fix, with a link to the issue. A useful
  report from real hardware we do not own — Mac, Wayland, Arch,
  Samba — is as valuable as a code change.
- **Claimed issues:** listed here as in progress when claimed and
  assigned, and updated to merged when the PR lands.
- **Translation and docs:** credited the same way as code.
- **Collaborator access:** after 2–3 merged PRs or sustained
  testing/triage, ask in Discord or an issue. Access is earned
  through work, never mass-invited (see `CONTRIBUTING.md`).

Want to be on this list? Start with
[`docs/GOOD_FIRST_ISSUES.md`](docs/GOOD_FIRST_ISSUES.md) and claim
an issue.
