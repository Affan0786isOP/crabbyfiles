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
  (`settings`/`set_setting`/`ab_loop`/`bookmark`). Live-honoured:
  speed (varispeed resample in the engine chain, pitch follows
  speed; no time-stretch claim), 5-band RBJ peaking EQ,
  equal-power crossfade into the preloaded next track (exact
  format match; otherwise gapless switch), gapless preload
  (sink reopened on format change), peak-capped normalization
  gain from whole-track peak/RMS measured in the waveform
  pass (album mode currently uses the same per-track
  measurement — no album-wide gain yet), sleep-timer fade
  over the last 30 s plus expiry pause, A-B loop, seek step,
  subtitle language/forced-only/prefer-HI re-pick and
  subtitle/lyric text scale, resume-on-launch off (queue not
  restored), autoplay-on-launch, output-sink preference
  (auto/ALSA/pipe/decode-only from the next load; a requested
  sink that is unavailable is labelled, never silently
  substituted), and scan hidden/follow-symlinks (cycle-guarded)
  from saved settings. Lyrics: sidecar `.lrc`/`.txt` plus
  embedded ID3 SYLT/USLT, FLAC/Ogg Vorbis-comment LYRICS and
  MP4 `©lyr`; the active line shows in the now-playing bar.
  Owed: keep-awake (no platform idle-inhibit seam yet) and
  WASAPI/CoreAudio device choice (see limits).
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
  named as such; H.264 I-pictures reconstruct and play
  (CABAC/CAVLC, prediction, deblocking; P/B inter frames are
  indexed and refused by name — motion compensation not
  implemented) in AVI, MP4/MOV and Matroska, and
  AAC-LC/HE-AAC synthesize, including channel_configuration 0
  layouts resolved from a leading program config element in
  ADTS and MP4/M4A (mono/stereo; multichannel HE-AAC
  indexed-only, CCE named unsupported). Matroska/WebM demux
  extracts real frame indexes (SimpleBlock/BlockGroup,
  Xiph/fixed/EBML lacing, keyframe flags, payload ranges);
  V_MJPEG frames decode, and Matroska audio plays for
  PCM/MPEG/AAC (ADTS synthesized from CodecPrivate)/FLAC/
  Vorbis. MP4/MOV audio plays for AAC/ALAC/MP3/FLAC/PCM
  sample entries; other entries are named not decodable.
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
  (S_TEXT/UTF8, S_TEXT/ASS/SSA, S_TEXT/WEBVTT, legacy
  S_ASS/S_SSA, incl. Xiph/fixed/EBML lacing) are extracted
  from Clusters and shown at the transport position; bitmap
  (PGS/VobSub/DVB) tracks are listed as not extracted.
  Embedded MP4 text subtitle tracks (tx3g/text/wvtt/stpp)
  are listed and their cues extracted.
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
- **Leap-5 release-readiness**: deterministic
  truncation/mutation sweeps over the MP4/Matroska/Ogg/
  ADTS-AAC/H.264/subtitle/text parser entry points
  (`src/hostile_tests.rs`; found and fixed an ASS
  char-boundary panic). State parsing is strict for known
  records (malformed known line fails the load, so saving
  stays disabled and the original is kept) while unknown
  future-build lines — including unknown `setting` keys —
  are preserved verbatim across load/save; the GUI also
  carries loaded bookmarks through saves. Library scan
  never follows symlinks inside a tree (counted in the
  report; an explicitly named root may be a symlink),
  enforces file/entry caps inside flooded directories,
  and dedupes overlapping roots lexically (follow-symlinks
  is an opt-in user setting with a canonical-directory
  cycle guard). Folder cover,
  subtitle, and lyrics sidecars refuse planted symlinks;
  cover bytes must sniff as a real image (claimed
  mime/extension is not trusted). Smart-playlist text
  persistence is capped (rules/limit/size, finite numbers,
  no record injection via names). Agent facade: audit log
  capped + sanitized, validation failures audited,
  `search_page`/`queue_page` report total counts so page
  truncation is never silent, queue/enqueue/play-window
  capped. Chunk-6 depth round 2 adds a seeded
  generated/mutated/truncated corpus over WAV/AIFF/Ogg/
  MP3/FLAC/playlist/subtitle/lyrics/metadata
  (`src/corpus_tests.rs`) asserting finite PCM, bounded
  reads/positions, and model caps; it found and fixed
  float-WAV/AIFF NaN PCM, forged WAV data/ADPCM totals,
  FLAC order/residual overflow and seektable forgery,
  MP3 truncated/mixed-format false-ready frames, Ogg
  packet/bad-page floods and forged granules, Vorbis
  codebook amplification, quadratic embedded-subtitle
  end-bound scans, and uncapped tag/duration metadata.
  Depth round 3 (same corpus file) covers subtitle/lyrics
  timing strictness (fractional hour/minute and bare-fraction
  stamps rejected, LRC offset overflow clamps), embedded-cue
  text/time caps matching sidecars, playlist URL handling
  (scheme-without-`//` is remote, `file://localhost.evil`
  is a host not localhost, percent-decoded controls refused,
  export paths cannot inject entries), cover-art dimension
  caps (a tiny header claiming 100000x100000 is refused
  before decode), and saturating play counts.
  Not done: coverage-guided corpus fuzzing (the
  sweep is deterministic regression, not a fuzzer),
  streaming decode for over-cap media, WASAPI/CoreAudio,
  screen-reader proof, native-speaker i18n review. No UI
  change in this bundle, so no new screenshots.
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
separate `can_scan` grant. Every control attempt is audited
(capped, sanitized; dropped count reported).
It is a library facade, not a network endpoint/MCP server,
until a suite agent bus with caller authentication exists.
