# Android companion (nearby sharing)

Status: **source-complete for protocol v3 — never compiled, never
run.** There is no Android SDK/Gradle in the development VM, so
nothing under `android/` has been built or tested on a device. The
PAKE is no longer the blocker: it runs the desktop's Rust state
machines through a JNI bridge (below), and that bridge is
unit-tested on desktop. What remains unverified is everything
Android-specific (Gradle build, JCA X25519/ChaCha availability, NSD
interop, the `.so` packaging).

## What exists

`android/` is a framework-only Kotlin app (no AndroidX, no
third-party dependencies, mirroring the desktop product's
no-dependencies-above-the-OS rule):

- `MainActivity.kt` — skeleton UI: discovered-device list, SAF
  multi-file pick (`ACTION_OPEN_DOCUMENT`, persistable grants),
  PIN entry, send; receive toggle showing the PIN; share-sheet
  (`SEND`/`SEND_MULTIPLE`) and `crabby-share://pair` deep-link
  handling.
- `Discovery.kt` — mDNS/DNS-SD via `NsdManager`: browses and
  advertises `_crabby-share._tcp` with the same TXT records as the
  desktop (`id`, `name`, `platform`, `fp`, `v`), multicast lock held.
- `Protocol.kt` — wire constants and codecs mirroring
  `crates/core/src/nearby.rs` (v3): frame format, PAKE frame kinds,
  device identity encoding, transfer header, chunk encoding,
  fingerprint, PIN + `ct1_` token generation, secret-kind byte.
- `NativePake.kt` + `crates/crabby-nearby-jni` — the PAKE bridge.
  Kotlin calls four JNI functions; Rust runs the exact
  `PakeInitiator`/`PakeResponder` state machines from crabby-core
  (ristretto255 via curve25519-dalek). No group arithmetic in
  Kotlin, no new dependency (the four JNI array functions are
  called through the stable `JNINativeInterface` vtable).
- `Noise.kt` — PAKE-first (via NativePake), then the Noise XXpsk0
  handshake with the PAKE output as PSK and the initiator tag `cA`
  piggybacked on message 1, ported 1:1 from the Rust core v3;
  X25519/ChaCha20-Poly1305/HMAC via JCA.
- `Transfer.kt` — send/receive flows mirroring core `send_files` /
  `receive_once`: header → accept/reject → 64 KiB chunks → done →
  ACK after per-file SHA-256 verification; partial outputs deleted
  on failure; received names sanitized and unique-ified.

## Protocol (must stay in lockstep with `crates/core/src/nearby.rs`)

- Discovery: mDNS `_crabby-share._tcp.local`, instance = device name
  (dots → dashes), TXT `id`/`name`/`platform`/`fp`/`v=3`. Desktop
  peers use raw UDP multicast (224.0.0.251:5353); NSD speaks the
  same wire protocol and should interoperate — **unverified**.
- Transport: TCP, frames `[version=3][kind][len u32 BE][payload]`.
  Kinds: header 1, chunk 2, done 3, accept 4, reject 5, ack 6,
  PAKE 0x0e/0x0f, handshake 0x10/0x11/0x12.
- Pairing (v3): a SPAKE2-style PAKE over ristretto255 runs first
  (`-> kind, pA` / `<- pB, cB`, initiator tag `cA` piggybacked on
  Noise message 1); its output is the Noise PSK. Full definition
  (M/N derivation and pinned encodings, transcript, confirmation
  tags, `w` derivation) is in `crates/core/src/nearby.rs` module
  docs. **Android design (implemented)**: do not port the group
  arithmetic to Kotlin and do not add a third-party ristretto
  dependency — ship the desktop code. `crates/crabby-nearby-jni`
  is a cdylib exposing the core PAKE state machines over JNI
  (`nativeInitiatorStart/Finish`, `nativeResponderStart/Verify`,
  `nativeClose`; opaque registry handles, single-use, `null` on
  any failure so no error detail leaks). It is built per ABI into
  `android/app/src/main/jniLibs/<abi>/libcrabby_nearby_jni.so`
  (see that directory's README; no `.so` is checked in, so the
  PAKE cannot drift from desktop). Desktop tests drive the JNI
  exports through a fake vtable, including wrong-PIN and
  single-use-handle cases.
