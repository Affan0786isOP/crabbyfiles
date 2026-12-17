//! Video container demux + frame decoding, pure Rust.
//!
//! What is real here:
//! - **AVI** (RIFF, incl. OpenDML `AVIX` continuation segments):
//!   `avih`/`strh`/`strf` stream headers, `movi` chunk walk
//!   (nested `rec ` lists included), a frame index with
//!   timestamps, and the audio stream's chunks.
//! - **MP4/MOV** (ISO-BMFF): `moov/trak/mdia/minf/stbl` walk,
//!   sample table (`stts`/`stsz`/`stsc`/`stco`/`co64`/`stss`)
//!   expanded into a sample index with timestamps, plus the
//!   [`crate::mp4`] probe (brands, track list with `esds`
//!   codec resolution, `ilst` metadata, `chpl` chapters,
//!   faststart layout) attached to [`VideoInfo`].
//! - **Frame decoding** for intra-only codecs that need no
//!   motion compensation: Motion JPEG (`MJPG`/`jpeg`/`mjpa`/
//!   `mjpb`, via the render crate's JPEG decoder), uncompressed
//!   DIB/RGB (8-bit palette, 16-bit 555/565, 24/32-bit BGR(A),
//!   bottom-up or top-down), packed YUV 4:2:2 (`YUY2`/`UYVY`/
//!   `YVYU`), planar YUV 4:2:0 (`I420`/`IYUV`/`YV12`) and
//!   semi-planar `NV12`. YUV conversion is BT.601 limited range,
//!   which is what AVI/MP4 rawvideo carries; MJPEG frames go
//!   through the JFIF (full-range) JPEG path.
//! - **Audio track extraction**: an AVI audio stream whose codec
//!   the audio side already decodes (PCM/float/mu-law/A-law/
//!   ADPCM via a synthesized WAV wrapper, or MPEG audio via
//!   [`crate::mp3::Mp3Index`]) is handed back as a normal
//!   [`Decoder`], so the playback engine can play a video file's
//!   sound while the UI shows frames at the engine position.
//!
//! What is not: inter-frame codecs (H.264/HEVC/VP8/VP9/AV1/
//! MPEG-4 Part 2/DivX/Xvid/Theora/WMV...) are demuxed and
//! indexed, and reported `Unsupported` naming the codec — never
//! faked with a placeholder frame. AAC audio in MP4 is likewise
//! named, not decoded.
//! - **Matroska/WebM** (EBML, [`crate::matroska`]): probe-level
//!   demux — container, track list (codec/language/flags/dims/
//!   rate), chapters and duration are real, and embedded text
//!   subtitle cues are extracted from Clusters
//!   ([`crate::matroska::extract_subtitle_cues`]); video/audio
//!   cluster payloads are not extracted into frames/samples
//!   and no enclosed video/audio codec decodes, which the info
//!   says plainly.
//!
//! Those are the remaining video gaps; see
//! `docs/MEDIA_VIDEO.md`.

use std::path::Path;

use render::image::Image;

use crate::decoder::{DecodeError, DecodeResult, Decoder, WavDecoder};
use crate::mp3::Mp3Index;

/// Hard caps so a corrupt header cannot force a giant allocation.
/// 8K UHD is 7680x4320; anything beyond is treated as corrupt.
const MAX_DIM: u32 = 16384;
const MAX_PIXELS: u64 = 7680 * 4320 * 2;

#[derive(Clone, Debug, PartialEq)]
pub struct VideoAudioInfo {
    /// Codec label, e.g. "MP3", "PCM", "AAC".
    pub codec: String,
    pub sample_rate: u32,
    pub channels: u16,
    /// True when [`VideoDecoder::audio_decoder`] can decode it.
    pub decodable: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct VideoInfo {
    /// "AVI", "MP4/MOV", "Matroska" or "WebM".
    pub container: &'static str,
    /// Human codec label, e.g. "Motion JPEG", "H.264".
    pub codec: String,
    /// Raw fourcc / sample-entry type as text.
    pub fourcc: String,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub duration_secs: f64,
    pub frame_count: usize,
    /// True when frames actually decode (intra codecs above).
    pub decodable: bool,
    pub unsupported_reason: Option<String>,
    pub audio: Option<VideoAudioInfo>,
    /// Full Matroska/WebM probe (track list, chapters, title)
    /// when the container is EBML; `None` for AVI/MP4. The
    /// scalar fields above mirror its primary video/audio
    /// tracks. Frame count stays 0: clusters are not indexed.
    pub matroska: Option<crate::matroska::MatroskaInfo>,
    /// Full MP4/M4A probe (brands, track list, metadata,
    /// chapters, layout) when the container is ISO-BMFF and
    /// the strict probe accepted it; `None` otherwise. The
    /// scalar fields above mirror its primary video/audio
    /// tracks where they overlap.
    pub mp4: Option<crate::mp4::Mp4Info>,
}

#[derive(Clone, Copy, Debug)]
struct FrameRef {
    offset: usize,
    len: usize,
    pts_secs: f64,
    keyframe: bool,
}

/// Pixel layout of the video stream, resolved at open time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PixFmt {
    Mjpeg,
    /// Uncompressed DIB: bits per pixel + palette present.
    Dib {
        bits: u16,
        top_down: bool,
    },
    Yuy2,
    Uyvy,
    Yvyu,
    I420,
    Yv12,
    Nv12,
    /// Demuxed/indexed only; payload is the codec label.
    Unsupported,
}

struct AudioTrack {
    info: VideoAudioInfo,
    /// AVI: WAVEFORMATEX bytes from `strf`. MP4: empty.
    wave_format: Vec<u8>,
    /// Concatenated audio chunk/sample payloads in stream order.
    data: Vec<u8>,
    /// AVI WAVE format tag, or 0 for MP4.
    wave_tag: u16,
}

pub struct VideoDecoder {
    data: Vec<u8>,
    info: VideoInfo,
    frames: Vec<FrameRef>,
    pix: PixFmt,
    /// AVI 8-bit palette (BGRA quads), when present.
    palette: Vec<[u8; 4]>,
    audio: Option<AudioTrack>,
}

impl VideoDecoder {
    pub fn info(&self) -> &VideoInfo {
        &self.info
    }

    pub fn frame_count(&self) -> usize {
        self.frames.len()
    }

    pub fn frame_pts(&self, index: usize) -> Option<f64> {
        self.frames.get(index).map(|f| f.pts_secs)
    }

    pub fn is_keyframe(&self, index: usize) -> bool {
        self.frames.get(index).map(|f| f.keyframe).unwrap_or(false)
    }

    /// Index of the frame to show at `secs` (last frame with
    /// pts <= secs, clamped into range).
    pub fn frame_at_time(&self, secs: f64) -> usize {
        if self.frames.is_empty() {
            return 0;
        }
        let secs = if secs.is_finite() { secs.max(0.0) } else { 0.0 };
        match self.frames.binary_search_by(|f| {
            f.pts_secs
                .partial_cmp(&secs)
                .unwrap_or(std::cmp::Ordering::Equal)
        }) {
            Ok(i) => i,
            Err(0) => 0,
            Err(i) => (i - 1).min(self.frames.len() - 1),
        }
    }

    /// Decode one frame to an ARGB8888 image.
    pub fn decode_frame(&self, index: usize) -> DecodeResult<Image> {
        let frame = self.frames.get(index).ok_or_else(|| {
            DecodeError::Invalid(format!(
                "video frame {index} out of range ({} frames)",
                self.frames.len()
            ))
        })?;
        if !self.info.decodable {
            return Err(DecodeError::Unsupported(
                self.info
                    .unsupported_reason
                    .clone()
                    .unwrap_or_else(|| format!("{} video decoding", self.info.codec)),
            ));
        }
        let payload = self
            .data
            .get(frame.offset..frame.offset + frame.len)
            .ok_or_else(|| DecodeError::Invalid("video frame past end of file".into()))?;
        let (w, h) = (self.info.width, self.info.height);
        match self.pix {
            PixFmt::Mjpeg => render::jpeg::decode_jpeg(payload)
                .map_err(|e| DecodeError::Invalid(format!("Motion JPEG frame {index}: {e:?}"))),
            PixFmt::Dib { bits, top_down } => {
                decode_dib(payload, w, h, bits, top_down, &self.palette)
            }
            PixFmt::Yuy2 => decode_packed422(payload, w, h, [0, 1, 2, 3]),
            PixFmt::Uyvy => decode_packed422(payload, w, h, [1, 0, 3, 2]),
            PixFmt::Yvyu => decode_packed422(payload, w, h, [0, 3, 2, 1]),
            PixFmt::I420 => decode_planar420(payload, w, h, false),
            PixFmt::Yv12 => decode_planar420(payload, w, h, true),
            PixFmt::Nv12 => decode_nv12(payload, w, h),
            PixFmt::Unsupported => Err(DecodeError::Unsupported(format!(
                "{} video decoding is not implemented yet",
                self.info.codec
            ))),
        }
    }

