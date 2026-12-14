# Dependency audit: hand-rolled vs pure-Rust crates

Date: 2026-12-14. Implements ADR 0002 (pure-Rust dependencies, own
engine). This is the adopt / keep-own / watch map and migration
order. **Update (same day): migration step 1 (crypto primitives)
has landed** — see "Step 1 status" below. The zero-external-crates
state described in the original audit no longer holds; the story
is now "pure Rust, own UI engine, audited pure-Rust crypto — no C,
no frameworks."

## Step 1 status (landed 2026-12-14)

Production crypto primitives now run on audited pure-Rust crates
behind the unchanged internal APIs in `foundation`
(`crypto.rs`, `aes.rs`, `verify.rs`), default-on — no feature flag,
so there is no build that silently prefers hand-rolled crypto:

| Primitive | Crate (exact pin) | Notes |
|---|---|---|
| SHA-256/384/512 | `sha2 =0.11.3` | `default-features = false` |
| HMAC-SHA256/384 | `hmac =0.13.0` | |
| HKDF-SHA256 | `hkdf =0.13.0` | empty salt = zeros, as before |
| AES-GCM 128/192/256 | `aes-gcm =0.11.1` | features `aes,alloc` only (no `getrandom`); AES-192 via the generic `AesGcm<Aes192, U12>` type |
| ChaCha20-Poly1305 | `chacha20poly1305 =0.11.0` | feature `alloc` only (no `getrandom`) |
| X25519 | `x25519-dalek =3.0.0` | `static_secrets,precomputed-tables,zeroize` |
| Ed25519 sign/verify | `ed25519-dalek =3.0.0` | `fast,zeroize`; verification uses `verify_strict` |

- Our own implementations are kept, clearly labeled
  reference/fallback only: `foundation::crypto::reference`,
  `foundation::aes::reference`, and `verify::*_reference`.
  Dual-run tests check the crate-backed API against the reference
  implementation and the RFC/FIPS/NIST vectors for every migrated
  primitive (hashes/HMAC/HKDF over varied lengths and key sizes,
  AEAD cross-decrypt both ways including AES-192 and the SMB GMAC
  shape, X25519 incl. small-order peer, Ed25519 deterministic
  signature equality + rejection cases). The duplicate hand-rolled
  SHA-256 in `crabby-core` was removed; it delegates to
  `foundation::crypto` now.
- Full tree: 7 direct + 35 transitive = 42 external crates, all
  exact-pinned in `Cargo.lock`, all named at exact versions in the
  CI allowlist (`.github/workflows/ci.yml`), with `cargo audit
  --deny warnings` in the same job — replacing the old
  zero-dependency check in the same commit, per ADR 0002.
- No C/native build deps: no crate in the tree has a `links`
  attribute; build scripts present are Rust cfg probes
  (`cpufeatures`, `curve25519-dalek` via `rustc_version`/`semver`,
  proc-macro support). `libc` appears in `Cargo.lock` only as a
  target-specific transitive dep of `cpufeatures` (aarch64/
  loongarch64 CPU-feature detection) — pure-Rust FFI declarations,
  no C compiled. Licenses are MIT/Apache-2.0/BSD-3-Clause class
  (plus Unicode-3.0 for `unicode-ident`).
- Deliberately **not** migrated in this slice: P-256 ECDH/ECDSA
  and RSA verify (still ours; `p256`/`rsa` adoption is the next
  crypto follow-up), AES block cipher + AES-CMAC + AES-CCM (still
  ours, production for SMB signing/encryption; no CMAC/CCM crate
  was in this slice — adopting `cmac`/`ccm` or the `aes` block
  cipher under our constructions is a named follow-up), and TLS
  itself (step 2: rustls + own CryptoProvider glue).

Criteria per ADR 0002: pure Rust (no C/C++ FFI, no native build
scripts), audited or widely deployed where trust matters, small
transitive tree, MIT/Apache-2.0/BSD/ISC license, actively maintained.

## Headline finding: "rustls = pure Rust" is only half true

rustls itself (TLS 1.2/1.3 protocol, `rustls-webpki` X.509 path
validation) is pure, memory-safe Rust and heavily reviewed. But
rustls implements **no cryptography itself** — it delegates to a
pluggable `CryptoProvider`, and both first-party providers are
native code:

