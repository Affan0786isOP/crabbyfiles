# Crabby Media: video + codec gaps (2026-12-16)

Status after `media/video-avi-mp4-mjpeg-adpcm`: Crabby Media
demuxes and indexes AVI and MP4/MOV, decodes intra-only video
frames, plays a video file's decodable audio track through the
normal engine, and renders the frame at the transport position
in the video panel (with subtitle cue overlay). WAV gained
IMA/MS ADPCM, AIFF/AIFC decodes, and Ogg Vorbis floor 0
synthesizes. Everything below that is not implemented says so
in the UI/probe output by name; nothing is faked.

## Video containers

| Container | Demux/index | Notes |
|---|---|---|
| AVI (RIFF, OpenDML `AVIX`) | yes | `avih`/`strh`/`strf`, `movi` walk incl. nested `rec ` lists, frame index + timestamps from stream rate/scale |
| MP4/MOV (ISO-BMFF) | yes | `moov/trak/mdia/minf/stbl`; `stts`/`stsz`/`stsc`/`stco`/`co64`/`stss` expanded to a sample index; plus the `crate::mp4` probe (below) |
| MP4/M4A probe | yes | `ftyp` brands, per-track `stsd` entries (`avc1`/`hvc1` dims+profile, `mp4a` with `esds` AAC object type/rate/channels, `alac`, `tx3g`/`stpp`/`wvtt` text tracks), `udta/meta/ilst` metadata + cover art, `chpl` chapters, QuickTime chapter-track detection, faststart-vs-moov-at-end layout, fragmented detection; seek-walking path probe so moov-at-end files probe past any head window; truncated/corrupt boxes refused with named errors |
| Matroska/WebM | no | named `Unsupported`; EBML demux is the next container gap |
| MPEG-TS/PS, FLV, ASF/WMV | no | not demuxed |

MP4 timestamps use decode-order `stts` only; `ctts`
composition offsets (B-frame reordering) are not applied,
which is exact for the intra codecs that decode today and
only affects the indexed pts of inter-frame files.

## Video codecs

Decoding (pure Rust, `crates/crabby-media/src/video.rs`):

- **Motion JPEG** (`MJPG`/`jpeg`/`mjpa`/`mjpb`) via the render
  crate's JPEG decoder (baseline + progressive, restart
  markers, 4:4:4/4:2:2/4:2:0).
- **Uncompressed DIB/RGB**: 8-bit palette, 16-bit 5-5-5,
  24/32-bit BGR(A), bottom-up or top-down, 4-byte row padding.
- **Raw YUV**: packed 4:2:2 `YUY2`/`UYVY`/`YVYU`, planar
  4:2:0 `I420`/`IYUV`/`YV12`, semi-planar `NV12`
  (BT.601 limited range).

Indexed only (demuxed, frame count/duration exact, frames
report `Unsupported` naming the codec): H.264, HEVC, VP8,
VP9, AV1, MPEG-4 Part 2 (DivX/Xvid), MPEG-1/2, Theora,
VC-1/WMV, ProRes, CineForm, Hap, PNG frames. Inter-frame
decoding (motion compensation, CABAC, loop filters) is a
multi-milestone project per codec. H.264 stage 1 has landed
(`crates/crabby-media/src/h264.rs`): Annex B/AVCC NAL
splitting, `avcC`, SPS/PPS and slice-header parsing verified
against libx264 High/Baseline fixtures; the macroblock layer
is the next milestone and no frame is reconstructed yet.
multi-milestone project per codec. H.264 stages 1+2 have
landed (`crates/crabby-media/src/h264.rs`): Annex B/AVCC NAL
splitting, `avcC`, SPS/PPS and slice-header parsing, plus
the CAVLC macroblock layer for I slices (mb_type, intra
modes, coded block pattern, QP tracking, residual
coefficient levels in scan order, exact RBSP consumption),
verified against libx264 High/Baseline fixtures with FFmpeg
macroblock-type/QP cross-checks. CABAC, P/B/SP/SI
macroblock layers, prediction, inverse
transform/quantisation, motion compensation and the loop
filter are the next milestones; no frame is reconstructed
yet and H.264 stays indexed-only.

