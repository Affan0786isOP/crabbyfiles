# Opus CELT decoder design (crabby-media)

Status: **milestones 0–4 implemented (first PCM), gate not
met.** Packet framing (`opus.rs`), the CELT range decoder,
header, coarse/fine energies, TF/spread and bit allocation
(`celt.rs`), and PVQ shape decoding, spreading, TF
recombination, denormalisation, IMDCT synthesis, a first
recursive pitch post-filter and de-emphasis
(`celt_synth.rs`) decode real CELT frames to PCM. Measured
2026-12-16 against FFmpeg decode of libopus low-delay CBR
two-tone fixtures (440 Hz + 1244 Hz, 1 s, 48 kHz): mono
48 kbit/s 2.5 ms correlation 0.97 / SNR 12.6 dB, mono
24 kbit/s 10 ms 0.93 / 7.9 dB, mono 48 kbit/s 10 ms
0.57 / 1.3 dB, mono 16 kbit/s 20 ms 0.36 / -0.3 dB, stereo
128 kbit/s 20 ms 0.43 / -0.6 dB. Low/mid-rate mono tracks
the reference; high-rate boosted/split bands and 20 ms
(LM3) frames decorrelate, so some stage of allocation /
pulse-cache / partition / TF / spreading is still inexact
and bit-exactness is **not** claimed. Opus streams are
still demuxed/indexed for playback (OpusHead/OpusTags, TOC
accounting, pre-skip, exact granule duration in
`crates/crabby-media/src/ogg.rs`), `read_frames` returns an
honest `Unsupported`, and `decodable()` stays false until
the milestone 4 gate (>40 dB) passes. Per-band allocation
caps are derived from the pulse-cache/split-angle cost
recursion rather than transcribed from the reference cap
table, and no reference-trace comparison of energies/
allocations has been run yet. This document is the implementation plan
for the CELT half of Opus, written so the work can land in
reviewable, individually-verified increments. Nothing here may
be described to users as "Opus support" until the milestone
gates below are met.

## Why CELT first, and what that does *not* cover

Opus (RFC 6716) is three codecs in one packet format:

| TOC config | Mode | Frame sizes | Typical use |
|---|---|---|---|
| 0–11 | SILK (NB/MB/WB) | 10/20/40/60 ms | speech, low bitrate |
| 12–15 | Hybrid (SWB/FB) | 10/20 ms | speech + music, mid bitrate |
| 16–31 | CELT (NB/WB/SWB/FB) | 2.5/5/10/20 ms | music, low delay |

CELT is the right first target for a media player: it is the
music path, it is self-contained (one range-coded frame, no
LPC/LTP state machine like SILK), and its synthesis back end
(band energies → PVQ → IMDCT overlap-add) reuses the shape of
the Vorbis synthesis now in `crates/crabby-media/src/vorbis.rs`.

But CELT-only is **not** "Opus decoding", and the existing
fixture proves it: `tone-opus.opus` (libopus, 32 kbit/s stereo)
is config 15 (Hybrid FB) for nine packets, then config 9
(SILK WB) for four. A CELT-only decoder must keep returning
`Unsupported` — naming SILK/Hybrid — for that file. The
`decodable()` answer therefore has to become per-stream and
packet-aware: a stream is decodable only while every packet is
CELT (configs 16–31); the first SILK/Hybrid packet is an
honest error, never silence or a skipped frame presented as
audio. Full Opus additionally needs SILK (separate design) and
the Hybrid crossover (SILK low band + CELT high band summed
with the RFC 6716 §5.2.2 delay alignment).

## What already exists to build on

- Ogg demux with CRC validation, packet reassembly, granule
  seek points (`ogg.rs::parse_pages`, `demux_ogg`).
- OpusHead parsing incl. pre-skip and channel count, OpusTags,
  `parse_opus_toc` (config → mode/bandwidth/frame duration),
  `opus_packet_samples` (TOC + frame-count code duration).
- The `Decoder` trait contract: interleaved f32, position in
  decoded frames, `decodable()` / `unsupported_reason()` honesty
  hooks, `--probe --dump-pcm` for reference comparisons.
- Vorbis IMDCT/window/overlap-add code as a structural model
  (CELT needs its own window and sizes; see below).