    pub fn decode_frame_at(&self, secs: f64) -> DecodeResult<(usize, Image)> {
        let index = self.frame_at_time(secs);
        Ok((index, self.decode_frame(index)?))
    }

    /// The audio track as a PCM [`Decoder`], when its codec is
    /// one the audio side decodes. `None` = no audio track, or
    /// an audio codec we do not decode (named in `info.audio`).
    pub fn audio_decoder(&self) -> Option<Box<dyn Decoder>> {
        let audio = self.audio.as_ref()?;
        if !audio.info.decodable {
            return None;
        }
        if audio.wave_tag == 0x0055 || audio.wave_tag == 0x0050 {
            // MPEG audio in AVI: chunks concatenate into a plain
            // MP3 stream (frame sync does the rest).
            return Mp3Index::new(audio.data.clone())
                .ok()
                .map(|d| Box::new(d) as Box<dyn Decoder>);
        }
        if audio.wave_format.len() >= 16 {
            // Wrap the strf WAVEFORMATEX + chunk payloads as a
            // WAV file in memory and reuse the WAV decoder
            // (PCM/float/laws/ADPCM all live there).
            let mut wav = Vec::with_capacity(44 + audio.wave_format.len() + audio.data.len());
            wav.extend_from_slice(b"RIFF");
            wav.extend_from_slice(&0u32.to_le_bytes());
            wav.extend_from_slice(b"WAVEfmt ");
            wav.extend_from_slice(&(audio.wave_format.len() as u32).to_le_bytes());
            wav.extend_from_slice(&audio.wave_format);
            if audio.wave_format.len() % 2 == 1 {
                wav.push(0);
            }
            wav.extend_from_slice(b"data");
            wav.extend_from_slice(&(audio.data.len() as u32).to_le_bytes());
            wav.extend_from_slice(&audio.data);
            return WavDecoder::new(std::io::Cursor::new(wav))
                .ok()
                .map(|d| Box::new(d) as Box<dyn Decoder>);
        }
        None
    }
}

/// Sniff and open a video file (AVI, MP4/MOV, Matroska/WebM)
/// from disk. The whole file is demuxed from memory, capped
/// at [`crate::bounded::MAX_VIDEO_FILE_BYTES`] and refusing
/// non-regular files; over-cap is an honest too-large error,
/// never a truncated demux.
pub fn open_video(path: &Path) -> DecodeResult<VideoDecoder> {
    let data = crate::bounded::read_file_capped(path, crate::bounded::MAX_VIDEO_FILE_BYTES)?;
    VideoDecoder::new(data)
}

/// Probe without keeping the decoder: container/codec/dims/fps/
/// duration/frame count + honest decodable flag.
pub fn probe_video(path: &Path) -> DecodeResult<VideoInfo> {
    Ok(open_video(path)?.info().clone())
}

/// True when the magic bytes look like a container we demux.
pub fn looks_like_video_container(head: &[u8]) -> bool {
    (head.len() >= 12 && &head[0..4] == b"RIFF" && &head[8..12] == b"AVI ")
        || (head.len() >= 8 && &head[4..8] == b"ftyp")
        || crate::matroska::looks_like_ebml(head)
}

impl VideoDecoder {
    pub fn new(data: Vec<u8>) -> DecodeResult<Self> {
        if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"AVI " {
            return parse_avi(data);
        }
        if data.len() >= 8 && &data[4..8] == b"ftyp" {
            return parse_mp4(data);
        }
        if crate::matroska::looks_like_ebml(&data) {
            return parse_matroska_video(data);
        }
        Err(DecodeError::Invalid(
            "not an AVI, MP4/MOV or Matroska/WebM video file".into(),
        ))
    }
}

/// Matroska/WebM: probe-level demux via [`crate::matroska`].
/// The scalar [`VideoInfo`] fields mirror the primary video
/// and audio tracks; no frames are indexed and nothing
/// decodes, which `unsupported_reason` states plainly.
fn parse_matroska_video(data: Vec<u8>) -> DecodeResult<VideoDecoder> {
    use crate::matroska::{DocType, MatroskaError};
    let mkv = crate::matroska::parse_matroska(&data).map_err(|e| match e {
        MatroskaError::Unsupported(m) => DecodeError::Unsupported(m),
        MatroskaError::Invalid(m) => DecodeError::Invalid(format!("Matroska/WebM demux: {m}")),
    })?;
    if mkv.tracks.is_empty() {
        return Err(DecodeError::Invalid(
            "Matroska/WebM file declares no tracks".into(),
        ));
    }
    let container = match mkv.doc_type {
        DocType::Matroska => "Matroska",
        DocType::WebM => "WebM",
    };
    let video = mkv.first_video_track();
    let (codec, fourcc, width, height, fps) = match video {
        Some(track) => {
            let (w, h) = track
                .video
                .map(|v| {
                    (
                        v.pixel_width.min(u32::MAX as u64) as u32,
                        v.pixel_height.min(u32::MAX as u64) as u32,
                    )
                })
                .unwrap_or((0, 0));
            (
                track.codec_label(),
                track.codec_id.clone(),
                w,
                h,
                track.fps().unwrap_or(0.0),
            )
        }
        None => ("no video track".to_string(), String::new(), 0, 0, 0.0),
    };
    let audio = mkv.first_audio_track().map(|track| VideoAudioInfo {
        codec: track.codec_label(),
        sample_rate: track
            .audio
            .map(|a| a.sampling_rate.round().clamp(0.0, u32::MAX as f64) as u32)
            .unwrap_or(0),
        channels: track
            .audio
            .map(|a| a.channels.min(u16::MAX as u64) as u16)
            .unwrap_or(0),
        // Audio cluster payloads are not extracted (only
        // embedded text subtitle cues are), so even a codec
        // the audio side decodes elsewhere is not decodable
        // from inside Matroska yet.
        decodable: false,
    });
    let reason = match video {
        Some(_) => format!(
            "{container} container demuxed at probe level ({} track(s)); \
             {codec} video decoding is not implemented yet \
             (embedded text subtitle cues are extracted)",
            mkv.tracks.len()
        ),
        None => format!(
            "{container} container demuxed at probe level ({} track(s), no video track); \
             video decoding is not implemented yet \
             (embedded text subtitle cues are extracted)",
            mkv.tracks.len()
        ),
    };
    let info = VideoInfo {
        container,
        codec,
        fourcc,
        width,
        height,
        fps,
        duration_secs: mkv.duration_secs.unwrap_or(0.0),
        frame_count: 0,
        decodable: false,
        unsupported_reason: Some(reason),
        audio,
        matroska: Some(mkv),
        mp4: None,
    };
    Ok(VideoDecoder {
        data,
        info,
        frames: Vec::new(),
        pix: PixFmt::Unsupported,
        palette: Vec::new(),
        audio: None,
    })
}

fn check_dims(w: u32, h: u32) -> DecodeResult<()> {
    if w == 0 || h == 0 || w > MAX_DIM || h > MAX_DIM || w as u64 * h as u64 > MAX_PIXELS {
        return Err(DecodeError::Invalid(format!(
            "implausible video dimensions {w}x{h}"
        )));
    }
    Ok(())
}

fn fourcc_text(b: &[u8]) -> String {
    b.iter()
        .map(|&c| {
            if (0x20..0x7f).contains(&c) {
                c as char
            } else {
                '.'
            }
        })
        .collect()
}

