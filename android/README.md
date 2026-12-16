# Crabby Nearby — Android companion (skeleton)

Source-complete phone↔desktop nearby sharing for protocol v3
(SPAKE2-style PAKE pairing, `crates/core/src/nearby.rs`). The PAKE
is not reimplemented in Kotlin: `NativePake.kt` calls the desktop
Rust state machines through the JNI bridge in
`crates/crabby-nearby-jni` (build the `.so` into
`app/src/main/jniLibs/<abi>/`, see that directory's README).
**Never compiled or run** — no Android SDK in the dev environment;
the JNI bridge itself is unit-tested on desktop.

See [`docs/ANDROID.md`](../docs/ANDROID.md) for status, protocol
summary, build steps once an SDK is available, and the TODO list.