Missing before any CELT work: Opus packet *frame splitting*
(RFC 6716 §3.2 codes 0–3: frame sizes, VBR/CBR, padding
length encoding) — today only the duration is computed, the
frame boundaries inside a packet are not. That is milestone 0
because every later stage consumes whole CELT frames.

## Architecture

New module tree under `crates/crabby-media/src/`:

```
opus.rs          packet framing (codes 0-3), OpusDecoder shell,
                 pre-skip/output-gain handling, config gating
celt/mod.rs      CeltDecoder state, frame decode orchestration
celt/range.rs    range decoder (RFC 6716 §4.1): ec_dec,
                 CDF decode, ec_dec_bits, ec_dec_uint,
                 tell/tell_frac bit accounting
celt/tables.rs   band edges, e_prob_model, allocation tables,
                 caps, log2/exp2 tables, window — transcribed
                 from RFC 6716 with per-table source comments
celt/bands.rs    coarse/fine/final energy decode, TF/spread,
                 bit allocation, PVQ band decode, denormalise,
                 anti-collapse
celt/pvq.rs      pulse-vector quantisation decode: CWRS
                 indexing (V(N,K) recurrence), sign bits
celt/imdct.rs    CELT IMDCT (120/240/480/960) + window +
                 overlap, de-emphasis
```

Rules that match the rest of the crate: pure Rust, no new
external dependencies, no panics on corrupt input (every read
is bounds-checked and returns `DecodeError`), no fake PCM —
any unimplemented path is `Unsupported` with the stage named.

### State

`CeltDecoder` is stateful across frames (unlike Vorbis packet
synthesis, which is nearly stateless): previous band energies
for intra/inter prediction, overlap tail, de-emphasis filter
state, post-filter history, and PLC state later. Seek is
therefore "reset + decode-and-discard from the first packet"
initially (same honest O(position) contract as Vorbis), with
granule-map seeking only after pre-skip/trim accounting is
proven sample-exact. Channel mapping family 0 (mono/stereo)
first; families 1/255 (multistream/surround) stay
`Unsupported` until a multistream design exists. Output gain
from OpusHead (Q7.8 dB) must be applied — it is currently
parsed by neither `ogg.rs` path and is part of milestone 0.

### The hard parts, in dependency order

1. **Range decoder exactness.** Everything in a CELT frame is
   range-coded; one arithmetic slip desynchronises the rest of
   the frame silently. Implement RFC 6716 §4.1 literally
   (32-bit `rng`/`val`, renormalisation, `ec_dec_update`),
   including `tell_frac` (1/8-bit resolution), because bit
   allocation consumes `tell_frac` to decide how many bits
   remain. Unit-test against the RFC's worked examples and
   against entropy-coded symbol sequences extracted from
   libopus-encoded fixtures.
2. **Frame header + energies.** Silence flag, post-filter
   parameters, transient flag, intra flag, then coarse energy
   (Laplace-coded prediction residuals per band, `e_prob_model`
   + `pred_coef`), fine energy bits, and final refinement.
   Energies are in log2 domain; prediction state must match
   the reference or every subsequent frame drifts.
3. **Bit allocation.** The allocation is a deterministic
   function of frame size, band count, TF/spread/dual-stereo
   flags, boosts, trim, intensity and dual-stereo parameters,
   and the caps table. It must be bit-exact: the PVQ decoder
   reads exactly the allocated bits per band, so an allocation
   error is a desync, not a quality loss. This is the largest
   table-driven chunk (`alloc_vectors`, `cap` computation,
   `bits_to_pulses` / `pulses_to_bits` with the log2 table).
4. **PVQ decode.** Pyramid vector quantisation via CWRS
   (combinatorial number system): `V(N,K)` computed by the
   recurrence with the RFC's caching bounds, index decode via
   `ec_dec_uint`, sign bits from raw bits, then normalisation.
   Transient frames split bands into short blocks with
   time-frequency resolution changes (TF flags) and band
   folding/splitting (`celt/bands.rs` deinterleave/interleave).
