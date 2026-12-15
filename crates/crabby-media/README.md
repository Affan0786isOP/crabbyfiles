# Crabby Media (P1)

Music/video player and library for the Crabby suite, on the Crabby UI
engine (own platform/render/text/theme crates). Pure Rust, no
C/frameworks/webview, no new external dependencies — path deps into
the existing Crabby crates only, including read-only reuse of the
explorer's ID3v2/FLAC preview parsers (`crabby-core`).

This crate is **not yet a workspace member** (own `[workspace]` root,
same quarantine pattern as `crates/tls-rustls`), so building/testing it
cannot perturb the shipped workspace lockfile or binary. Integration
is a deliberate later step: add to root members + CI allowlist review.

## What is real in P1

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
  (`movie.en.forced.srt`), language/forced/HI flags, SRT/WebVTT cue
  parsing and lookup, auto-selection by preferred language, cycling.
- **UI** (`src/main.rs`): library + now-playing + up-next on the
  Crabby engine, Light/Dark/Glass, navy/crab/paper identity, vector
  icons (no emoji), click/keyboard transport, live search.

## What is stubbed (labeled in the UI)

- **Audio/video output**: no decoder, no device. `StubOutput`
  records transport commands and labels itself
  "Stub output - no audio device wired yet (P1)"; the now-playing
  bar shows that label. Position advances on a clock so queue/seek/
  repeat behavior is exercised for real, but nothing is audible and
  the UI never claims otherwise. A real backend implements the
  `AudioOutput` trait.
- **Embedded subtitle extraction** (MKV/MP4 streams) and **ASS cue
  parsing**: represented in the model, not parsed yet.
- **Album art**: generated gradient tile, not embedded cover art.
- **MKV/WebM duration**, MP4 `mvhd` past the head window: unknown
  (`--:--`) rather than guessed.
- **Demo catalog**: with no folder arguments the UI shows built-in
  demo data, labeled "DEMO DATA" in the title bar.

## Run

```sh
cargo run --manifest-path crates/crabby-media/Cargo.toml            # demo catalog
cargo run --manifest-path crates/crabby-media/Cargo.toml -- ~/Music # real scan
cargo test --manifest-path crates/crabby-media/Cargo.toml
```

Screenshot hooks: `CRABBY_MEDIA_RENDER=/path/out.ppm`,
`CRABBY_MEDIA_THEME=light|dark|glass`,
`CRABBY_MEDIA_VIEW=library|songs|videos|albums|artists|playlists|recent`.

## Agent API

`src/agent.rs` is a semantic agent facade (suite pattern):
default read-only search/player state with no filesystem paths
in track views; play/queue control; confirmation for
clear-queue/clear-playlist/remove-from-library (catalog-only,
media files are never deleted); scanning new roots needs a
separate `can_scan` grant. Every control attempt is audited.
It is a library facade, not a network endpoint/MCP server,
until a suite agent bus with caller authentication exists.
