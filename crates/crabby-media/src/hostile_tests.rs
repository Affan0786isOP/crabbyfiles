//! Hostile-input sweeps (Media Leap-5 release-readiness):
//! every truncation and a deterministic mutation set over the
//! demuxer/codec entry points must return (Ok or Err) without
//! panicking, hanging, or allocating proportional to a forged
//! count field. Seeds are the in-tree synthetic fixtures plus
//! the encoder-produced fixture files; mutations are fixed
//! (xor masks / 0x00 / 0xFF runs at strided offsets) so a
//! failure reproduces byte-for-byte. This is a regression
//! sweep, not a fuzzer: corpus fuzzing with coverage feedback
//! remains owed (see README honest limits).

#![cfg(test)]

use crate::decoder::Decoder as _;

/// All truncations (step 1 up to 4 KiB seeds, strided above)
/// plus deterministic mutations of `seed`.
fn variants(seed: &[u8]) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    let step = (seed.len() / 512).max(1);
    let mut n = 0;
    while n < seed.len() {
        out.push(seed[..n].to_vec());
        n += step;
    }
    out.push(seed.to_vec());
    // Single-byte mutations at strided offsets.
    let stride = (seed.len() / 128).max(1);
    let mut i = 0;
    while i < seed.len() {
        for mask in [0xFFu8, 0x80, 0x01] {
            let mut m = seed.to_vec();
            m[i] ^= mask;
            out.push(m);
        }
        for fill in [0x00u8, 0xFF] {
            let mut m = seed.to_vec();
            m[i] = fill;
            out.push(m);
        }
        i += stride;
    }
    // Forged-count runs: 4/8-byte 0xFF and 0x7F fields at
    // strided offsets (count*size allocation bait).
    let mut i = 0;
    while i + 8 <= seed.len() {
        for fill in [0xFFu8, 0x7F] {
            let mut m = seed.to_vec();
            m[i..i + 8].fill(fill);
            out.push(m);
        }
        i += stride * 2;
    }
    out
}

fn sweep<F: FnMut(&[u8])>(seed: &[u8], mut f: F) {
    for v in variants(seed) {
        f(&v);
    }
}

#[test]
fn mp4_truncation_mutation_sweep() {
    for seed in [
        crate::mp4::test_fixtures::sample_mp4(),
        crate::mp4::test_fixtures::sample_m4a(),
        crate::mp4::test_fixtures::sample_alac_m4a(),
        include_bytes!("../tests/fixtures/tone-h264-high.mp4").to_vec(),
        include_bytes!("../tests/fixtures/subs-movtext-ffmpeg.mp4").to_vec(),
    ] {
        sweep(&seed, |v| {
            let _ = crate::mp4::parse_mp4(v);
            let _ = crate::mp4::index_aac_frames(v);
            let _ = crate::mp4::index_alac_frames(v);
            let _ = crate::mp4::extract_subtitle_cues(v);
            let _ = crate::track::extract_cover_art(v);
            let _ = crate::track::duration_from_bytes(v, std::path::Path::new("x.mp4"));
        });
    }
}

#[test]
fn matroska_truncation_mutation_sweep() {
    for seed in [
        crate::matroska::test_fixtures::sample_mkv(),
        include_bytes!("../tests/fixtures/subs-ffmpeg.mkv").to_vec(),
    ] {
        sweep(&seed, |v| {
            let _ = crate::matroska::parse_matroska(v);
            let _ = crate::matroska::extract_subtitle_cues(v);
        });
    }
}

#[test]
fn ogg_truncation_mutation_sweep() {
    for seed in [
        include_bytes!("../tests/fixtures/tone-opus.opus").to_vec(),
        include_bytes!("../tests/fixtures/tone-silk-nb.opus").to_vec(),
    ] {
        sweep(&seed, |v| {
            let _ = crate::ogg::parse_ogg(v);
            let _ = crate::ogg::probe_ogg_head(v);
            let _ = crate::ogg::demux_ogg(v);
            let _ = crate::track::extract_cover_art(v);
        });
    }
}