## Audio tracks in video files

`VideoDecoder::audio_decoder()` returns a normal PCM
`Decoder` when the track codec is already supported, and
`open_decoder` routes `.avi`/`.mp4`/`.mov` through it, so the
engine plays the sound while the UI shows frames:

- AVI: PCM/float/mu-law/A-law/IMA+MS ADPCM (synthesized WAV
  wrapper around the `strf` format + chunks), MPEG audio
  (chunks concatenated into the MP3 decoder).
- MP4/MOV: MP3 sample entries (`.mp3`). AAC/ALAC/Opus/FLAC
  in MP4 are named (with probed rate/channels), not decoded.
  Audio-only M4A probes as indexed-only audio with its real
  codec/rate/channels/duration; embedded MP4 text tracks are
  listed in the subtitle menu and `tx3g`/`text`/`wvtt`/`stpp`
  cues extract from the sample tables into the cue overlay
  (fragmented-MP4 `moof` samples extract too, and
  CEA-608 `c608`/`clcp` caption tracks decode to cues;
  CEA-708 `c708` is labeled not extracted).

## Audio codec gaps closed in the same branch

- **WAV IMA ADPCM (0x11) and MS ADPCM (0x02)**: block decode
  with exact block seek; verified against FFmpeg-encoded
  stereo fixtures (frame counts exact, peak/RMS matching the
  FFmpeg reference decode, seek sample-identical).
- **AIFF/AIFC**: `COMM`/`SSND`, big-endian PCM 8/16/24/32
  (8-bit signed), `sowt` little-endian, `fl32`/`fl64`,
  AIFC mu-law/A-law; unknown AIFC compression named.
- **Ogg Vorbis floor 0**: LSP coefficient decode (VQ books
  with carried `last` offset) + spec section 6 curve
  computation (Bark map, odd/even p/q products). No
  maintained encoder emits floor 0, so verification is the
  spec formula with independently computed vectors plus a
  synthetic packet round-trip, not a reference decode; that
  caveat is also in `vorbis.rs`. Degenerate floor-0 configs
  (zero order/rate/bark map, book without VQ lookup) still
  report a named gap instead of decoding.

## Still open (named, not faked)

- Opus PCM synthesis: CELT milestones are landing on their
  own branches (`docs/OPUS_CELT_DESIGN.md`); SILK/Hybrid
  remain after that. This branch deliberately does not touch
  `celt.rs`/`opus.rs`.
- AAC (MP4/M4A/ADTS), ALAC, WMA, AC-3/DTS: no decoder.
- Matroska/WebM demux; inter-frame video codecs (above).
- Windows/macOS native audio output (WASAPI/CoreAudio): the
  sink ladder is ALSA-direct / player-pipe / decode-only on
  Linux; other platforms get decode-only with the label
  saying so.

## Verification

- Fixtures in `crates/crabby-media/tests/fixtures/`:
  `tone-mjpeg.avi` / `tone-mjpeg.mov` (FFmpeg testsrc2
  64x48@5fps MJPEG, AVI also carries MP3 audio),
  `tone-h264.mp4` (indexed-only path), `tone-ima-adpcm.wav`,
  `tone-ms-adpcm.wav`. FFmpeg is an oracle for fixture
  generation/statistics only, never a build/runtime
  dependency.
- `crabby-media --probe <file> [--dump-frame out.ppm]`
  reports container/codec/dims/fps/frames/duration, audio
  track, decodable vs indexed-only, and decodes
  first/middle/last frames.
- Screenshots: `screenshots/apps/media/video-{light,dark,glass}.png`
  (real MJPEG AVI folder, video panel + subtitle cue).