- `aws-lc-rs` (current default): Rust bindings over AWS-LC (C +
  assembly, BoringSSL-derived). Needs a C compiler/CMake-class build.
  FIPS path and post-quantum X25519MLKEM768 live here.
- `ring` (previous default, now deprecated by rustls for lacking
  post-quantum): C + assembly via `cc`.

Pure-Rust providers exist but are third-party and immature:
`rustls-rustcrypto` (self-described experimental/alpha, pins older
RustCrypto majors), `graviola` (x86-64/aarch64 only), `rustls-pure`
(TLS 1.3 only). None is endorsed/audited by the rustls project.

So ADR 0002's "rustls + rustls-webpki class" needs a provider
decision before any TLS migration. Options, in preference order:

1. **rustls + our own thin CryptoProvider glue over RustCrypto/dalek
   primitives** (the "glue is ours, primitives are not" pattern).
   Pure Rust, audited AEADs, we own ~hundreds of lines of trait
   glue instead of 6k lines of TLS/X.509. Glue must be reviewed and
   fuzzed; RSA verification is the awkward primitive (see below).
2. **rustls + rustls-rustcrypto**, once it leaves alpha and tracks
   current RustCrypto majors. Watch, don't adopt yet.
3. **OS TLS** (SChannel / SecureTransport / system OpenSSL):
   zero crates, OS-audited, but platform-divergent behavior and
   Linux has no single system TLS — breaks identical-everywhere.
4. **Relax pure-Rust for aws-lc-rs only**: strongest trust/FIPS/PQ
   story, but C build chain on all CI, bigger binary, story becomes
   "pure Rust except TLS crypto". Only if 1 proves unworkable;
   needs its own ADR amendment, not a silent exception.

Recommendation: prototype option 1 behind a feature flag, keep our
TLS 1.3 as fallback, compare against RFC 8448 vectors + real
servers, then decide. Do not ship default rustls/aws-lc-rs by
accident via default features — `default-features = false` always.

## Verdict table