/// Map a video fourcc/sample-entry to (label, pixel format).
fn classify_video_codec(fourcc: &[u8; 4], dib_bits: u16, top_down: bool) -> (String, PixFmt) {
    let upper = [
        fourcc[0].to_ascii_uppercase(),
        fourcc[1].to_ascii_uppercase(),
        fourcc[2].to_ascii_uppercase(),
        fourcc[3].to_ascii_uppercase(),
    ];
    match &upper {
        b"MJPG" | b"JPEG" | b"MJPA" | b"MJPB" | b"AVRN" => ("Motion JPEG".into(), PixFmt::Mjpeg),
        b"YUY2" | b"YUYV" | b"V422" => ("YUY2 raw video".into(), PixFmt::Yuy2),
        b"UYVY" | b"2VUY" | b"Y422" => ("UYVY raw video".into(), PixFmt::Uyvy),
        b"YVYU" => ("YVYU raw video".into(), PixFmt::Yvyu),
        b"I420" | b"IYUV" => ("I420 raw video".into(), PixFmt::I420),
        b"YV12" => ("YV12 raw video".into(), PixFmt::Yv12),
        b"NV12" => ("NV12 raw video".into(), PixFmt::Nv12),
        [0, 0, 0, 0] | b"DIB " | b"RAW " | b"RGB " | b"RGBA" | b"BGRA" => (
            format!("Uncompressed RGB ({dib_bits}-bit)"),
            PixFmt::Dib {
                bits: dib_bits,
                top_down,
            },
        ),
        b"AVC1" | b"AVC3" | b"H264" | b"X264" => ("H.264".into(), PixFmt::Unsupported),
        b"HEV1" | b"HVC1" | b"H265" => ("HEVC/H.265".into(), PixFmt::Unsupported),
        b"VP08" | b"VP80" => ("VP8".into(), PixFmt::Unsupported),
        b"VP09" | b"VP90" => ("VP9".into(), PixFmt::Unsupported),
        b"AV01" => ("AV1".into(), PixFmt::Unsupported),
        b"MP4V" | b"DIVX" | b"DX50" | b"XVID" | b"FMP4" | b"MPG4" => {
            ("MPEG-4 Part 2".into(), PixFmt::Unsupported)
        }
        b"THEO" => ("Theora".into(), PixFmt::Unsupported),
        b"WMV3" | b"VC-1" | b"WVC1" => ("VC-1/WMV".into(), PixFmt::Unsupported),
        b"MPG1" | b"MPG2" | b"MPEG" => ("MPEG-1/2 video".into(), PixFmt::Unsupported),
        b"PNG " => ("PNG frames".into(), PixFmt::Unsupported),
        b"HAP " | b"HAPA" | b"HAPQ" => ("Hap".into(), PixFmt::Unsupported),
        b"CFHD" => ("CineForm".into(), PixFmt::Unsupported),
        b"APCH" | b"APCN" | b"APCS" | b"APCO" | b"AP4H" => {
            ("Apple ProRes".into(), PixFmt::Unsupported)
        }
        _ => (
            format!("{} video", fourcc_text(fourcc)),
            PixFmt::Unsupported,
        ),
    }
}

fn unsupported_reason(codec: &str, fourcc: &str) -> Option<String> {
    Some(format!(
        "{codec} ({fourcc}) frames are demuxed/indexed only; \
         inter-frame video decoding is not implemented yet \
         (Motion JPEG and raw video decode)"
    ))
}

// ------------------------------------------------------------------
// Pixel conversion
// ------------------------------------------------------------------

/// BT.601 limited-range YUV -> ARGB8888.
fn yuv_to_argb(y: u8, u: u8, v: u8) -> u32 {
    let y = (y as f32 - 16.0) * 1.164;
    let u = u as f32 - 128.0;
    let v = v as f32 - 128.0;
    let r = (y + 1.596 * v).clamp(0.0, 255.0) as u32;
    let g = (y - 0.813 * v - 0.391 * u).clamp(0.0, 255.0) as u32;
    let b = (y + 2.018 * u).clamp(0.0, 255.0) as u32;
    0xFF00_0000 | (r << 16) | (g << 8) | b
}

/// Packed 4:2:2: `order` gives the byte offsets of [Y0,U,Y1,V]
/// inside each 4-byte macropixel.
fn decode_packed422(data: &[u8], w: u32, h: u32, order: [usize; 4]) -> DecodeResult<Image> {
    let (w, h) = (w as usize, h as usize);
    let row_bytes = w.div_ceil(2) * 4;
    if data.len() < row_bytes * h {
        return Err(DecodeError::Invalid(format!(
            "packed 4:2:2 frame truncated: {} bytes for {w}x{h}",
            data.len()
        )));
    }
    let mut pixels = vec![0u32; w * h];
    for row in 0..h {
        let src = &data[row * row_bytes..];
        for pair in 0..w.div_ceil(2) {
            let m = &src[pair * 4..pair * 4 + 4];
            let (y0, u, y1, v) = (m[order[0]], m[order[1]], m[order[2]], m[order[3]]);
            pixels[row * w + pair * 2] = yuv_to_argb(y0, u, v);
            if pair * 2 + 1 < w {
                pixels[row * w + pair * 2 + 1] = yuv_to_argb(y1, u, v);
            }
        }
    }
    Ok(Image::new(w as u32, h as u32, pixels))
}

fn decode_planar420(data: &[u8], w: u32, h: u32, swap_uv: bool) -> DecodeResult<Image> {
    let (w, h) = (w as usize, h as usize);
    let (cw, ch) = (w.div_ceil(2), h.div_ceil(2));
    let y_len = w * h;
    let c_len = cw * ch;
    if data.len() < y_len + 2 * c_len {
        return Err(DecodeError::Invalid(format!(
            "planar 4:2:0 frame truncated: {} bytes for {w}x{h}",
            data.len()
        )));
    }
    let y_plane = &data[..y_len];
    let (u_plane, v_plane) = if swap_uv {
        (
            &data[y_len + c_len..y_len + 2 * c_len],
            &data[y_len..y_len + c_len],
        )
    } else {
        (
            &data[y_len..y_len + c_len],
            &data[y_len + c_len..y_len + 2 * c_len],
        )
    };
    let mut pixels = vec![0u32; w * h];
    for row in 0..h {
        for col in 0..w {
            let ci = (row / 2) * cw + col / 2;
            pixels[row * w + col] = yuv_to_argb(y_plane[row * w + col], u_plane[ci], v_plane[ci]);
        }
    }
    Ok(Image::new(w as u32, h as u32, pixels))
}

fn decode_nv12(data: &[u8], w: u32, h: u32) -> DecodeResult<Image> {
    let (w, h) = (w as usize, h as usize);
    let y_len = w * h;
    let uv_rows = h.div_ceil(2);
    if data.len() < y_len + w.div_ceil(2) * 2 * uv_rows {
        return Err(DecodeError::Invalid(format!(
            "NV12 frame truncated: {} bytes for {w}x{h}",
            data.len()
        )));
    }
    let uv = &data[y_len..];
    let uv_stride = w.div_ceil(2) * 2;
    let mut pixels = vec![0u32; w * h];
    for row in 0..h {
        for col in 0..w {
            let ci = (row / 2) * uv_stride + (col / 2) * 2;
            pixels[row * w + col] = yuv_to_argb(data[row * w + col], uv[ci], uv[ci + 1]);
        }
    }
    Ok(Image::new(w as u32, h as u32, pixels))
}

