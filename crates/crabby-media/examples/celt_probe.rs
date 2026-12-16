//! Validation probe: decode an Ogg Opus (CELT-only) file
//! to raw interleaved f32 on stdout, printing per-frame
//! range-decoder bit consumption to stderr. Used to
//! compare against a reference decode (FFmpeg/libopus)
//! for the milestone-4 SNR gate in
//! `docs/OPUS_CELT_DESIGN.md`. Pre-skip is trimmed and
//! the OpusHead output gain applied, matching a
//! reference player's output.

use std::io::Write;

use crabby_media::celt_synth::CeltDecoder;
use crabby_media::ogg::demux_ogg;
use crabby_media::opus::{parse_opus_head, parse_opus_packet};

fn main() {
    let path = std::env::args()
        .nth(1)
        .expect("usage: celt_probe <file.opus>");
    let data = std::fs::read(&path).expect("read input");
    let demux = demux_ogg(&data).expect("demux ogg");
    let head = parse_opus_head(&demux.packets[0].data).expect("opus head");
    eprintln!(
        "channels={} pre_skip={} gain_db={}",
        head.channels, head.pre_skip, head.output_gain_db
    );
    let gain = 10f32.powf(head.output_gain_db / 20.0);
    let mut dec = CeltDecoder::new(head.channels as usize).expect("celt decoder");
    let mut pcm: Vec<f32> = Vec::new();
    for (i, packet) in demux.packets.iter().enumerate().skip(2) {
        let parsed = parse_opus_packet(&packet.data).expect("packet framing");
        eprintln!(
            "packet {i} config={} mode={} stereo={} frames={} bytes={}",
            parsed.config,
            parsed.mode.label(),
            parsed.stereo,
            parsed.frames.len(),
            packet.data.len()
        );
        match dec.decode_packet(&packet.data) {
            Ok(mut out) => {
                eprintln!(
                    "  tell={} frame_bits={} extrabits={}",
                    dec.last_tell, dec.last_frame_bits, dec.last_extrabits
                );
                if let Some(a) = &dec.last_analysis {
                    eprintln!(
                        "  postfilter={:?} transient={} intra={} spread={} coded={} intensity={} dual={} trim={}",
                        a.header.postfilter, a.header.transient,
                        a.header.intra,
                        a.allocation.spread,
                        a.allocation.coded_bands,
                        a.allocation.intensity_band,
                        a.allocation.dual_stereo,
                        a.allocation.alloc_trim
                    );
                    eprintln!(
                        "  tell_before_residual={} tell_frac={}",
                        a.tell, a.tell_frac
                    );
                    eprintln!("  boosts={:?}", a.allocation.boosts);
                    eprintln!("  shape_bits={:?}", a.allocation.shape_bits);
                    eprintln!("  fine_bits={:?}", a.allocation.fine_bits);
                    eprintln!("  tf_res={:?}", a.tf_res);
                    let mut peaks: Vec<(usize, f32)> = dec.last_spec[0]
                        .iter()
                        .enumerate()
                        .map(|(i, v)| (i, v.abs()))
                        .collect();
                    peaks.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
                    eprintln!("  spec peaks={:?}", &peaks[..12.min(peaks.len())]);
                    eprintln!(
                        "  energies0={:?}",
                        a.energies[0]
                            .iter()
                            .map(|e| (e * 10.0).round() / 10.0)
                            .collect::<Vec<_>>()
                    );
                }
                for v in out.iter_mut() {
                    *v *= gain;
                }
                pcm.extend_from_slice(&out);
            }
            Err(e) => {
                eprintln!("  decode error: {e}");
                break;
            }
        }
    }
    // Trim pre-skip (per channel).
    let ch = head.channels as usize;
    let skip = (head.pre_skip as usize * ch).min(pcm.len());
    let pcm = &pcm[skip..];
    let mut stdout = std::io::stdout().lock();
    for v in pcm {
        stdout.write_all(&v.to_le_bytes()).unwrap();
    }
}