5. **Synthesis.** Denormalise by band energies, anti-collapse
   for transient frames, IMDCT with the CELT window
   (overlap 120 samples at 48 kHz regardless of frame size —
   different from Vorbis' half-block overlap, so the Vorbis
   code is a model, not a drop-in), de-emphasis
   (`1 - 0.85 z^-1` inverse), post-filter (pitch comb) — the
   post-filter can land after first PCM but must be labelled
   missing until it does, since it is audible on tonal content.
6. **Concealment/PLC and DTX** are explicitly out of the first
   cut: a lost/corrupt packet is dropped-and-counted (Vorbis
   precedent) and labelled, not concealed.

### Tables and licensing

CELT needs sizable constant tables (band edges for LM 0–3,
energy probability model, allocation vectors, caps, PVQ
`V(N,K)` seed values, window). Transcribe them from RFC 6716
(which is the normative, freely implementable spec) with a
source comment per table; do not copy libopus source. The
reference implementation is BSD-licensed, but this crate's
convention (see MP3/Vorbis) is spec-first implementation with
FFmpeg/libopus used only as a validation oracle.

## Milestones and honesty gates

Each milestone lands on its own branch, keeps `decodable()`
false for Opus, and is verified before the next starts:

0. **Packet framing**: codes 0–3 frame splitting + padding,
   OpusHead gain/mapping-family parsing, config gating type.
   Tests: synthetic packets for every code (incl. code-3
   padding length > 254, VBR size encoding), fixture packets
   all split with sizes summing to packet length.
1. **Range decoder** — implemented (`celt.rs::RangeDecoder`,
   incl. raw bits from the frame end and tell/tell_frac) with
   hand-derived RFC §4.1 vectors; header fields (silence/
   post-filter/transient/intra) decode. Reference-reported
   header values not yet cross-checked.
2. **Energies** — coarse+fine implemented with inter/intra
   prediction; final refinement is implemented as
   `finalise_energies` for the PVQ stage to call after the
   residual (its raw bits are read after the residual's).
   Reference-trace energy comparison still owed.
3. **Allocation** — boosts/trim/reservations, static-vector
   interpolation, band skipping, intensity/dual stereo and
   the fine/shape split implemented, with invariant tests
   across configs/channels/rates. This remains the go/no-go
   gate: caps are derived (see status) and per-band
   allocations have not yet been asserted equal to the
   reference, so bit-exactness is **not** claimed. If
   allocation cannot be made bit-exact, stop and say so
   rather than shipping desyncing audio.
4. **PVQ + denormalise + IMDCT**: first PCM. Gate:
   `decodable()` becomes true **only** for CELT-config
   streams, and only after SNR vs FFmpeg decode is measured
   and recorded in the module docs (target: > 40 dB on
   music-like fixtures, exact frame counts after pre-skip
   trim). SILK/Hybrid packets still return `Unsupported`
   naming the mode.
5. **Post-filter, anti-collapse refinement, PLC** as labelled
   follow-ups, each with its own SNR/robustness check.

Fixture generation (validation only, never a build/runtime
dependency), CELT-only requires forcing the mode — plain
libopus music encodes are usually Hybrid:

```sh
# CELT-only: low-delay application, FB, 20 ms frames
ffmpeg -f lavfi -i "aevalsrc=0.3*sin(2*PI*440*t)+0.2*sin(2*PI*1244*t):s=48000:d=1" \
  -ac 2 -c:a libopus -application lowdelay -b:a 128k celt-fb.opus
# Verify every packet is config >= 16 before trusting it as a
# CELT fixture (TOC byte >> 3); the existing tone-opus.opus is
# Hybrid/SILK and must stay an Unsupported-path fixture.
```

## Risks

- **Allocation bit-exactness** (above) is the schedule risk;
  it is also why energies/allocation land before any PCM.
- **Fixed-point vs float**: the reference is fixed-point in
  places (energies, PVQ normalisation). Float implementation
  is acceptable if SNR gates pass, but intermediate-value
  tests (milestones 2–3) need tolerances, not equality, except
  for allocation bit counts, which must be exact integers.
- **Transient/short-block handling** is where CELT decoders
  usually go subtly wrong (TF resolution, band splitting,
  anti-collapse). Fixtures must include transients (castanets-
  like clicks, chirps), not only steady tones.
- **Pre-skip/end-trim**: granule minus pre-skip is the exact
  duration today; PCM output must match it sample-for-sample
  or the player position/seek contract breaks.