fn decode_dib(
    data: &[u8],
    w: u32,
    h: u32,
    bits: u16,
    top_down: bool,
    palette: &[[u8; 4]],
) -> DecodeResult<Image> {
    let (w, h) = (w as usize, h as usize);
    // DIB rows are padded to a 4-byte boundary.
    let row_bytes = (w * bits as usize).div_ceil(32) * 4;
    if data.len() < row_bytes * h {
        return Err(DecodeError::Invalid(format!(
            "uncompressed frame truncated: {} bytes for {w}x{h} at {bits} bpp",
            data.len()
        )));
    }
    let mut pixels = vec![0u32; w * h];
    for row in 0..h {
        let src_row = if top_down { row } else { h - 1 - row };
        let src = &data[src_row * row_bytes..];
        for col in 0..w {
            pixels[row * w + col] = match bits {
                32 => {
                    let p = &src[col * 4..col * 4 + 4];
                    0xFF00_0000 | ((p[2] as u32) << 16) | ((p[1] as u32) << 8) | p[0] as u32
                }
                24 => {
                    let p = &src[col * 3..col * 3 + 3];
                    0xFF00_0000 | ((p[2] as u32) << 16) | ((p[1] as u32) << 8) | p[0] as u32
                }
                16 => {
                    let v = u16::from_le_bytes([src[col * 2], src[col * 2 + 1]]) as u32;
                    // BI_RGB 16-bit defaults to 5-5-5.
                    let r = ((v >> 10) & 0x1F) * 255 / 31;
                    let g = ((v >> 5) & 0x1F) * 255 / 31;
                    let b = (v & 0x1F) * 255 / 31;
                    0xFF00_0000 | (r << 16) | (g << 8) | b
                }
                8 => {
                    let idx = src[col] as usize;
                    match palette.get(idx) {
                        Some(&[b, g, r, _]) => {
                            0xFF00_0000 | ((r as u32) << 16) | ((g as u32) << 8) | b as u32
                        }
                        None => {
                            let g = idx as u32;
                            0xFF00_0000 | (g << 16) | (g << 8) | g
                        }
                    }
                }
                other => {
                    return Err(DecodeError::Unsupported(format!(
                        "uncompressed {other}-bit video"
                    )))
                }
            };
        }
    }
    Ok(Image::new(w as u32, h as u32, pixels))
}

// ------------------------------------------------------------------
// AVI
// ------------------------------------------------------------------

fn le16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}
fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}
fn be32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

#[derive(Default)]
struct AviStream {
    kind: [u8; 4], // vids / auds / txts
    handler: [u8; 4],
    scale: u32,
    rate: u32,
    length: u32,
    strf: Vec<u8>,
}

fn parse_avi(data: Vec<u8>) -> DecodeResult<VideoDecoder> {
    let mut streams: Vec<AviStream> = Vec::new();
    let mut frames: Vec<FrameRef> = Vec::new();
    // Audio chunks per stream index, concatenated in order.
    let mut audio_data: Vec<Vec<u8>> = Vec::new();
    let mut avih_dims = (0u32, 0u32);

    // Walk top-level RIFF segments (AVI + OpenDML AVIX...).
    let mut seg = 0usize;
    while seg + 12 <= data.len() && &data[seg..seg + 4] == b"RIFF" {
        let seg_size = le32(&data[seg + 4..seg + 8]) as usize;
        let seg_end = (seg + 8 + seg_size).min(data.len());
        let form = &data[seg + 8..seg + 12];
        if form != b"AVI " && form != b"AVIX" {
            break;
        }
        walk_avi_chunks(
            &data,
            seg + 12,
            seg_end,
            &mut streams,
            &mut frames,
            &mut audio_data,
            &mut avih_dims,
            0,
        );
        if seg_size == 0 {
            break;
        }
        seg += 8 + seg_size + (seg_size & 1);
    }

    let video_idx = streams
        .iter()
        .position(|s| &s.kind == b"vids")
        .ok_or_else(|| DecodeError::Invalid("AVI has no video stream".into()))?;
    let vstream = &streams[video_idx];
    // BITMAPINFOHEADER in strf: size(4) width(4) height(4)
    // planes(2) bitcount(2) compression(4) ...
    let (mut width, mut height, mut bits, mut fourcc, mut top_down, mut palette) = (
        avih_dims.0,
        avih_dims.1,
        24u16,
        vstream.handler,
        false,
        Vec::new(),
    );
    if vstream.strf.len() >= 40 {
        let s = &vstream.strf;
        width = le32(&s[4..8]);
        let raw_h = le32(&s[8..12]) as i32;
        top_down = raw_h < 0;
        height = raw_h.unsigned_abs();
        bits = le16(&s[14..16]);
        fourcc = [s[16], s[17], s[18], s[19]];
        if bits == 8 && s.len() > 40 {
            let colors = if s.len() >= 36 && le32(&s[32..36]) > 0 {
                le32(&s[32..36]) as usize
            } else {
                256
            };
            for i in 0..colors.min(256) {
                if let Some(q) = s.get(40 + i * 4..40 + i * 4 + 4) {
                    palette.push([q[0], q[1], q[2], q[3]]);
                }
            }
        }
    }
    check_dims(width, height)?;
    // Frames were collected for every stream; keep the video
    // stream's (chunk ids encode the stream number, filtered in
    // the walk by suffix, but a second video stream would mix).
    // The walk tagged frames with pts = stream index placeholder;
    // filter now that we know the video stream index.
    frames.retain(|f| f.pts_secs == video_idx as f64);
    if frames.is_empty() {
        return Err(DecodeError::Invalid(
            "AVI video stream has no frames in movi".into(),
        ));
    }
    let fps = if vstream.scale > 0 && vstream.rate > 0 {
        vstream.rate as f64 / vstream.scale as f64
    } else {
        0.0
    };
    for (i, f) in frames.iter_mut().enumerate() {
        f.pts_secs = if fps > 0.0 { i as f64 / fps } else { i as f64 };
    }
    let duration = if fps > 0.0 {
        frames.len() as f64 / fps
    } else {
        0.0
    };
    let (codec, pix) = classify_video_codec(&fourcc, bits, top_down);
    let decodable = pix != PixFmt::Unsupported;
    let fourcc_s = fourcc_text(&fourcc);

    // First audio stream, if any.
    let mut audio = None;
    if let Some((ai, astream)) = streams.iter().enumerate().find(|(_, s)| &s.kind == b"auds") {
        let tag = if astream.strf.len() >= 2 {
            le16(&astream.strf[0..2])
        } else {
            0
        };
        let channels = if astream.strf.len() >= 4 {
            le16(&astream.strf[2..4])
        } else {
            0
        };
        let sample_rate = if astream.strf.len() >= 8 {
            le32(&astream.strf[4..8])
        } else {
            0
        };
        let (label, dec) = wave_tag_label(tag);
        audio = Some(AudioTrack {
            info: VideoAudioInfo {
                codec: label,
                sample_rate,
                channels,
                decodable: dec,
            },
            wave_format: astream.strf.clone(),
            data: audio_data.get(ai).cloned().unwrap_or_default(),
            wave_tag: tag,
        });
    }

    let info = VideoInfo {
        container: "AVI",
        codec: codec.clone(),
        fourcc: fourcc_s.clone(),
        width,
        height,
        fps,
        duration_secs: duration,
        frame_count: frames.len(),
        decodable,
        unsupported_reason: if decodable {
            None
        } else {
            unsupported_reason(&codec, &fourcc_s)
        },
        audio: audio.as_ref().map(|a| a.info.clone()),
        matroska: None,
        mp4: None,
    };
    Ok(VideoDecoder {
        data,
        info,
        frames,
        pix,
        palette,
        audio,
    })
}

fn wave_tag_label(tag: u16) -> (String, bool) {
    match tag {
        0x0001 => ("PCM".into(), true),
        0x0003 => ("IEEE float PCM".into(), true),
        0x0006 => ("A-law".into(), true),
        0x0007 => ("mu-law".into(), true),
        0x0002 => ("MS ADPCM".into(), true),
        0x0011 => ("IMA ADPCM".into(), true),
        0x0055 | 0x0050 => ("MP3".into(), true),
        0x00FF | 0x1610 => ("AAC".into(), false),
        0x2000 => ("AC-3".into(), false),
        0x2001 => ("DTS".into(), false),
        0x0161 | 0x0162 | 0x0163 => ("WMA".into(), false),
        0xF1AC => ("FLAC".into(), false),
        0xFFFE => ("PCM (extensible)".into(), true),
        other => (format!("WAVE tag 0x{other:04X}"), false),
    }
}

