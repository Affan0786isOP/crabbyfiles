# Crabby Media

Music/video player and library for the Crabby suite, on the Crabby UI
engine (own platform/render/text/theme crates). Pure Rust, no
C/frameworks/webview, no new external dependencies — path deps into
the existing Crabby crates only, including read-only reuse of the
explorer's ID3v2/FLAC preview parsers (`crabby-core`).

This crate is a workspace member; `--probe <file>` reports exact
codec/format/duration and, for indexed-only codecs, the precise
missing synthesis stage.

## What is real

- **Library scan** (`src/library.rs`): recursive folder scan, audio +
  video extension classification, hidden-file skipping, depth cap,
  duplicate detection, per-entry error counts, deterministic order.
- **Metadata** (`src/track.rs`): ID3v2 / FLAC-Vorbis tags via
  crabby-core, filename fallbacks (track number, `Artist - Title`),
  and own duration readers: ID3 `TLEN`, FLAC STREAMINFO, WAV RIFF,
  MP4/MOV `mvhd`. Unknown duration shows `--:--`, never a guess.
- **Search/filter/sort**: multi-token text search across
  title/artist/album/genre/path, kind/artist/album facets, five sort
  orders, album/artist grouping.
- **Playlists + recently played** (`src/playlist.rs`): add/remove/
  reorder, total duration with unknown-count reporting, MRU history
  with play counts.
- **Playback state machine** (`src/player.rs`): queue, play-next,
  deterministic shuffle (current track pinned), repeat off/all/one,
  seek clamping, overshoot carry into the next track,
  history-aware previous (restart if >3 s in), volume/mute,
  end-of-track rules, unknown-duration handling.
- **Subtitles** (`src/subtitles.rs`): sidecar discovery
  (`movie.en.forced.srt`), language/forced/HI flags, SRT/WebVTT/ASS
  cue parsing and lookup, auto-selection by preferred language,
  cycling.
- **Smart playlists** (`src/smart.rs`): rule-based selection
  (text/number/range rules over title/artist/album/genre/kind/
  year/duration/rating/play count/last played, match all/any,
  nine sort orders, limits, text persistence) with live-evaluated
  presets (Most Played, Recently Added, Forgotten Favorites,
  Short & Sweet, Long Listen, Never Played).
- **Audio analysis** (`src/analysis.rs`): waveform min/max/RMS
  buckets, loudness (peak/RMS/crest dBFS, clipping fraction),
  Hann-windowed radix-2 FFT, log-frequency spectrogram, spectral
  centroid and dominant frequency from decoded PCM (synthetic
  demo signal is labeled as such in the UI).
- **Settings + DSP + lyrics** (Leap 3, `src/settings.rs`,
  `src/dsp.rs`, `src/lyrics.rs`): one validated settings object
  (playback speed, crossfade, gapless, loudness normalization,
  5-band EQ presets/custom gains, sleep timer, subtitle
  language/size/forced/HI, resume/autoplay, output sink, seek
  step, scan options, keep-awake) shared by the in-app Settings
  view (12 keyboard/click rows, i18n en/fr/de/es; the remaining
  fields are agent/persistence-only), session persistence
  (additive `setting`/`bookmark` state lines) and agent verbs
  (`settings`/`set_setting`/`ab_loop`/`bookmark`). Live-honoured
  today: speed (transport position rate), A-B loop, sleep-timer
  expiry pause, subtitle-language re-pick, seek step. DSP is
  pure PCM library code: RBJ peaking EQ, equal-power crossfade,
  peak-capped normalization gain, sleep fade gain, varispeed
  resample (pitch follows speed; no time-stretch claim).
  Sidecar `.lrc`/`.txt` lyrics parse synced/plain with offset
  (library only, not yet shown in the UI); embedded lyrics tags
  are not read yet. Owed: engine-sink wiring of
  EQ/crossfade/normalize/varispeed audio/sleep fade into the
  live output chain, honouring gapless/resume/autoplay/
  output-sink/subtitle-size/forced/HI/scan/keep-awake settings,
  lyrics display, and WASAPI/CoreAudio device choice (see
  limits).
- **UI** (`src/main.rs`): library + now-playing + up-next on the
  Crabby engine, Light/Dark/Glass, navy/crab/paper identity, vector
  icons (no emoji), click/keyboard transport, live search.
  Chrome i18n En/Fr/De/Es (`--locale`, `CRABBY_MEDIA_LOCALE`);
  metadata/codec/status prose stays English.

## Decoding and output (real, with labeled gaps)