- Handshake: `Noise_XXpsk0_25519_ChaChaPoly_SHA256`, prologue
  `crabby-nearby-v3-spake2-ristretto255`, `-> psk, e` /
  `<- e, ee, s, es` / `-> s, se`, PSK = PAKE output. A wrong PIN
  fails PAKE key confirmation before any metadata is exchanged.
  Each side's identity (id, public key, name, platform) rides as
  the encrypted payload of its static-key message and must match
  the decrypted static key.
- After Split(), every frame payload is ChaCha20-Poly1305 sealed
  with per-direction counter nonces (32 zero bits || u64 LE
  counter) and the 6-byte frame header as AAD.
- Identity: long-term static X25519 keypair; device id = first 16
  bytes of SHA-256(public key); fingerprint = first 8 bytes as
  `xxxx-xxxx-xxxx-xxxx` hex. Desktop persists the secret (0600
  file); Android should use AndroidKeyStore (see TODOs).
- Known limit (shared with desktop): a 6-digit PIN is low-entropy
  *online* — the PAKE removes the offline guessing test from a
  captured handshake, so each guess costs one connection.
  Desktop mitigations an Android peer should mirror: PIN/token
  expiry (10 min) with rotation, lockout after 5 failed handshakes
  (5 min, then rotation), accept prompt, and a QR that carries a
  high-entropy expiring `ct1_` pairing token instead of the PIN
  (payload `tok=`; legacy `pin=` payloads still parse).

## Building (once an SDK is available)

1. Install Android Studio / SDK (compileSdk 34) and generate the
   Gradle wrapper (`gradle wrapper`) — no wrapper is checked in.
2. Pin AGP/Kotlin versions in `android/build.gradle.kts`
   (placeholders currently).
3. Build the native PAKE library into jniLibs (NDK required; see
   `android/app/src/main/jniLibs/README.md`).
4. `./gradlew :app:assembleDebug`, install on a device on the same
   LAN as a desktop build with the nearby receiver on.
5. Interop checklist: NSD discovery both ways, wrong-PIN
   rejection, send phone→desktop and desktop→phone, SHA-256
   verification, large file, cancel/decline paths.

## TODO / open questions

- **X25519 via JCA**: `KeyAgreement.getInstance("X25519")`
  availability varies by Android version/provider. Verify on target
  devices; fallback is porting foundation's X25519
  (`crates/foundation/src/crypto.rs`) to Kotlin. ChaCha20-Poly1305
  Cipher needs API 28+ (minSdk is 26 — raise it or port).
- **Identity persistence**: Keystore-held static key (non-exportable
  if X25519 is supported there) or Keystore-wrapped private key in
  `filesDir`. Never store the raw secret unencrypted. Fingerprint
  must be stable across restarts.
- **Trusted devices**: TOFU store parity with core `TrustStore`
  (pin on accept, key-mismatch warning, per-device auto-accept).
- **Received files**: currently app-specific external storage;
  move to MediaStore Downloads or a user-picked SAF tree.
- **Progress/pause/resume UI** parity with desktop
  (`TransferControl`), foreground service for long transfers,
  notifications.
- **QR pairing**: camera scan of the desktop's pairing QR
  (generation exists in core `qr.rs`; scanning needs a decoder —
  CameraX + own QR decoder, or ML Kit if the no-dependency rule
  is relaxed for Android).
- **NSD API migration**: `resolveService` is deprecated on
  API 34+; move to `registerServiceInfoCallback`.
- Runtime permission flow for `NEARBY_WIFI_DEVICES` (API 33+).
- Real UI (Compose or polished framework views), localization,
  accessibility.