/// Recursive AVI chunk walk. Collects stream headers, video
/// frame refs (pts placeholder = stream index), audio payloads.
#[allow(clippy::too_many_arguments)]
fn walk_avi_chunks(
    data: &[u8],
    mut pos: usize,
    end: usize,
    streams: &mut Vec<AviStream>,
    frames: &mut Vec<FrameRef>,
    audio_data: &mut Vec<Vec<u8>>,
    avih_dims: &mut (u32, u32),
    depth: usize,
) {
    if depth > 8 {
        return;
    }
    while pos + 8 <= end && pos + 8 <= data.len() {
        let id = [data[pos], data[pos + 1], data[pos + 2], data[pos + 3]];
        let size = le32(&data[pos + 4..pos + 8]) as usize;
        let body = pos + 8;
        let body_end = (body + size).min(data.len()).min(end.max(body));
        match &id {
            b"LIST" if body + 4 <= data.len() => {
                let list_type = &data[body..body + 4];
                if list_type == b"strl" {
                    streams.push(AviStream::default());
                    audio_data.push(Vec::new());
                }
                walk_avi_chunks(
                    data,
                    body + 4,
                    body_end,
                    streams,
                    frames,
                    audio_data,
                    avih_dims,
                    depth + 1,
                );
            }
            b"avih" if body_end - body >= 40 => {
                avih_dims.0 = le32(&data[body + 32..body + 36]);
                avih_dims.1 = le32(&data[body + 36..body + 40]);
            }
            b"strh" if body_end - body >= 32 => {
                if let Some(s) = streams.last_mut() {
                    s.kind = [data[body], data[body + 1], data[body + 2], data[body + 3]];
                    s.handler = [
                        data[body + 4],
                        data[body + 5],
                        data[body + 6],
                        data[body + 7],
                    ];
                    s.scale = le32(&data[body + 20..body + 24]);
                    s.rate = le32(&data[body + 24..body + 28]);
                    s.length = le32(&data[body + 32..body + 36]);
                }
            }
            b"strf" => {
                if let Some(s) = streams.last_mut() {
                    s.strf = data[body..body_end].to_vec();
                }
            }
            _ => {
                // Media chunks: two decimal digits + dc/db/wb/tx.
                let stream_no = if id[0].is_ascii_digit() && id[1].is_ascii_digit() {
                    Some(((id[0] - b'0') * 10 + (id[1] - b'0')) as usize)
                } else {
                    None
                };
                if let Some(sn) = stream_no {
                    match &id[2..4] {
                        b"dc" | b"db" => {
                            if size > 0 {
                                frames.push(FrameRef {
                                    offset: body,
                                    len: body_end - body,
                                    pts_secs: sn as f64, // placeholder
                                    keyframe: &id[2..4] == b"db",
                                });
                            }
                        }
                        b"wb" => {
                            while audio_data.len() <= sn {
                                audio_data.push(Vec::new());
                            }
                            audio_data[sn].extend_from_slice(&data[body..body_end]);
                        }
                        _ => {}
                    }
                }
            }
        }
        // Zero-size chunks (dropped frames) still advance past
        // their header, so the walk always makes progress.
        pos = body + size + (size & 1);
    }
}

// ------------------------------------------------------------------
// MP4 / MOV
// ------------------------------------------------------------------

struct Mp4Track {
    handler: [u8; 4],
    timescale: u32,
    duration: u64,
    width: u32,
    height: u32,
    entry_type: [u8; 4],
    /// Audio sample entry fields.
    channels: u16,
    sample_rate: u32,
    /// (count, delta) runs.
    stts: Vec<(u32, u32)>,
    sample_sizes: Vec<u32>,
    /// (first_chunk, samples_per_chunk, sample_description)
    stsc: Vec<(u32, u32, u32)>,
    chunk_offsets: Vec<u64>,
    sync_samples: Vec<u32>,
}

impl Mp4Track {
    fn new() -> Self {
        Self {
            handler: [0; 4],
            timescale: 0,
            duration: 0,
            width: 0,
            height: 0,
            entry_type: [0; 4],
            channels: 0,
            sample_rate: 0,
            stts: Vec::new(),
            sample_sizes: Vec::new(),
            stsc: Vec::new(),
            chunk_offsets: Vec::new(),
            sync_samples: Vec::new(),
        }
    }

    /// Expand the sample table into frame refs.
    fn sample_refs(&self, file_len: usize) -> Vec<FrameRef> {
        let mut refs = Vec::with_capacity(self.sample_sizes.len());
        // Timestamps from stts runs (decode order = presentation
        // order for the intra codecs we decode; ctts offsets are
        // not applied — noted in docs/MEDIA_VIDEO.md).
        let mut pts_units: Vec<u64> = Vec::with_capacity(self.sample_sizes.len());
        let mut t: u64 = 0;
        for &(count, delta) in &self.stts {
            for _ in 0..count {
                pts_units.push(t);
                t += delta as u64;
            }
        }
        let timescale = if self.timescale > 0 {
            self.timescale as f64
        } else {
            1.0
        };
        let mut sample = 0usize;
        for (chunk_idx, &chunk_off) in self.chunk_offsets.iter().enumerate() {
            // Samples per chunk from the stsc run covering it.
            let chunk_no = chunk_idx as u32 + 1;
            let mut per_chunk = 1u32;
            for &(first, per, _) in &self.stsc {
                if first <= chunk_no {
                    per_chunk = per;
                } else {
                    break;
                }
            }
            let mut off = chunk_off as usize;
            for _ in 0..per_chunk {
                if sample >= self.sample_sizes.len() {
                    break;
                }
                let len = self.sample_sizes[sample] as usize;
                if off + len <= file_len && len > 0 {
                    refs.push(FrameRef {
                        offset: off,
                        len,
                        pts_secs: pts_units.get(sample).copied().unwrap_or(0) as f64 / timescale,
                        keyframe: self.sync_samples.is_empty()
                            || self.sync_samples.contains(&(sample as u32 + 1)),
                    });
                }
                off += len;
                sample += 1;
            }
        }
        refs
    }
}

/// Iterate boxes in `data[start..end]`, calling `f(type, body_start, body_end)`.
fn walk_boxes(data: &[u8], mut pos: usize, end: usize, f: &mut impl FnMut(&[u8; 4], usize, usize)) {
    while pos + 8 <= end && pos + 8 <= data.len() {
        let size32 = be32(&data[pos..pos + 4]) as u64;
        let typ = [data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]];
        let (header, size) = if size32 == 1 {
            if pos + 16 > data.len() {
                break;
            }
            let hi = be32(&data[pos + 8..pos + 12]) as u64;
            let lo = be32(&data[pos + 12..pos + 16]) as u64;
            (16usize, (hi << 32) | lo)
        } else if size32 == 0 {
            (8usize, (end - pos) as u64)
        } else {
            (8usize, size32)
        };
        if size < header as u64 {
            break;
        }
        let body_start = pos + header;
        let body_end = (pos + size as usize)
            .min(data.len())
            .min(end.max(body_start));
        f(&typ, body_start, body_end);
        pos += size as usize;
    }
}