- **Audio decoding** (pure Rust, to f32 PCM): WAV/PCM incl.
  IMA/MS ADPCM, AIFF/AIFC, FLAC, Ogg FLAC, Ogg Vorbis floor
  0/1, and MPEG Layers I/II/III (MP3). Ogg Opus is demuxed and
  indexed (CRC-validated pages, tags, exact granule duration,
  seek map) and the CELT stage decodes header/energies/
  allocation plus PVQ/IMDCT synthesis in `src/celt*.rs`, but
  it is not yet bit-exact at high rates / 20 ms frames and
  SILK/Hybrid are not implemented, so Opus stays
  indexed-only (`decodable()` false) and says so everywhere;
  no silence is faked. `--probe <file>` prints the exact
  codec, duration, decoded frame count and peak/RMS, or the
  precise missing stage for indexed-only codecs.
- **Video**: AVI + MP4/MOV demux with frame indexes; Motion
  JPEG and raw (RGB/YUV) frames decode and render at the
  transport position while a decodable audio track (PCM/
  ADPCM/MP3) plays through the same engine. Inter-frame
  codecs (HEVC/VP8/VP9/AV1/MPEG-4/...) are indexed only and
  named as such; H.264 frames reconstruct (CABAC/CAVLC,
  prediction, deblocking) and AAC-LC/HE-AAC synthesize,
  including channel_configuration 0 layouts resolved from a
  leading program config element in ADTS and MP4/M4A
  (mono/stereo; multichannel indexed-only, CCE named
  unsupported). Matroska/WebM demux is
  probe-level (container/tracks/chapters/duration real,
  embedded text subtitle cues extracted from Clusters) with
  video/audio frame extraction not implemented yet.
- **Output**: Linux ALSA direct via `/dev/snd` ioctls (no
  libasound), else a raw PCM pipe to aplay/paplay/pw-cat when
  installed, else honest decode-only (samples really decode,
  position/seek/waveform are real, no sound) with the label
  naming the missing backend. Windows (WASAPI) and macOS
  (CoreAudio) sinks are not implemented yet. Rate-rejecting
  devices are retried at standard rates behind a
  windowed-sinc resampler.
- **Subtitles**: sidecar SRT/WebVTT/ASS parsing and selection
  are real. Embedded Matroska/WebM text subtitles
  (S_TEXT/UTF8, S_TEXT/ASS/SSA, legacy S_ASS/S_SSA, incl.
  Xiph/fixed/EBML lacing) are extracted from Clusters and
  shown at the transport position; bitmap (PGS/VobSub/DVB)
  and WebVTT-in-Matroska tracks are listed as not extracted.
  Embedded MP4 subtitle listing is not implemented yet.
- **Album art**: embedded ID3 APIC / FLAC PICTURE / Ogg
  METADATA_BLOCK_PICTURE and folder cover images
  (`cover.jpg`, `folder.png`, ...) decode and show in the
  now-playing tile; tracks without art get a generated
  gradient tile, never a fake cover.
- **MP4 `mvhd` past the head window**: duration unknown
  (`--:--`) rather than guessed.
- **Hardening caps**: hostile subtitle timestamps
  (NaN/inf/negative) are dropped, never panic; state file
  load capped 4 MiB, save atomic 0600, corrupt state never
  clobbered (saving disabled until fixed/removed +
  restart); whole-file decode reads capped (audio 1 GiB,
  video 4 GiB, subtitle sidecar 16 MiB) with honest
  too-large errors — refusals, not streaming decode
  (WAV streams in-file).
- **Demo catalog**: with no folder arguments the UI shows
  built-in demo data, labeled "Demo data" in the title bar,
  on a stub output that produces no audio.

## Run

```sh
cargo run --manifest-path crates/crabby-media/Cargo.toml            # demo catalog
cargo run --manifest-path crates/crabby-media/Cargo.toml -- ~/Music # real scan
cargo test --manifest-path crates/crabby-media/Cargo.toml
```

Screenshot hooks: `CRABBY_MEDIA_RENDER=/path/out.ppm`,
`CRABBY_MEDIA_THEME=light|dark|glass`,
`CRABBY_MEDIA_VIEW=library|songs|videos|albums|artists|playlists|recent|smart|settings`.

## Agent API

`src/agent.rs` is a semantic agent facade (suite pattern):
default read-only search/player state with no filesystem paths
in track views; play/queue control; confirmation for
clear-queue/clear-playlist/remove-from-library (catalog-only,
media files are never deleted); scanning new roots needs a
separate `can_scan` grant. Every control attempt is audited.
It is a library facade, not a network endpoint/MCP server,
until a suite agent bus with caller authentication exists.