| Area (our code) | Lines | Candidate crate(s) | Pure Rust? | Audit / deployment | License | Verdict |
|---|---|---|---|---|---|---|
| TLS 1.3 client (`foundation/tls.rs`, `tls_client.rs`) | 4,431 | `rustls` + provider (above) | Protocol yes; provider varies | rustls: multiple audits, ISRG/Prossimo, huge deployment | Apache-2.0/MIT/ISC | **Adopt (option 1)**, first migration |
| X.509 verify (`foundation/verify.rs`) | 1,571 | `rustls-webpki` | Yes | rustls project, widely deployed | ISC | **Adopt** with rustls |
| SHA-256/384/512, HMAC, HKDF (`crypto.rs`) | ~500 | `sha2`, `hmac`, `hkdf` (RustCrypto) | Yes | No formal audit statement; ubiquitous, constant-time aims | MIT/Apache-2.0 | **Adopt** |
| AES + AES-GCM (`aes.rs`, SMB/TLS) | 663+ | `aes-gcm` (+`aes`,`ghash`,`polyval`) | Yes | **NCC Group audit** (MobileCoin, 2020), no significant findings | MIT/Apache-2.0 | **Adopt** |
| ChaCha20-Poly1305 (`crypto.rs`) | ~200 | `chacha20poly1305` | Yes | **NCC Group audit**, same engagement | MIT/Apache-2.0 | **Adopt** |
| X25519 (`crypto.rs`) | ~150 | `x25519-dalek` / `curve25519-dalek` | Yes | No audit statement in README; dalek widely deployed, reviewed | BSD-3-Clause | **Adopt** |
| Ed25519 sign/verify (`verify.rs`, updates) | part | `ed25519-dalek` | Yes | No audit statement; widely deployed; use `verify_strict` | BSD-3-Clause | **Adopt** |
| P-256 ECDH/ECDSA (`p256.rs`) | 317 | `p256` (RustCrypto) | Yes | No audit statement; part of RustCrypto elliptic-curves | MIT/Apache-2.0 | **Adopt** |
| RSA verify (`verify.rs`) | part | `rsa` (RustCrypto) | Yes | One audit (Include Security, minor finding addressed); timing side-channel history (Marvin) — verify-only use lowers risk | MIT/Apache-2.0 | **Adopt, verify-only**, watch |
| ECDSA verify | part | `p256`/`p384` + `ecdsa` | Yes | As p256 | MIT/Apache-2.0 | **Adopt** |
| DEFLATE/gzip (`archive.rs`, `tar.rs`) | part | `flate2` + `miniz_oxide` backend (`rust_backend`) | Yes with rust_backend; **default backend is C zlib — must opt out** | miniz_oxide `forbid(unsafe)`, ubiquitous | MIT/Apache-2.0, miniz MIT/Zlib/Apache | **Adopt** (feature-pinned) |
| ZIP container (`archive.rs`) | 1,217 | `zip` | Yes (deflate via flate2) | Widely used; zip-slip is caller's job either way | MIT | **Watch** — our reader is fuzzed + slip-safe; adopt only if format coverage gaps bite |
| TAR (`tar.rs`) | 1,274 | `tar` | Yes | Ubiquitous (Cargo itself) | MIT/Apache-2.0 | **Watch** — same reasoning |
| bzip2 / xz / LZMA / zstd / 7z / RAR5 | 5,238 | `bzip2` (C!), `xz2` (C!), `lzma-rust`, `ruzstd`, `sevenz-rust`, `unrar` (C!) | Mixed; several are C bindings | Varies | Varies | **Keep own** — pure-Rust options are thinner here; our decoders are fuzzed, preview-scoped, caps enforced. Revisit per-format if a maintained pure-Rust crate matures |
| PNG (`render/image.rs`) | part | `png` (+`fdeflate`,`miniz_oxide`) | Yes, `forbid(unsafe)` in png/miniz_oxide | image-rs ecosystem; PNG decoder lineage used in Chromium/GNOME | MIT/Apache-2.0 | **Adopt** when touching image pipeline |
| JPEG (`render/jpeg.rs`) | 1,364 | `zune-jpeg` (no-SIMD features = `forbid(unsafe)`) or `jpeg-decoder` | Yes | image-rs default path; heavily fuzzed | MIT/Apache-2.0/Zlib | **Adopt** (zune-jpeg, SIMD off initially) |
| GIF (`render/gif.rs`) | 450 | `gif` | Yes, `forbid(unsafe)` | image-rs ecosystem | MIT/Apache-2.0 | **Adopt** with PNG/JPEG batch |
| WebP (`render/webp.rs`) | 2,412 | `image-webp` | Yes | image-rs; lossy+lossless maturing | MIT/Apache-2.0 | **Watch** — our VP8/lossless works; adopt when image-webp coverage ≥ ours |
| PDF (`render/pdf.rs`) | 3,860 | `lopdf` / `pdf` / `hayro` | Yes | lopdf maintained; hayro (from Typst ecosystem) promising renderer | MIT/Apache-2.0 | **Keep own / watch hayro** — rendering is product surface; no drop-in replacement |
| SMB2/3 (`core/smb.rs`) | 4,122 | `smb` / `pavao` (C libsmbclient!) | No mature pure-Rust client | — | — | **Keep own** — signing/encryption done; real-server interop test matters more than a crate swap |
| SFTP/SSH (`core/sftp.rs`) | 3,129 | `russh` | Yes (crypto via RustCrypto/dalek options) | Active, widely used | Apache-2.0 | **Watch** — russh is credible; our transport is verified vs OpenSSH. Adopt if SSH feature demands (agent, certs, rekey) outgrow ours |
| HTTP/WebDAV/FTP (`core/net.rs`) | 1,508 | `ureq` (rustls) | Yes if rustls provider pure; default pulls flate2 etc. | Widely used, blocking API fits us | MIT/Apache-2.0 | **Watch** — adopt after TLS decision; our client is small and adequate |
| Nearby Noise protocol (`core/nearby.rs`) | 2,321 | `snow` | Yes | Mature Noise implementation | MIT/Apache-2.0 | **Watch** — protocol is ours (PIN PSK, trust store); snow could replace handshake internals later |
| QR generation (`core/qr.rs`) | 758 | `qrcode` | Yes | Mature | MIT/Apache-2.0 | **Keep own** — tiny, done, no trust issue |
| WASM interpreter (`ui/wasm.rs`) | 3,278 | `wasmi` | Yes | Bytecode Alliance, audited-ish, mature | MIT/Apache-2.0 | **Watch** — plugin sandbox is security surface; wasmi adoption is a real candidate when plugin API stabilizes |
| Text/fonts (`crates/text`) | ~6k | `rustybuzz`, `ttf-parser`, `cosmic-text` | Yes | Servo/linebender lineage, mature | MIT/Apache-2.0 | **Keep own** — engine identity per ADR 0002; learn/collaborate, don't depend |
| UI/renderer/platform | ~50k | GPUI/egui/iced/wgpu | Rust, but frameworks | — | — | **Keep own** — ADR 0002 explicit |