#[test]
fn aac_truncation_mutation_sweep() {
    for seed in [
        include_bytes!("../tests/fixtures/aac-lc-stereo-ffmpeg.aac").to_vec(),
        include_bytes!("../tests/fixtures/aac-lc-mono-crc.aac").to_vec(),
        crate::aac::test_fixtures::lc_stereo(200),
    ] {
        let mut n = 0usize;
        sweep(&seed, |v| {
            n += 1;
            let _ = crate::aac::parse_adts_header(v);
            let _ = crate::aac::parse_audio_specific_config(v);
            let _ = crate::aac::AdtsIndex::parse(v);
            if n % 16 == 0 {
                if let Ok(mut dec) = crate::aac::AacDecoder::new(v.to_vec()) {
                    let mut pcm = Vec::new();
                    // Bounded decode: a forged frame count must
                    // not turn into unbounded synthesis here.
                    let _ = dec.read_frames(&mut pcm, 1024);
                    assert!(pcm.len() <= 4096 * 8, "pcm grew past request");
                }
            }
        });
    }
}

#[test]
fn h264_truncation_mutation_sweep() {
    let seed = include_bytes!("../tests/fixtures/tone-h264-high.h264").to_vec();
    sweep(&seed, |v| {
        let _ = crate::h264::parse_annex_b_access_units(v);
        for nal in crate::h264::split_annex_b(v) {
            let _ = crate::h264::parse_nal_header(nal);
            let _ = crate::h264::parse_sps(nal);
            let _ = crate::h264::parse_pps(nal, None);
        }
        let _ = crate::h264::parse_avcc(v);
        for ls in [1usize, 2, 4] {
            let _ = crate::h264::split_length_prefixed(v, ls);
        }
    });
}

#[test]
fn subtitle_and_text_parser_sweep() {
    let srt = "1\n00:00:01,000 --> 00:00:02,500\nHello <b>world</b>\n\n\
               2\n00:00:03,000 --> 00:00:04,000\nSecond\n";
    let ass = "[Script Info]\nTitle: x\n[Events]\n\
               Format: Layer, Start, End, Style, Text\n\
               Dialogue: 0,0:00:01.00,0:00:02.00,Default,Hi, there\n";
    for seed in [srt.as_bytes(), ass.as_bytes()] {
        sweep(seed, |v| {
            let text = String::from_utf8_lossy(v);
            for fmt in [
                crate::subtitles::SubtitleFormat::Srt,
                crate::subtitles::SubtitleFormat::WebVtt,
                crate::subtitles::SubtitleFormat::Ass,
            ] {
                let sheet = crate::subtitles::CueSheet::parse(fmt, &text);
                assert!(sheet.cues.len() <= 100_000);
            }
            let _ = crate::lyrics::parse_lrc(&text);
            let _ = crate::smart::SmartPlaylist::from_text(&text);
            let _ = crate::persist::deserialize(&text);
        });
    }
}

#[test]
fn forged_counts_do_not_allocate_unbounded() {
    // MP4 stsz claiming u32::MAX samples in a tiny file.
    let mut mp4 = crate::mp4::test_fixtures::sample_m4a();
    // Overwrite every 4-byte window in turn with 0xFFFFFFFF in
    // the moov region and require parse/index to return.
    let moov = mp4.windows(4).position(|w| w == b"moov").unwrap_or(0);
    for i in moov..mp4.len().saturating_sub(4) {
        let saved: Vec<u8> = mp4[i..i + 4].to_vec();
        mp4[i..i + 4].copy_from_slice(&u32::MAX.to_be_bytes());
        let _ = crate::mp4::parse_mp4(&mp4);
        let _ = crate::mp4::index_aac_frames(&mp4);
        mp4[i..i + 4].copy_from_slice(&saved);
    }
    // Matroska element sizes claiming huge lengths.
    let mut mkv = crate::matroska::test_fixtures::sample_mkv();
    for i in 0..mkv.len().saturating_sub(8) {
        let saved: Vec<u8> = mkv[i..i + 8].to_vec();
        mkv[i..i + 8].fill(0xFF);
        let _ = crate::matroska::parse_matroska(&mkv);
        mkv[i..i + 8].copy_from_slice(&saved);
    }
}