fn parse_mp4(data: Vec<u8>) -> DecodeResult<VideoDecoder> {
    let mut tracks: Vec<Mp4Track> = Vec::new();
    let mut movie_duration = 0f64;
    walk_boxes(&data, 0, data.len(), &mut |typ, start, end| {
        if typ == b"moov" {
            walk_boxes(&data, start, end, &mut |typ, start, end| match typ {
                b"mvhd" if end - start >= 20 => {
                    let version = data[start];
                    let (timescale, duration) = if version == 1 && end - start >= 32 {
                        let ts = be32(&data[start + 20..start + 24]) as f64;
                        let hi = be32(&data[start + 24..start + 28]) as u64;
                        let lo = be32(&data[start + 28..start + 32]) as u64;
                        (ts, ((hi << 32) | lo) as f64)
                    } else {
                        (
                            be32(&data[start + 12..start + 16]) as f64,
                            be32(&data[start + 16..start + 20]) as f64,
                        )
                    };
                    if timescale > 0.0 {
                        movie_duration = duration / timescale;
                    }
                }
                b"trak" => {
                    let mut track = Mp4Track::new();
                    parse_trak(&data, start, end, &mut track);
                    tracks.push(track);
                }
                _ => {}
            });
        }
    });

    // Strict metadata probe alongside the sample index;
    // `None` only when the probe refused a file the lenient
    // index walk accepted.
    let probe = crate::mp4::parse_mp4(&data).ok();
    let vtrack = tracks
        .iter()
        .find(|t| &t.handler == b"vide")
        .ok_or_else(|| {
            let detail = probe
                .as_ref()
                .and_then(|info| info.first_audio_track())
                .map(|audio| {
                    format!(
                        " (audio-only {}: {})",
                        probe
                            .as_ref()
                            .map(|info| info.container_label())
                            .unwrap_or_default(),
                        audio.codec_label
                    )
                })
                .unwrap_or_default();
            DecodeError::Invalid(format!("MP4/MOV has no video track{detail}"))
        })?;
    check_dims(vtrack.width, vtrack.height)?;
    let frames = vtrack.sample_refs(data.len());
    if frames.is_empty() {
        return Err(DecodeError::Invalid(
            "MP4/MOV video track has no samples".into(),
        ));
    }
    let duration = if movie_duration > 0.0 {
        movie_duration
    } else if vtrack.timescale > 0 {
        vtrack.duration as f64 / vtrack.timescale as f64
    } else {
        frames.last().map(|f| f.pts_secs).unwrap_or(0.0)
    };
    let fps = if duration > 0.0 {
        frames.len() as f64 / duration
    } else {
        0.0
    };
    // MP4 rawvideo sample entries carry the pixel format as the
    // entry type itself (yuv2/2vuy/raw ); DIB-style entries do
    // not occur, so bits default to 24 for `raw `.
    let (codec, pix) = classify_video_codec(&vtrack.entry_type, 24, true);
    let decodable = pix != PixFmt::Unsupported;
    let fourcc_s = fourcc_text(&vtrack.entry_type);

    let mut audio = None;
    if let Some(atrack) = tracks.iter().find(|t| &t.handler == b"soun") {
        let (label, dec) = match &atrack.entry_type {
            b"mp4a" => ("AAC".to_string(), false),
            b".mp3" | b"mp3 " => ("MP3".to_string(), true),
            b"alac" => ("Apple Lossless".to_string(), false),
            b"Opus" => ("Opus".to_string(), false),
            b"fLaC" => ("FLAC".to_string(), false),
            b"sowt" | b"twos" | b"in24" | b"in32" | b"fl32" | b"fl64" => ("PCM".to_string(), false),
            other => (format!("{} audio", fourcc_text(other)), false),
        };
        // Prefer the probe's resolved label/rate/channels
        // (esds wins over sample-entry placeholders).
        let (label, sample_rate, channels) =
            match probe.as_ref().and_then(|info| info.first_audio_track()) {
                Some(track) => (
                    track.codec_label.clone(),
                    track.audio.as_ref().map(|a| a.sample_rate).unwrap_or(0),
                    track.audio.as_ref().map(|a| a.channels).unwrap_or(0),
                ),
                None => (label, atrack.sample_rate, atrack.channels),
            };
        // MP3-in-MP4: concatenate samples into an MP3 stream.
        let payload = if dec {
            let mut buf = Vec::new();
            for r in atrack.sample_refs(data.len()) {
                buf.extend_from_slice(&data[r.offset..r.offset + r.len]);
            }
            buf
        } else {
            Vec::new()
        };
        audio = Some(AudioTrack {
            info: VideoAudioInfo {
                codec: label,
                sample_rate,
                channels,
                decodable: dec,
            },
            wave_format: Vec::new(),
            data: payload,
            // Route through the MP3 branch of audio_decoder().
            wave_tag: if dec { 0x0055 } else { 0 },
        });
    }

    let info = VideoInfo {
        container: "MP4/MOV",
        codec: codec.clone(),
        fourcc: fourcc_s.clone(),
        width: vtrack.width,
        height: vtrack.height,
        fps,
        duration_secs: duration,
        frame_count: frames.len(),
        decodable,
        unsupported_reason: if decodable {
            None
        } else {
            unsupported_reason(&codec, &fourcc_s)
        },
        audio: audio.as_ref().map(|a| a.info.clone()),
        matroska: None,
        mp4: probe,
    };
    Ok(VideoDecoder {
        data,
        info,
        frames,
        pix,
        palette: Vec::new(),
        audio,
    })
}

fn parse_trak(data: &[u8], start: usize, end: usize, track: &mut Mp4Track) {
    walk_boxes(data, start, end, &mut |typ, start, end| match typ {
        b"tkhd" if end - start >= 8 => {
            // Width/height are the last 8 bytes (16.16 fixed).
            if end - start >= 8 {
                track.width = be32(&data[end - 8..end - 4]) >> 16;
                track.height = be32(&data[end - 4..end]) >> 16;
            }
        }
        b"mdia" => {
            walk_boxes(data, start, end, &mut |typ, start, end| match typ {
                b"mdhd" if end - start >= 20 => {
                    let version = data[start];
                    if version == 1 && end - start >= 32 {
                        track.timescale = be32(&data[start + 20..start + 24]);
                        let hi = be32(&data[start + 24..start + 28]) as u64;
                        let lo = be32(&data[start + 28..start + 32]) as u64;
                        track.duration = (hi << 32) | lo;
                    } else {
                        track.timescale = be32(&data[start + 12..start + 16]);
                        track.duration = be32(&data[start + 16..start + 20]) as u64;
                    }
                }
                b"hdlr" if end - start >= 12 => {
                    track.handler = [
                        data[start + 8],
                        data[start + 9],
                        data[start + 10],
                        data[start + 11],
                    ];
                }
                b"minf" => {
                    walk_boxes(data, start, end, &mut |typ, start, end| {
                        if typ == b"stbl" {
                            parse_stbl(data, start, end, track);
                        }
                    });
                }
                _ => {}
            });
        }
        _ => {}
    });
}

