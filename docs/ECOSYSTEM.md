# Ecosystem & collaboration

CrabbyFiles depends on no Rust GUI crates — our engine is our own
(audited pure-Rust crypto crates are the ADR 0002 exception) — but
we learn from, credit, and collaborate
with the people building them. Glass material technique inspiration:
rust-glass, glassloom, egui-glass (implementation is ours; no code
copied).

| Project | What it does | Collaboration angle | Channel |
|---|---|---|---|
| [MasterKPG/rust-glass](https://github.com/MasterKPG/rust-glass) | GPU Liquid Glass UI framework, immediate-mode, wgpu; SDF refraction/blur/dispersion, mip-chain backdrop | Backdrop-blur cost data, GPU presenter design, glass theme feedback | GitHub issues; [our question](https://github.com/MasterKPG/rust-glass/issues/2) |
| [cloakyard/glassloom](https://github.com/cloakyard/glassloom) | Liquid Glass surfaces/controls for GPUI; Metal macOS, wgpu Linux, D3D11 experiment Windows | Cross-platform glass parity, Windows backdrop capture | GitHub issues; [our question](https://github.com/cloakyard/glassloom/issues/7) |
| [heonny/egui-glass](https://github.com/heonny/egui-glass) | Apple Liquid Glass surfaces for egui via egui-wgpu; refraction, frosted blur | egui ecosystem reach, live-backdrop technique | GitHub issues |
| [artemtsitronov/glacex](https://github.com/artemtsitronov/glacex) | From-scratch GPU SDF immediate-mode GUI, retained state | Sibling from-scratch engine: text/IME/a11y hard parts | GitHub issues/discussions; [our thread](https://github.com/artemtsitronov/glacex/issues/47) |
| [Dodai-Tech/dodai-ui](https://github.com/Dodai-Tech/dodai-ui) (dodai-frost) | Frosted glass on raw RGBA pixels, GPU-first + CPU fallback, no toolkit | CPU/GPU byte-identical blur approach mirrors our fallback philosophy | GitHub issues |
| [gelenmedya/rustyfiles](https://github.com/gelenmedya/rustyfiles) | Fast GPUI file manager, Windows/Mac; parallel copy | Direct peer: copy speed, polish bar, shell ambitions; benchmark honesty | GitHub issues/discussions |

## Principles

- Star and follow peers; open issues only with genuine questions or
  measurements, builder disclosed, Discord invite at most once/repo.
- Credit technique inspiration in code/docs; never copy code across
  licenses without checking.
- Cross-share launches when relevant; no fake engagement, no spam.
- Future: theme/plugin interop, shared design language, suite apps
  hosting community widgets.

Community: https://discord.gg/wnRcmRS4hj

## Beyond glass: OS, desktop, security ecosystem

Full table + engagement angles in `docs/DEPENDENCY_AUDIT.md`:
Redox (pure-Rust OS), COSMIC/iced (Rust desktop precedent),
rustls + RustCrypto + dalek (audited crypto adoption),
Servo (engine/text heritage), Zed/GPUI (peer GPU UI).
Starred from the crabbyfiles account 2026-12-14; issues/discussions
only with genuine questions or measurements, builder disclosed.