Size impact estimate: TLS+crypto batch ≈ +0.5–1.5 MiB stripped
(rustls+webpki+RustCrypto/dalek, LTO, no aws-lc). Image batch
≈ +0.3–0.8 MiB. Budgets re-measured at migration, per ADR.

Transitive-tree warning: RustCrypto/dalek trait crates version in
waves (2026 wave: digest 0.11, aead 0.6, signature 3.0, dalek 3/5).
Pin exact versions, bump deliberately, `cargo-audit` + allowlist CI
check land in the same commit as the first dependency (ADR 0002).

## Migration order

1. **Crypto primitives behind existing internal APIs** — **done
   2026-12-14** for `sha2`/`hmac`/`hkdf`, `aes-gcm`,
   `chacha20poly1305`, `x25519-dalek`, `ed25519-dalek` (see "Step 1
   status" above; dual-run tests in tree). Remaining from this
   step: `p256` (ECDH/ECDSA) and RSA verify, plus AES-CMAC/CCM.
   This also de-risks nearby-share, SMB signing, SFTP, updates.
2. **TLS client**: rustls + rustls-webpki + own CryptoProvider glue
   over step-1 primitives, feature-flagged, our TLS as fallback.
   Gate: interop vs real HTTPS/WebDAV servers + fuzzing + review of
   glue, especially RSA verify and certificate handling.
3. **Image decoders** (png/jpeg/gif) — preview of untrusted files
   is the second security surface; fuzzed ecosystem decoders win.
4. **DEFLATE** via flate2/miniz_oxide rust_backend where archives
   need it; keep container parsers (zip/tar/7z) ours for now.
5. **Watch-list re-evaluation** each release: russh, snow, wasmi,
   image-webp, hayro, rustls-rustcrypto maturity.

Explicitly not migrating: UI engine, renderer, text, platform,
file ops, SMB, archive containers, PDF renderer, QR. That is the
product; dependencies serve trust, not identity.

## Collaboration targets beyond glass

See `docs/ECOSYSTEM.md` for the glass/GUI table. Expansion targets
(starred from the crabbyfiles account 2026-12-14; engagement =
genuine issues/discussions only, builder disclosed, no spam):

| Project | Why | Engagement angle |
|---|---|---|
| [redox-os/redox](https://github.com/redox-os/redox) | Pure-Rust OS; long-term shell port target | Orbital/relibc/userspace needs; file-manager gap; our engine as future Redox shell candidate |
| [pop-os/cosmic-epoch](https://github.com/pop-os/cosmic-epoch) + [iced-rs/iced](https://github.com/iced-rs/iced) | COSMIC = proof a Rust desktop ships; iced is its toolkit | Distro packaging lessons, Wayland/portal/a11y interop, COSMIC Files peer comparison |
| [rustls/rustls](https://github.com/rustls/rustls) | TLS migration target | Pure-Rust CryptoProvider experience report once prototyped; provider documentation gaps |
| [RustCrypto](https://github.com/RustCrypto) (AEADs, hashes, elliptic-curves) | Crypto primitives adoption | Integration feedback, test vectors, constant-time questions |
| [servo/servo](https://github.com/servo/servo) | Rust engine at scale; text/layout heritage (rustybuzz/ttf-parser lineage) | Text shaping, font fallback, embedding lessons |
| [zed-industries/zed](https://github.com/zed-industries/zed) (GPUI) | Peer GPU UI framework; glassloom builds on it | GPU quad/scene design exchange; Linux support status |
| [dalek-cryptography](https://github.com/dalek-cryptography) | x25519/ed25519 adoption | verify_strict guidance, integration feedback |

Principles unchanged from ECOSYSTEM.md: star/follow, genuine
questions or measurements only, credit inspiration, Discord invite
at most once per repo, cross-share when relevant.
