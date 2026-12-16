# Crabby Nearby — Android companion (skeleton)

Source-only skeleton for phone↔desktop nearby sharing. It still
speaks protocol v2; the desktop core moved to v3 (SPAKE2-style
PAKE pairing, `crates/core/src/nearby.rs`) and rejects v2 peers,
so this companion **cannot pair with current desktop builds**
until the PAKE is ported. That port needs a vetted ristretto255
implementation on Android — do not hand-roll the group
arithmetic in Kotlin. **Never compiled or run** — no Android SDK
in the dev environment.

See [`docs/ANDROID.md`](../docs/ANDROID.md) for status, protocol
summary, build steps once an SDK is available, and the TODO list.