fn parse_stbl(data: &[u8], start: usize, end: usize, track: &mut Mp4Track) {
    walk_boxes(data, start, end, &mut |typ, start, end| match typ {
        b"stsd" if end - start >= 16 => {
            // version/flags(4) entry_count(4) then first entry:
            // size(4) type(4) reserved(6) data_ref(2) ...
            let entry = start + 8;
            if entry + 8 <= end {
                track.entry_type = [
                    data[entry + 4],
                    data[entry + 5],
                    data[entry + 6],
                    data[entry + 7],
                ];
                let body = entry + 8;
                if &track.handler == b"vide" && body + 32 <= end {
                    // VisualSampleEntry: pre_defined(2) reserved(2)
                    // pre_defined[3](12) width(2) height(2) ...
                    let w = u16::from_be_bytes([data[body + 24], data[body + 25]]) as u32;
                    let h = u16::from_be_bytes([data[body + 26], data[body + 27]]) as u32;
                    if w > 0 && h > 0 {
                        track.width = w;
                        track.height = h;
                    }
                }
                if &track.handler == b"soun" && body + 28 <= end {
                    // AudioSampleEntry v0: reserved(8) channelcount(2)
                    // samplesize(2) pre_defined(2) reserved(2)
                    // samplerate(4, 16.16)
                    track.channels = u16::from_be_bytes([data[body + 8], data[body + 9]]);
                    track.sample_rate = be32(&data[body + 24..body + 28]) >> 16;
                }
            }
        }
        b"stts" if end - start >= 8 => {
            let count = be32(&data[start + 4..start + 8]) as usize;
            for i in 0..count {
                let off = start + 8 + i * 8;
                if off + 8 > end {
                    break;
                }
                track
                    .stts
                    .push((be32(&data[off..off + 4]), be32(&data[off + 4..off + 8])));
            }
        }
        b"stsz" if end - start >= 12 => {
            let sample_size = be32(&data[start + 4..start + 8]);
            let count = be32(&data[start + 8..start + 12]) as usize;
            if sample_size > 0 {
                track.sample_sizes = vec![sample_size; count.min(10_000_000)];
            } else {
                for i in 0..count.min(10_000_000) {
                    let off = start + 12 + i * 4;
                    if off + 4 > end {
                        break;
                    }
                    track.sample_sizes.push(be32(&data[off..off + 4]));
                }
            }
        }
        b"stsc" if end - start >= 8 => {
            let count = be32(&data[start + 4..start + 8]) as usize;
            for i in 0..count {
                let off = start + 8 + i * 12;
                if off + 12 > end {
                    break;
                }
                track.stsc.push((
                    be32(&data[off..off + 4]),
                    be32(&data[off + 4..off + 8]),
                    be32(&data[off + 8..off + 12]),
                ));
            }
        }
        b"stco" if end - start >= 8 => {
            let count = be32(&data[start + 4..start + 8]) as usize;
            for i in 0..count {
                let off = start + 8 + i * 4;
                if off + 4 > end {
                    break;
                }
                track.chunk_offsets.push(be32(&data[off..off + 4]) as u64);
            }
        }
        b"co64" if end - start >= 8 => {
            let count = be32(&data[start + 4..start + 8]) as usize;
            for i in 0..count {
                let off = start + 8 + i * 8;
                if off + 8 > end {
                    break;
                }
                let hi = be32(&data[off..off + 4]) as u64;
                let lo = be32(&data[off + 4..off + 8]) as u64;
                track.chunk_offsets.push((hi << 32) | lo);
            }
        }
        b"stss" if end - start >= 8 => {
            let count = be32(&data[start + 4..start + 8]) as usize;
            for i in 0..count {
                let off = start + 8 + i * 4;
                if off + 4 > end {
                    break;
                }
                track.sync_samples.push(be32(&data[off..off + 4]));
            }
        }
        _ => {}
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(id);
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
        if body.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    fn list(typ: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut inner = typ.to_vec();
        inner.extend_from_slice(body);
        chunk(b"LIST", &inner)
    }

    /// Synthetic AVI: 4x2 YUY2 video at 10 fps, 3 frames of a
    /// known color, plus a PCM audio stream.
    fn synthetic_avi() -> Vec<u8> {
        // YUY2 macropixel: Y0=76 U=85 Y1=76 V=255 ~ red (BT.601).
        let frame: Vec<u8> = [76u8, 85, 76, 255].repeat(2 * 2);
        let mut strh_v = vec![0u8; 56];
        strh_v[0..4].copy_from_slice(b"vids");
        strh_v[4..8].copy_from_slice(b"YUY2");
        strh_v[20..24].copy_from_slice(&1u32.to_le_bytes()); // scale
        strh_v[24..28].copy_from_slice(&10u32.to_le_bytes()); // rate
        strh_v[32..36].copy_from_slice(&3u32.to_le_bytes()); // length
        let mut strf_v = vec![0u8; 40];
        strf_v[0..4].copy_from_slice(&40u32.to_le_bytes());
        strf_v[4..8].copy_from_slice(&4u32.to_le_bytes());
        strf_v[8..12].copy_from_slice(&2u32.to_le_bytes());
        strf_v[12..14].copy_from_slice(&1u16.to_le_bytes());
        strf_v[14..16].copy_from_slice(&16u16.to_le_bytes());
        strf_v[16..20].copy_from_slice(b"YUY2");
        let strl_v = list(
            b"strl",
            &[chunk(b"strh", &strh_v), chunk(b"strf", &strf_v)].concat(),
        );
        let mut strh_a = vec![0u8; 56];
        strh_a[0..4].copy_from_slice(b"auds");
        strh_a[20..24].copy_from_slice(&2u32.to_le_bytes());
        strh_a[24..28].copy_from_slice(&44100u32.to_le_bytes());
        let mut strf_a = vec![0u8; 18];
        strf_a[0..2].copy_from_slice(&1u16.to_le_bytes()); // PCM
        strf_a[2..4].copy_from_slice(&1u16.to_le_bytes()); // mono
        strf_a[4..8].copy_from_slice(&44100u32.to_le_bytes());
        strf_a[8..12].copy_from_slice(&88200u32.to_le_bytes());
        strf_a[12..14].copy_from_slice(&2u16.to_le_bytes());
        strf_a[14..16].copy_from_slice(&16u16.to_le_bytes());
        let strl_a = list(
            b"strl",
            &[chunk(b"strh", &strh_a), chunk(b"strf", &strf_a)].concat(),
        );
        let mut avih = vec![0u8; 56];
        avih[32..36].copy_from_slice(&4u32.to_le_bytes());
        avih[36..40].copy_from_slice(&2u32.to_le_bytes());
        let hdrl = list(b"hdrl", &[chunk(b"avih", &avih), strl_v, strl_a].concat());
        let pcm: Vec<u8> = [0i16, 16384, -16384, 8192]
            .iter()
            .flat_map(|s| s.to_le_bytes())
            .collect();
        let movi = list(
            b"movi",
            &[
                chunk(b"00dc", &frame),
                chunk(b"01wb", &pcm),
                chunk(b"00dc", &frame),
                chunk(b"00dc", &frame),
            ]
            .concat(),
        );
        let body = [hdrl, movi].concat();
        let mut out = Vec::new();
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&((body.len() + 4) as u32).to_le_bytes());
        out.extend_from_slice(b"AVI ");
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn avi_yuy2_frames_and_pcm_audio() {
        let dec = VideoDecoder::new(synthetic_avi()).unwrap();
        let info = dec.info();
        assert_eq!(info.container, "AVI");
        assert_eq!((info.width, info.height), (4, 2));
        assert_eq!(info.frame_count, 3);
        assert!((info.fps - 10.0).abs() < 1e-9);
        assert!((info.duration_secs - 0.3).abs() < 1e-9);
        assert!(info.decodable, "{:?}", info.unsupported_reason);
        let img = dec.decode_frame(1).unwrap();
        assert_eq!((img.width, img.height), (4, 2));
        // BT.601 red: R high, G/B low.
        let px = img.pixel(0, 0);
        assert!((px >> 16) & 0xFF > 200, "{px:08x}");
        assert!((px >> 8) & 0xFF < 60, "{px:08x}");
        assert!(px & 0xFF < 60, "{px:08x}");
        assert_eq!(dec.frame_at_time(0.0), 0);
        assert_eq!(dec.frame_at_time(0.15), 1);
        assert_eq!(dec.frame_at_time(99.0), 2);
        // Audio track decodes through the WAV wrapper.
        let audio = info.audio.as_ref().unwrap();
        assert_eq!(audio.codec, "PCM");
        assert!(audio.decodable);
        let mut adec = dec.audio_decoder().unwrap();
        let mut out = Vec::new();
        assert_eq!(adec.read_frames(&mut out, 16).unwrap(), 4);
        assert_eq!(out, vec![0.0, 0.5, -0.5, 0.25]);
    }

    #[test]
    fn avi_h264_is_indexed_only_and_named() {
        let mut bytes = synthetic_avi();
        // Patch handler + compression fourcc to H264.
        for w in bytes.windows(4) {
            let _ = w;
        }
        let mut patched = 0;
        for i in 0..bytes.len() - 4 {
            if &bytes[i..i + 4] == b"YUY2" {
                bytes[i..i + 4].copy_from_slice(b"H264");
                patched += 1;
            }
        }
        assert_eq!(patched, 2);
        let dec = VideoDecoder::new(bytes).unwrap();
        assert!(!dec.info().decodable);
        assert_eq!(dec.info().codec, "H.264");
        match dec.decode_frame(0) {
            Err(DecodeError::Unsupported(m)) => assert!(m.contains("H.264"), "{m}"),
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn dib_bottom_up_and_palette() {
        // 2x2 24-bit bottom-up: bottom row blue, top row green.
        let mut data = Vec::new();
        data.extend_from_slice(&[255, 0, 0, 255, 0, 0, 0, 0]); // BGR blue x2 + pad
        data.extend_from_slice(&[0, 255, 0, 0, 255, 0, 0, 0]); // BGR green x2
        let img = decode_dib(&data, 2, 2, 24, false, &[]).unwrap();
        assert_eq!(img.pixel(0, 0), 0xFF00_FF00);
        assert_eq!(img.pixel(0, 1), 0xFF00_00FF);
        // 8-bit palette.
        let palette = vec![[0, 0, 0, 0], [30, 20, 10, 0]];
        let img = decode_dib(&[1, 0, 0, 0], 2, 1, 8, true, &palette).unwrap();
        assert_eq!(img.pixel(0, 0), 0xFF0A_141E);
        assert_eq!(img.pixel(1, 0), 0xFF00_0000);
    }

    #[test]
    fn planar_and_packed_yuv_gray() {
        // Neutral chroma, Y=128 -> mid gray in limited range.
        let img = decode_planar420(&[128, 128, 128, 128, 128, 128], 2, 2, false).unwrap();
        let px = img.pixel(0, 0);
        let (r, g, b) = ((px >> 16) & 0xFF, (px >> 8) & 0xFF, px & 0xFF);
        assert!((r as i32 - 130).abs() <= 2 && r == g && g == b, "{px:08x}");
        let img = decode_nv12(&[128, 128, 128, 128, 128, 128], 2, 2).unwrap();
        assert_eq!(img.pixel(1, 1), px);
        // Truncated frames are errors, not panics.
        assert!(decode_planar420(&[0; 3], 64, 64, false).is_err());
        assert!(decode_packed422(&[0; 3], 64, 64, [0, 1, 2, 3]).is_err());
    }

    #[test]
    fn ffmpeg_mjpeg_avi_fixture_decodes_frames_and_mp3_audio() {
        // FFmpeg lavfi testsrc2 64x48@5fps 1s, MJPEG + MP3 audio
        // (oracle for dims/frame count/mean color only).
        let data = include_bytes!("../tests/fixtures/tone-mjpeg.avi").to_vec();
        let dec = VideoDecoder::new(data).unwrap();
        let info = dec.info();
        assert_eq!(info.container, "AVI");
        assert_eq!(info.codec, "Motion JPEG");
        assert_eq!((info.width, info.height), (64, 48));
        assert_eq!(info.frame_count, 5);
        assert!((info.fps - 5.0).abs() < 0.01, "fps {}", info.fps);
        assert!(info.decodable);
        let img = dec.decode_frame(0).unwrap();
        assert_eq!((img.width, img.height), (64, 48));
        let mean = |shift: u32| -> f64 {
            img.pixels
                .iter()
                .map(|p| ((p >> shift) & 0xFF) as f64)
                .sum::<f64>()
                / img.pixels.len() as f64
        };
        // FFmpeg reference decode mean RGB = 78.0/60.8/57.4.
        assert!((mean(16) - 78.0).abs() < 3.0, "R {}", mean(16));
        assert!((mean(8) - 60.8).abs() < 3.0, "G {}", mean(8));
        assert!((mean(0) - 57.4).abs() < 3.0, "B {}", mean(0));
        // Every frame decodes; later frames differ (testsrc2 moves).
        let last = dec.decode_frame(4).unwrap();
        assert_ne!(img.pixels, last.pixels);
        let audio = info.audio.as_ref().expect("MP3 audio track");
        assert_eq!(audio.codec, "MP3");
        assert!(audio.decodable);
        let mut adec = dec.audio_decoder().unwrap();
        assert_eq!(adec.format().sample_rate, 22050);
        let mut pcm = Vec::new();
        loop {
            let n = adec.read_frames(&mut pcm, 4096).unwrap();
            if n == 0 {
                break;
            }
        }
        assert!(pcm.len() > 15_000, "audio samples {}", pcm.len());
        assert!(pcm.iter().any(|s| s.abs() > 0.05));
    }

    #[test]
    fn ffmpeg_mjpeg_mov_and_h264_mp4_fixtures() {
        let dec =
            VideoDecoder::new(include_bytes!("../tests/fixtures/tone-mjpeg.mov").to_vec()).unwrap();
        let info = dec.info();
        assert_eq!(info.container, "MP4/MOV");
        assert_eq!(info.codec, "Motion JPEG");
        assert_eq!((info.width, info.height), (64, 48));
        assert_eq!(info.frame_count, 5);
        assert!(info.decodable, "{:?}", info.unsupported_reason);
        assert!(
            (info.duration_secs - 1.0).abs() < 0.05,
            "{}",
            info.duration_secs
        );
        let img = dec.decode_frame_at(0.5).unwrap().1;
        assert_eq!((img.width, img.height), (64, 48));

        let dec =
            VideoDecoder::new(include_bytes!("../tests/fixtures/tone-h264.mp4").to_vec()).unwrap();
        let info = dec.info();
        assert_eq!(info.codec, "H.264");
        assert_eq!((info.width, info.height), (64, 48));
        assert_eq!(info.frame_count, 5);
        assert!(!info.decodable);
        assert!(info
            .unsupported_reason
            .as_deref()
            .unwrap_or("")
            .contains("H.264"));
        assert!(matches!(
            dec.decode_frame(0),
            Err(DecodeError::Unsupported(_))
        ));
    }

    #[test]
    fn mp4_probe_attached_with_tracks_metadata_chapters() {
        let dec = VideoDecoder::new(crate::mp4::test_fixtures::sample_mp4()).unwrap();
        let info = dec.info();
        assert_eq!(info.container, "MP4/MOV");
        assert_eq!(info.codec, "H.264");
        assert_eq!((info.width, info.height), (1920, 1080));
        assert_eq!(info.frame_count, 240);
        assert!(!info.decodable);
        let audio = info.audio.as_ref().expect("AAC audio track");
        assert_eq!(audio.codec, "AAC LC");
        assert_eq!((audio.sample_rate, audio.channels), (44_100, 2));
        assert!(!audio.decodable);
        assert!(dec.audio_decoder().is_none());
        let mp4 = info.mp4.as_ref().expect("mp4 probe");
        assert_eq!(mp4.tracks.len(), 4);
        assert_eq!(mp4.subtitle_tracks().count(), 1);
        assert_eq!(mp4.chapters.len(), 2);
        assert_eq!(mp4.metadata.title.as_deref(), Some("Blue in Green"));
        assert_eq!(mp4.faststart, Some(true));
        // Audio-only M4A is not a video file, and says why.
        match VideoDecoder::new(crate::mp4::test_fixtures::sample_m4a()) {
            Err(DecodeError::Invalid(m)) => {
                assert!(m.contains("no video track"), "{m}");
                assert!(m.contains("AAC LC"), "{m}");
            }
            other => panic!("expected audio-only error, got {:?}", other.map(|_| ())),
        }
    }

    #[test]
    fn oversized_video_file_is_refused_before_demux() {
        let dir = std::env::temp_dir().join(format!("crabby-video-caps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        // Sparse file one byte over the 4 GiB cap.
        let path = dir.join("huge.mp4");
        let f = std::fs::File::create(&path).unwrap();
        f.set_len(crate::bounded::MAX_VIDEO_FILE_BYTES + 1).unwrap();
        drop(f);
        match open_video(&path) {
            Err(DecodeError::Io(e)) => {
                assert!(e.to_string().contains("too large"), "{e}");
            }
            other => panic!("expected too-large Io error, got {:?}", other.map(|_| ())),
        }
        assert!(open_video(&dir).is_err(), "directory refused");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn garbage_and_broken_matroska_are_honest_errors() {
        assert!(VideoDecoder::new(b"not a video file at all".to_vec()).is_err());
        // EBML magic with garbage after it: a demux error naming
        // Matroska, never a panic or a fake success.
        match VideoDecoder::new(b"\x1a\x45\xdf\xa3rest".to_vec()) {
            Err(DecodeError::Invalid(m)) => assert!(m.contains("Matroska"), "{m}"),
            other => panic!("expected Invalid, got {:?}", other.map(|_| ())),
        }
        assert!(VideoDecoder::new(Vec::new()).is_err());
    }

    #[test]
    fn matroska_probe_reports_tracks_without_claiming_decode() {
        let dec = VideoDecoder::new(crate::matroska::test_fixtures::sample_mkv()).unwrap();
        let info = dec.info();
        assert_eq!(info.container, "Matroska");
        assert_eq!(info.codec, "H.264");
        assert_eq!(info.fourcc, "V_MPEG4/ISO/AVC");
        assert_eq!((info.width, info.height), (1920, 1080));
        assert!((info.fps - 23.976).abs() < 0.01, "{}", info.fps);
        assert_eq!(info.duration_secs, 5400.0);
        assert_eq!(info.frame_count, 0);
        assert!(!info.decodable);
        let reason = info.unsupported_reason.as_deref().unwrap();
        assert!(
            reason.contains("video decoding is not implemented yet"),
            "{reason}"
        );
        let audio = info.audio.as_ref().expect("AAC audio track");
        assert_eq!(audio.codec, "AAC");
        assert_eq!(audio.sample_rate, 48_000);
        assert_eq!(audio.channels, 6);
        assert!(!audio.decodable);
        assert!(dec.audio_decoder().is_none());
        let mkv = info.matroska.as_ref().expect("matroska probe");
        assert_eq!(mkv.tracks.len(), 5);
        assert_eq!(mkv.subtitle_tracks().count(), 2);
        assert_eq!(mkv.chapters.len(), 2);
        // No frames are indexed, so frame access is an honest
        // error, not a placeholder image.
        assert!(dec.decode_frame(0).is_err());
        assert!(looks_like_video_container(
            &crate::matroska::test_fixtures::sample_mkv()[..16]
        ));
    }
}
