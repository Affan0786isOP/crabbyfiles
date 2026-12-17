//! H.264 / AVC stage-1 structure parsing, pure Rust.
//!
//! What is real here (ITU-T H.264 syntax, transcribed from the
//! specification's syntax tables — no reference-implementation
//! tables are copied; this layer needs none):
//! - NAL unit splitting for both carriage forms: Annex B start
//!   codes and AVCC length-prefixed samples, plus `avcC`
//!   (AVCDecoderConfigurationRecord) parsing.
//! - RBSP emulation-prevention removal and an Exp-Golomb bit
//!   reader with hard bounds (every read is checked; corrupt
//!   input is `Invalid`, never a panic or a giant allocation).
//! - Sequence parameter sets: profile/level, chroma format and
//!   bit depths, frame-number/POC configuration, reference
//!   frame count, picture size in macroblocks with frame
//!   cropping applied, and the VUI block (aspect ratio, video
//!   signal type, timing/fixed-frame-rate, HRD presence,
//!   bitstream restrictions). Scaling matrices are walked and
//!   skipped, not retained.
//! - Picture parameter sets: entropy mode (CAVLC/CABAC), slice
//!   groups, default reference indices, weighted prediction,
//!   initial QP/QS, chroma QP offsets, deblocking control,
//!   constrained intra, redundant pictures, and the
//!   transform-8x8 extension when the SPS is known.
//! - Slice headers through `slice_qp_delta` and the deblocking
//!   controls: first macroblock, slice type, frame number, IDR
//!   id, picture order count fields, reference-list
//!   modification, prediction weight table, decoded-reference
//!   marking (MMCO), and CABAC init id. The macroblock layer
//!   itself (CAVLC/CABAC residual, intra/inter prediction,
//!   motion compensation, loop filter) is *not* decoded.
//!
//! What is not: no picture is reconstructed. H.264 stays
//! indexed-only in [`crate::video`] (`decodable` false, frames
//! report `Unsupported` naming the codec); this module is the
//! verified structural foundation a decoder would build on,
//! the same stage-1 shape as the AAC/SILK work. Slice data
//! partitions (types 2-4), SVC/MVC extensions (types 14/15/20),
//! and filler/SEI payload interpretation are named/skipped,
//! not parsed.

use crate::decoder::{DecodeError, DecodeResult};

fn invalid(what: impl Into<String>) -> DecodeError {
    DecodeError::Invalid(format!("H.264: {}", what.into()))
}

/// NAL unit types this layer distinguishes (H.264 Table 7-1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NalType {
    Slice,
    SliceDataPartitionA,
    SliceDataPartitionB,
    SliceDataPartitionC,
    IdrSlice,
    Sei,
    Sps,
    Pps,
    Aud,
    EndOfSequence,
    EndOfStream,
    Filler,
    SpsExtension,
    Prefix,
    SubsetSps,
    DepthParameterSet,
    AuxiliarySlice,
    SliceExtension,
    Other(u8),
}

impl NalType {
    pub fn from_id(id: u8) -> Self {
        match id {
            1 => Self::Slice,
            2 => Self::SliceDataPartitionA,
            3 => Self::SliceDataPartitionB,
            4 => Self::SliceDataPartitionC,
            5 => Self::IdrSlice,
            6 => Self::Sei,
            7 => Self::Sps,
            8 => Self::Pps,
            9 => Self::Aud,
            10 => Self::EndOfSequence,
            11 => Self::EndOfStream,
            12 => Self::Filler,
            13 => Self::SpsExtension,
            14 => Self::Prefix,
            15 => Self::SubsetSps,
            16 => Self::DepthParameterSet,
            19 => Self::AuxiliarySlice,
            20 => Self::SliceExtension,
            other => Self::Other(other),
        }
    }
    pub fn id(self) -> u8 {
        match self {
            Self::Slice => 1,
            Self::SliceDataPartitionA => 2,
            Self::SliceDataPartitionB => 3,
            Self::SliceDataPartitionC => 4,
            Self::IdrSlice => 5,
            Self::Sei => 6,
            Self::Sps => 7,
            Self::Pps => 8,
            Self::Aud => 9,
            Self::EndOfSequence => 10,
            Self::EndOfStream => 11,
            Self::Filler => 12,
            Self::SpsExtension => 13,
            Self::Prefix => 14,
            Self::SubsetSps => 15,
            Self::DepthParameterSet => 16,
            Self::AuxiliarySlice => 19,
            Self::SliceExtension => 20,
            Self::Other(id) => id,
        }
    }
    pub fn is_slice(self) -> bool {
        matches!(self, Self::Slice | Self::IdrSlice)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NalHeader {
    pub nal_ref_idc: u8,
    pub nal_type: NalType,
}

pub fn parse_nal_header(nal: &[u8]) -> DecodeResult<NalHeader> {
    let b = *nal.first().ok_or_else(|| invalid("empty NAL unit"))?;
    if b & 0x80 != 0 {
        return Err(invalid("forbidden_zero_bit set in NAL header"));
    }
    Ok(NalHeader {
        nal_ref_idc: (b >> 5) & 0x3,
        nal_type: NalType::from_id(b & 0x1f),
    })
}

/// Split an Annex B byte stream into NAL units (header byte
/// included, start codes and trailing zero bytes excluded).
/// Leading garbage before the first start code is skipped, as
/// Annex B permits; a stream with no start code yields none.
pub fn split_annex_b(data: &[u8]) -> Vec<&[u8]> {
    let mut starts = Vec::new();
    let mut i = 0usize;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            // 00 00 00 01: the extra zero belongs to the prefix.
            let prefix = if i > 0 && data[i - 1] == 0 { i - 1 } else { i };
            starts.push((prefix, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut out = Vec::with_capacity(starts.len());
    for (idx, &(_, begin)) in starts.iter().enumerate() {
        let end = starts
            .get(idx + 1)
            .map(|&(prefix, _)| prefix)
            .unwrap_or(data.len());
        let mut nal = &data[begin..end];
        while nal.last() == Some(&0) {
            nal = &nal[..nal.len() - 1];
        }
        if !nal.is_empty() {
            out.push(nal);
        }
    }
    out
}

/// Split one AVCC sample (length-prefixed NAL units).
/// `length_size` is 1, 2 or 4 (from `avcC`); anything else,
/// or a length running past the sample, is `Invalid`.
pub fn split_length_prefixed(data: &[u8], length_size: usize) -> DecodeResult<Vec<&[u8]>> {
    if !matches!(length_size, 1 | 2 | 4) {
        return Err(invalid(format!(
            "AVCC length size {length_size} is not 1, 2 or 4"
        )));
    }
    let mut out = Vec::new();
    let mut pos = 0usize;
    while pos < data.len() {
        if pos + length_size > data.len() {
            return Err(invalid("truncated NAL length prefix in sample"));
        }
        let mut len = 0usize;
        for &b in &data[pos..pos + length_size] {
            len = (len << 8) | b as usize;
        }
        pos += length_size;
        if len == 0 || pos + len > data.len() {
            return Err(invalid("NAL length runs past end of sample"));
        }
        out.push(&data[pos..pos + len]);
        pos += len;
    }
    Ok(out)
}

/// Remove emulation-prevention bytes (`00 00 03` -> `00 00`)
/// from a NAL payload (header byte excluded by the caller).
pub fn rbsp_unescape(payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len());
    let mut zeros = 0usize;
    for &b in payload {
        if zeros >= 2 && b == 0x03 {
            zeros = 0;
            continue;
        }
        zeros = if b == 0 { zeros + 1 } else { 0 };
        out.push(b);
    }
    out
}

/// Bounded MSB-first bit reader over an RBSP.
struct BitReader<'a> {
    data: &'a [u8],
    pos: usize, // bit position
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }
    fn bit(&mut self) -> DecodeResult<u32> {
        let byte = self
            .data
            .get(self.pos / 8)
            .ok_or_else(|| invalid("RBSP overrun"))?;
        let v = (byte >> (7 - (self.pos % 8))) & 1;
        self.pos += 1;
        Ok(v as u32)
    }
    fn bits(&mut self, n: u32) -> DecodeResult<u32> {
        if n > 32 {
            return Err(invalid("bit field wider than 32"));
        }
        let mut v = 0u32;
        for _ in 0..n {
            v = (v << 1) | self.bit()?;
        }
        Ok(v)
    }
    fn flag(&mut self) -> DecodeResult<bool> {
        Ok(self.bit()? == 1)
    }
    /// Unsigned Exp-Golomb ue(v). Leading-zero runs beyond 31
    /// cannot occur in a valid stream and are refused.
    fn ue(&mut self) -> DecodeResult<u32> {
        let mut zeros = 0u32;
        while self.bit()? == 0 {
            zeros += 1;
            if zeros > 31 {
                return Err(invalid("Exp-Golomb prefix too long"));
            }
        }
        if zeros == 0 {
            return Ok(0);
        }
        let suffix = self.bits(zeros)?;
        Ok((1u32 << zeros) - 1 + suffix)
    }
    /// Signed Exp-Golomb se(v).
    fn se(&mut self) -> DecodeResult<i32> {
        let code = self.ue()? as i64;
        let v = if code % 2 == 1 {
            (code + 1) / 2
        } else {
            -(code / 2)
        };
        Ok(v as i32)
    }
    fn more_rbsp_data(&self) -> bool {
        // True when bits remain beyond the rbsp_stop_one_bit:
        // the next set bit is not the final set bit of the RBSP.
        let total = self.data.len() * 8;
        let mut last_set = None;
        for p in self.pos..total {
            if (self.data[p / 8] >> (7 - (p % 8))) & 1 == 1 {
                last_set = Some(p);
            }
        }
        match last_set {
            None => false,
            Some(p) => p > self.pos,
        }
    }
}

/// `avcC` AVCDecoderConfigurationRecord.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvccConfig {
    pub profile_idc: u8,
    pub constraint_flags: u8,
    pub level_idc: u8,
    /// Bytes per NAL length prefix in samples (1, 2 or 4).
    pub length_size: usize,
    /// SPS NAL units (header included), as stored.
    pub sps_nals: Vec<Vec<u8>>,
    /// PPS NAL units (header included), as stored.
    pub pps_nals: Vec<Vec<u8>>,
    /// Extension fields present for High-family profiles
    /// (chroma format / bit depths), when the record carries
    /// them; `None` for Baseline/Main records.
    pub chroma_format_idc: Option<u8>,
    pub bit_depth_luma_minus8: Option<u8>,
    pub bit_depth_chroma_minus8: Option<u8>,
}

pub fn parse_avcc(data: &[u8]) -> DecodeResult<AvccConfig> {
    if data.len() < 7 {
        return Err(invalid("avcC record too short"));
    }
    if data[0] != 1 {
        return Err(invalid(format!(
            "avcC configurationVersion {} is not 1",
            data[0]
        )));
    }
    let length_size = (data[4] & 0x03) as usize + 1;
    if length_size == 3 {
        return Err(invalid("avcC lengthSizeMinusOne 2 is reserved"));
    }
    let mut pos = 5usize;
    let read_nals = |data: &[u8], pos: &mut usize, count: usize| -> DecodeResult<Vec<Vec<u8>>> {
        let mut out = Vec::new();
        for _ in 0..count {
            if *pos + 2 > data.len() {
                return Err(invalid("avcC truncated in parameter set length"));
            }
            let len = u16::from_be_bytes([data[*pos], data[*pos + 1]]) as usize;
            *pos += 2;
            if len == 0 || *pos + len > data.len() {
                return Err(invalid("avcC parameter set runs past record"));
            }
            out.push(data[*pos..*pos + len].to_vec());
            *pos += len;
        }
        Ok(out)
    };
    let num_sps = (data[pos] & 0x1f) as usize;
    pos += 1;
    let sps_nals = read_nals(data, &mut pos, num_sps)?;
    if pos >= data.len() {
        return Err(invalid("avcC truncated before PPS count"));
    }
    let num_pps = data[pos] as usize;
    pos += 1;
    let pps_nals = read_nals(data, &mut pos, num_pps)?;
    let (mut chroma, mut bd_luma, mut bd_chroma) = (None, None, None);
    if matches!(data[1], 100 | 110 | 122 | 144) && pos + 4 <= data.len() {
        chroma = Some(data[pos] & 0x03);
        bd_luma = Some(data[pos + 1] & 0x07);
        bd_chroma = Some(data[pos + 2] & 0x07);
    }
    Ok(AvccConfig {
        profile_idc: data[1],
        constraint_flags: data[2],
        level_idc: data[3],
        length_size,
        sps_nals,
        pps_nals,
        chroma_format_idc: chroma,
        bit_depth_luma_minus8: bd_luma,
        bit_depth_chroma_minus8: bd_chroma,
    })
}

/// VUI parameters (the fields a player/probe needs; HRD
/// sub-blocks are walked for validity, counts retained).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VuiParams {
    pub aspect_ratio_idc: Option<u8>,
    pub sar_width: Option<u16>,
    pub sar_height: Option<u16>,
    pub overscan_appropriate: Option<bool>,
    pub video_format: Option<u8>,
    pub video_full_range: Option<bool>,
    pub colour_primaries: Option<u8>,
    pub transfer_characteristics: Option<u8>,
    pub matrix_coefficients: Option<u8>,
    pub chroma_sample_loc_type_top: Option<u32>,
    pub chroma_sample_loc_type_bottom: Option<u32>,
    pub num_units_in_tick: Option<u32>,
    pub time_scale: Option<u32>,
    pub fixed_frame_rate: Option<bool>,
    pub nal_hrd_cpb_cnt: Option<u32>,
    pub vcl_hrd_cpb_cnt: Option<u32>,
    pub pic_struct_present: bool,
    pub max_num_reorder_frames: Option<u32>,
    pub max_dec_frame_buffering: Option<u32>,
}

impl VuiParams {
    /// Frame rate implied by VUI timing, when present:
    /// `time_scale / (2 * num_units_in_tick)` per the spec's
    /// field/frame clock convention.
    pub fn fps(&self) -> Option<f64> {
        match (self.num_units_in_tick, self.time_scale) {
            (Some(tick), Some(scale)) if tick > 0 => Some(scale as f64 / (2.0 * tick as f64)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sps {
    pub profile_idc: u8,
    pub constraint_flags: u8,
    pub level_idc: u8,
    pub sps_id: u32,
    /// 0 = monochrome, 1 = 4:2:0, 2 = 4:2:2, 3 = 4:4:4.
    /// Baseline/Main profiles imply 1.
    pub chroma_format_idc: u32,
    pub separate_colour_plane: bool,
    pub bit_depth_luma: u32,
    pub bit_depth_chroma: u32,
    pub log2_max_frame_num: u32,
    pub pic_order_cnt_type: u32,
    pub log2_max_pic_order_cnt_lsb: Option<u32>,
    pub delta_pic_order_always_zero: bool,
    pub max_num_ref_frames: u32,
    pub gaps_in_frame_num_allowed: bool,
    pub width_mbs: u32,
    pub height_map_units: u32,
    pub frame_mbs_only: bool,
    pub mb_adaptive_frame_field: bool,
    pub direct_8x8_inference: bool,
    pub crop: Option<(u32, u32, u32, u32)>, // left, right, top, bottom
    pub vui: Option<VuiParams>,
}

impl Sps {
    /// Coded picture size in pixels before cropping.
    pub fn coded_size(&self) -> (u32, u32) {
        let h_mbs = (2 - self.frame_mbs_only as u32) * self.height_map_units;
        (self.width_mbs * 16, h_mbs * 16)
    }
    /// Display size after frame cropping.
    pub fn display_size(&self) -> (u32, u32) {
        let (w, h) = self.coded_size();
        let Some((l, r, t, b)) = self.crop else {
            return (w, h);
        };
        // Crop units (H.264 §7.4.2.1): chroma subsampling
        // factors, doubled vertically for field pictures.
        let (sub_w, sub_h) = match self.chroma_format_idc {
            0 => (1, 2 - self.frame_mbs_only as u32),
            1 => (2, 2 * (2 - self.frame_mbs_only as u32)),
            2 => (2, 1 * (2 - self.frame_mbs_only as u32)),
            _ => (1, 2 - self.frame_mbs_only as u32),
        };
        (
            w.saturating_sub((l + r) * sub_w),
            h.saturating_sub((t + b) * sub_h),
        )
    }
    pub fn profile_label(&self) -> &'static str {
        match self.profile_idc {
            66 => {
                if self.constraint_flags & 0x40 != 0 {
                    "Constrained Baseline"
                } else {
                    "Baseline"
                }
            }
            77 => "Main",
            88 => "Extended",
            100 => "High",
            110 => "High 10",
            122 => "High 4:2:2",
            244 => "High 4:4:4 Predictive",
            44 => "CAVLC 4:4:4 Intra",
            83 => "Scalable Baseline",
            86 => "Scalable High",
            118 => "Multiview High",
            128 => "Stereo High",
            138 => "Multiview Depth High",
            139 => "Enhanced Multiview Depth High",
            134 => "MFC High",
            135 => "MFC Depth High",
            _ => "Unknown",
        }
    }
}

fn skip_scaling_list(r: &mut BitReader, size: usize) -> DecodeResult<()> {
    let mut last = 8i32;
    let mut next = 8i32;
    for _ in 0..size {
        if next != 0 {
            let delta = r.se()?;
            next = (last + delta).rem_euclid(256);
        }
        last = if next == 0 { last } else { next };
    }
    Ok(())
}

fn parse_hrd(r: &mut BitReader) -> DecodeResult<u32> {
    let cpb_cnt = r.ue()? + 1;
    if cpb_cnt > 32 {
        return Err(invalid("HRD cpb_cnt above 32"));
    }
    r.bits(4)?; // bit_rate_scale
    r.bits(4)?; // cpb_size_scale
    for _ in 0..cpb_cnt {
        r.ue()?; // bit_rate_value_minus1
        r.ue()?; // cpb_size_value_minus1
        r.flag()?; // cbr_flag
    }
    r.bits(5)?; // initial_cpb_removal_delay_length_minus1
    r.bits(5)?; // cpb_removal_delay_length_minus1
    r.bits(5)?; // dpb_output_delay_length_minus1
    r.bits(5)?; // time_offset_length
    Ok(cpb_cnt)
}

fn parse_vui(r: &mut BitReader) -> DecodeResult<VuiParams> {
    let mut vui = VuiParams::default();
    if r.flag()? {
        // aspect_ratio_info_present
        let idc = r.bits(8)? as u8;
        vui.aspect_ratio_idc = Some(idc);
        // Table E-1 sample aspect ratios.
        let sar = match idc {
            1 => Some((1, 1)),
            2 => Some((12, 11)),
            3 => Some((10, 11)),
            4 => Some((16, 11)),
            5 => Some((40, 33)),
            6 => Some((24, 11)),
            7 => Some((20, 11)),
            8 => Some((32, 11)),
            9 => Some((80, 33)),
            10 => Some((18, 11)),
            11 => Some((15, 11)),
            12 => Some((64, 33)),
            13 => Some((160, 99)),
            14 => Some((4, 3)),
            15 => Some((3, 2)),
            16 => Some((2, 1)),
            255 => Some((r.bits(16)? as u16, r.bits(16)? as u16)),
            _ => None,
        };
        if let Some((w, h)) = sar {
            vui.sar_width = Some(w);
            vui.sar_height = Some(h);
        }
    }
    if r.flag()? {
        // overscan_info_present
        vui.overscan_appropriate = Some(r.flag()?);
    }
    if r.flag()? {
        // video_signal_type_present
        vui.video_format = Some(r.bits(3)? as u8);
        vui.video_full_range = Some(r.flag()?);
        if r.flag()? {
            // colour_description_present
            vui.colour_primaries = Some(r.bits(8)? as u8);
            vui.transfer_characteristics = Some(r.bits(8)? as u8);
            vui.matrix_coefficients = Some(r.bits(8)? as u8);
        }
    }
    if r.flag()? {
        // chroma_loc_info_present
        vui.chroma_sample_loc_type_top = Some(r.ue()?);
        vui.chroma_sample_loc_type_bottom = Some(r.ue()?);
    }
    if r.flag()? {
        // timing_info_present
        vui.num_units_in_tick = Some(r.bits(32)?);
        vui.time_scale = Some(r.bits(32)?);
        vui.fixed_frame_rate = Some(r.flag()?);
    }
    let nal_hrd = r.flag()?;
    if nal_hrd {
        vui.nal_hrd_cpb_cnt = Some(parse_hrd(r)?);
    }
    let vcl_hrd = r.flag()?;
    if vcl_hrd {
        vui.vcl_hrd_cpb_cnt = Some(parse_hrd(r)?);
    }
    if nal_hrd || vcl_hrd {
        r.flag()?; // low_delay_hrd_flag
    }
    vui.pic_struct_present = r.flag()?;
    if r.flag()? {
        // bitstream_restriction
        r.flag()?; // motion_vectors_over_pic_boundaries
        r.ue()?; // max_bytes_per_pic_denom
        r.ue()?; // max_bits_per_mb_denom
        r.ue()?; // log2_max_mv_length_horizontal
        r.ue()?; // log2_max_mv_length_vertical
        vui.max_num_reorder_frames = Some(r.ue()?);
        vui.max_dec_frame_buffering = Some(r.ue()?);
    }
    Ok(vui)
}

/// Parse an SPS NAL unit (header included).
pub fn parse_sps(nal: &[u8]) -> DecodeResult<Sps> {
    let header = parse_nal_header(nal)?;
    if header.nal_type != NalType::Sps {
        return Err(invalid(format!(
            "expected SPS NAL, got type {}",
            header.nal_type.id()
        )));
    }
    let rbsp = rbsp_unescape(&nal[1..]);
    let mut r = BitReader::new(&rbsp);
    let profile_idc = r.bits(8)? as u8;
    let constraint_flags = r.bits(8)? as u8;
    let level_idc = r.bits(8)? as u8;
    let sps_id = r.ue()?;
    if sps_id > 31 {
        return Err(invalid("sps_id above 31"));
    }
    let (mut chroma_format_idc, mut separate_colour_plane) = (1u32, false);
    let (mut bit_depth_luma, mut bit_depth_chroma) = (8u32, 8u32);
    if matches!(
        profile_idc,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        chroma_format_idc = r.ue()?;
        if chroma_format_idc > 3 {
            return Err(invalid("chroma_format_idc above 3"));
        }
        if chroma_format_idc == 3 {
            separate_colour_plane = r.flag()?;
        }
        bit_depth_luma = r.ue()? + 8;
        bit_depth_chroma = r.ue()? + 8;
        if bit_depth_luma > 14 || bit_depth_chroma > 14 {
            return Err(invalid("bit depth above 14"));
        }
        r.flag()?; // qpprime_y_zero_transform_bypass
        if r.flag()? {
            // seq_scaling_matrix_present
            let lists = if chroma_format_idc != 3 { 8 } else { 12 };
            for i in 0..lists {
                if r.flag()? {
                    skip_scaling_list(&mut r, if i < 6 { 16 } else { 64 })?;
                }
            }
        }
    }
    let log2_max_frame_num = r.ue()? + 4;
    if log2_max_frame_num > 16 {
        return Err(invalid("log2_max_frame_num above 16"));
    }
    let pic_order_cnt_type = r.ue()?;
    let mut log2_max_pic_order_cnt_lsb = None;
    let mut delta_pic_order_always_zero = false;
    match pic_order_cnt_type {
        0 => {
            let v = r.ue()? + 4;
            if v > 16 {
                return Err(invalid("log2_max_pic_order_cnt_lsb above 16"));
            }
            log2_max_pic_order_cnt_lsb = Some(v);
        }
        1 => {
            delta_pic_order_always_zero = r.flag()?;
            r.se()?; // offset_for_non_ref_pic
            r.se()?; // offset_for_top_to_bottom_field
            let cycle = r.ue()?;
            if cycle > 255 {
                return Err(invalid("POC cycle length above 255"));
            }
            for _ in 0..cycle {
                r.se()?;
            }
        }
        2 => {}
        other => return Err(invalid(format!("pic_order_cnt_type {other}"))),
    }
    let max_num_ref_frames = r.ue()?;
    if max_num_ref_frames > 16 {
        return Err(invalid("max_num_ref_frames above 16"));
    }
    let gaps_in_frame_num_allowed = r.flag()?;
    let width_mbs = r.ue()? + 1;
    let height_map_units = r.ue()? + 1;
    if width_mbs > 1024 || height_map_units > 1024 {
        return Err(invalid("picture size in macroblocks implausible"));
    }
    let frame_mbs_only = r.flag()?;
    let mb_adaptive_frame_field = if frame_mbs_only { false } else { r.flag()? };
    let direct_8x8_inference = r.flag()?;
    let crop = if r.flag()? {
        Some((r.ue()?, r.ue()?, r.ue()?, r.ue()?))
    } else {
        None
    };
    let vui = if r.flag()? {
        Some(parse_vui(&mut r)?)
    } else {
        None
    };
    Ok(Sps {
        profile_idc,
        constraint_flags,
        level_idc,
        sps_id,
        chroma_format_idc,
        separate_colour_plane,
        bit_depth_luma,
        bit_depth_chroma,
        log2_max_frame_num,
        pic_order_cnt_type,
        log2_max_pic_order_cnt_lsb,
        delta_pic_order_always_zero,
        max_num_ref_frames,
        gaps_in_frame_num_allowed,
        width_mbs,
        height_map_units,
        frame_mbs_only,
        mb_adaptive_frame_field,
        direct_8x8_inference,
        crop,
        vui,
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pps {
    pub pps_id: u32,
    pub sps_id: u32,
    /// false = CAVLC, true = CABAC.
    pub entropy_coding_mode_cabac: bool,
    pub bottom_field_pic_order_in_frame_present: bool,
    pub num_slice_groups: u32,
    pub num_ref_idx_l0_default: u32,
    pub num_ref_idx_l1_default: u32,
    pub weighted_pred: bool,
    pub weighted_bipred_idc: u32,
    pub pic_init_qp: i32,
    pub pic_init_qs: i32,
    pub chroma_qp_index_offset: i32,
    pub deblocking_filter_control_present: bool,
    pub constrained_intra_pred: bool,
    pub redundant_pic_cnt_present: bool,
    /// Extension fields; `None` when the PPS carries no
    /// extension or no SPS was supplied to size the scaling
    /// lists.
    pub transform_8x8_mode: Option<bool>,
    pub second_chroma_qp_index_offset: Option<i32>,
}

/// Parse a PPS NAL unit (header included). Pass the SPS it
/// references to also parse the transform/scaling extension.
pub fn parse_pps(nal: &[u8], sps: Option<&Sps>) -> DecodeResult<Pps> {
    let header = parse_nal_header(nal)?;
    if header.nal_type != NalType::Pps {
        return Err(invalid(format!(
            "expected PPS NAL, got type {}",
            header.nal_type.id()
        )));
    }
    let rbsp = rbsp_unescape(&nal[1..]);
    let mut r = BitReader::new(&rbsp);
    let pps_id = r.ue()?;
    let sps_id = r.ue()?;
    if pps_id > 255 || sps_id > 31 {
        return Err(invalid("pps_id/sps_id out of range"));
    }
    let entropy_coding_mode_cabac = r.flag()?;
    let bottom_field_pic_order_in_frame_present = r.flag()?;
    let num_slice_groups = r.ue()? + 1;
    if num_slice_groups > 8 {
        return Err(invalid("num_slice_groups above 8"));
    }
    if num_slice_groups > 1 {
        let map_type = r.ue()?;
        match map_type {
            0 => {
                for _ in 0..num_slice_groups {
                    r.ue()?; // run_length_minus1
                }
            }
            1 => {}
            2 => {
                for _ in 0..num_slice_groups - 1 {
                    r.ue()?; // top_left
                    r.ue()?; // bottom_right
                }
            }
            3 | 4 | 5 => {
                r.flag()?; // slice_group_change_direction
                r.ue()?; // slice_group_change_rate_minus1
            }
            6 => {
                let pic_size = r.ue()? + 1;
                if pic_size > 1024 * 1024 {
                    return Err(invalid("slice group map size implausible"));
                }
                let bits = (32 - (num_slice_groups).leading_zeros()).max(1);
                for _ in 0..pic_size {
                    r.bits(bits)?;
                }
            }
            other => return Err(invalid(format!("slice_group_map_type {other}"))),
        }
    }
    let num_ref_idx_l0_default = r.ue()? + 1;
    let num_ref_idx_l1_default = r.ue()? + 1;
    if num_ref_idx_l0_default > 32 || num_ref_idx_l1_default > 32 {
        return Err(invalid("default reference index count above 32"));
    }
    let weighted_pred = r.flag()?;
    let weighted_bipred_idc = r.bits(2)?;
    let pic_init_qp = 26 + r.se()?;
    let pic_init_qs = 26 + r.se()?;
    let chroma_qp_index_offset = r.se()?;
    let deblocking_filter_control_present = r.flag()?;
    let constrained_intra_pred = r.flag()?;
    let redundant_pic_cnt_present = r.flag()?;
    let (mut transform_8x8_mode, mut second_chroma_qp_index_offset) = (None, None);
    if r.more_rbsp_data() {
        if let Some(sps) = sps {
            let t8 = r.flag()?;
            transform_8x8_mode = Some(t8);
            if r.flag()? {
                // pic_scaling_matrix_present
                let lists = 6 + if t8 {
                    if sps.chroma_format_idc != 3 {
                        2
                    } else {
                        6
                    }
                } else {
                    0
                };
                for i in 0..lists {
                    if r.flag()? {
                        skip_scaling_list(&mut r, if i < 6 { 16 } else { 64 })?;
                    }
                }
            }
            second_chroma_qp_index_offset = Some(r.se()?);
        }
    }
    Ok(Pps {
        pps_id,
        sps_id,
        entropy_coding_mode_cabac,
        bottom_field_pic_order_in_frame_present,
        num_slice_groups,
        num_ref_idx_l0_default,
        num_ref_idx_l1_default,
        weighted_pred,
        weighted_bipred_idc,
        pic_init_qp,
        pic_init_qs,
        chroma_qp_index_offset,
        deblocking_filter_control_present,
        constrained_intra_pred,
        redundant_pic_cnt_present,
        transform_8x8_mode,
        second_chroma_qp_index_offset,
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliceType {
    P,
    B,
    I,
    Sp,
    Si,
}

impl SliceType {
    pub fn label(self) -> &'static str {
        match self {
            Self::P => "P",
            Self::B => "B",
            Self::I => "I",
            Self::Sp => "SP",
            Self::Si => "SI",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SliceHeader {
    pub first_mb_in_slice: u32,
    pub slice_type: SliceType,
    /// slice_type was signalled in the "all slices of the
    /// picture have this type" range (5-9).
    pub all_slices_same_type: bool,
    pub pps_id: u32,
    pub frame_num: u32,
    pub field_pic: bool,
    pub bottom_field: bool,
    pub idr_pic_id: Option<u32>,
    pub pic_order_cnt_lsb: Option<u32>,
    pub delta_pic_order_cnt_bottom: Option<i32>,
    pub delta_pic_order_cnt: [Option<i32>; 2],
    pub redundant_pic_cnt: Option<u32>,
    pub direct_spatial_mv_pred: Option<bool>,
    pub num_ref_idx_l0_active: u32,
    pub num_ref_idx_l1_active: u32,
    pub cabac_init_idc: Option<u32>,
    pub slice_qp_delta: i32,
    /// Absolute slice QP (PPS pic_init_qp + delta).
    pub slice_qp: i32,
    pub disable_deblocking_filter_idc: Option<u32>,
    /// Bit position in the RBSP where macroblock data begins
    /// (after byte alignment for CABAC).
    pub header_bits: usize,
}

fn ref_pic_list_modification(r: &mut BitReader) -> DecodeResult<()> {
    if r.flag()? {
        loop {
            let idc = r.ue()?;
            match idc {
                0 | 1 => {
                    r.ue()?; // abs_diff_pic_num_minus1
                }
                2 => {
                    r.ue()?; // long_term_pic_num
                }
                3 => break,
                other => return Err(invalid(format!("modification_of_pic_nums_idc {other}"))),
            }
        }
    }
    Ok(())
}

fn pred_weight_table(
    r: &mut BitReader,
    sps: &Sps,
    num_l0: u32,
    num_l1: u32,
    is_b: bool,
) -> DecodeResult<()> {
    r.ue()?; // luma_log2_weight_denom
    if sps.chroma_format_idc != 0 {
        r.ue()?; // chroma_log2_weight_denom
    }
    for list in 0..if is_b { 2 } else { 1 } {
        let n = if list == 0 { num_l0 } else { num_l1 };
        for _ in 0..n {
            if r.flag()? {
                // luma_weight_flag
                r.se()?;
                r.se()?;
            }
            if sps.chroma_format_idc != 0 && r.flag()? {
                // chroma_weight_flag
                for _ in 0..2 {
                    r.se()?;
                    r.se()?;
                }
            }
        }
    }
    Ok(())
}

fn dec_ref_pic_marking(r: &mut BitReader, idr: bool) -> DecodeResult<()> {
    if idr {
        r.flag()?; // no_output_of_prior_pics
        r.flag()?; // long_term_reference
        return Ok(());
    }
    if r.flag()? {
        // adaptive_ref_pic_marking_mode
        loop {
            let mmco = r.ue()?;
            match mmco {
                0 => break,
                1 | 3 => {
                    r.ue()?; // difference_of_pic_nums_minus1
                    if mmco == 3 {
                        r.ue()?; // long_term_frame_idx
                    }
                }
                2 => {
                    r.ue()?; // long_term_pic_num
                }
                4 => {
                    r.ue()?; // max_long_term_frame_idx_plus1
                }
                5 | 6 => {
                    if mmco == 6 {
                        r.ue()?; // long_term_frame_idx
                    }
                }
                other => {
                    return Err(invalid(format!(
                        "memory_management_control_operation {other}"
                    )))
                }
            }
        }
    }
    Ok(())
}

/// Parse a coded slice NAL header (types 1 and 5). `spss` /
/// `ppss` are the parameter sets in scope; the slice's PPS id
/// selects among them. Macroblock data is not decoded.
pub fn parse_slice_header(nal: &[u8], spss: &[Sps], ppss: &[Pps]) -> DecodeResult<SliceHeader> {
    let header = parse_nal_header(nal)?;
    if !header.nal_type.is_slice() {
        return Err(invalid(format!(
            "expected slice NAL, got type {}",
            header.nal_type.id()
        )));
    }
    let idr = header.nal_type == NalType::IdrSlice;
    let rbsp = rbsp_unescape(&nal[1..]);
    let mut r = BitReader::new(&rbsp);
    let first_mb_in_slice = r.ue()?;
    let raw_type = r.ue()?;
    if raw_type > 9 {
        return Err(invalid(format!("slice_type {raw_type}")));
    }
    let slice_type = match raw_type % 5 {
        0 => SliceType::P,
        1 => SliceType::B,
        2 => SliceType::I,
        3 => SliceType::Sp,
        _ => SliceType::Si,
    };
    let pps_id = r.ue()?;
    let pps = ppss
        .iter()
        .find(|p| p.pps_id == pps_id)
        .ok_or_else(|| invalid(format!("slice references unknown PPS {pps_id}")))?;
    let sps = spss
        .iter()
        .find(|s| s.sps_id == pps.sps_id)
        .ok_or_else(|| invalid(format!("PPS references unknown SPS {}", pps.sps_id)))?;
    if sps.separate_colour_plane {
        r.bits(2)?; // colour_plane_id
    }
    let frame_num = r.bits(sps.log2_max_frame_num)?;
    let (mut field_pic, mut bottom_field) = (false, false);
    if !sps.frame_mbs_only {
        field_pic = r.flag()?;
        if field_pic {
            bottom_field = r.flag()?;
        }
    }
    let idr_pic_id = if idr { Some(r.ue()?) } else { None };
    let mut pic_order_cnt_lsb = None;
    let mut delta_pic_order_cnt_bottom = None;
    let mut delta_pic_order_cnt = [None, None];
    match sps.pic_order_cnt_type {
        0 => {
            pic_order_cnt_lsb = Some(r.bits(sps.log2_max_pic_order_cnt_lsb.unwrap_or(4))?);
            if pps.bottom_field_pic_order_in_frame_present && !field_pic {
                delta_pic_order_cnt_bottom = Some(r.se()?);
            }
        }
        1 => {
            if !sps.delta_pic_order_always_zero {
                delta_pic_order_cnt[0] = Some(r.se()?);
                if pps.bottom_field_pic_order_in_frame_present && !field_pic {
                    delta_pic_order_cnt[1] = Some(r.se()?);
                }
            }
        }
        _ => {}
    }
    let redundant_pic_cnt = if pps.redundant_pic_cnt_present {
        Some(r.ue()?)
    } else {
        None
    };
    let direct_spatial_mv_pred = if slice_type == SliceType::B {
        Some(r.flag()?)
    } else {
        None
    };
    let (mut num_l0, mut num_l1) = (pps.num_ref_idx_l0_default, pps.num_ref_idx_l1_default);
    if matches!(slice_type, SliceType::P | SliceType::Sp | SliceType::B) && r.flag()? {
        // num_ref_idx_active_override
        num_l0 = r.ue()? + 1;
        if slice_type == SliceType::B {
            num_l1 = r.ue()? + 1;
        }
        if num_l0 > 32 || num_l1 > 32 {
            return Err(invalid("active reference index count above 32"));
        }
    }
    if !matches!(slice_type, SliceType::I | SliceType::Si) {
        ref_pic_list_modification(&mut r)?;
        if slice_type == SliceType::B {
            ref_pic_list_modification(&mut r)?;
        }
    }
    if (pps.weighted_pred && matches!(slice_type, SliceType::P | SliceType::Sp))
        || (pps.weighted_bipred_idc == 1 && slice_type == SliceType::B)
    {
        pred_weight_table(&mut r, sps, num_l0, num_l1, slice_type == SliceType::B)?;
    }
    if header.nal_ref_idc != 0 {
        dec_ref_pic_marking(&mut r, idr)?;
    }
    let cabac_init_idc =
        if pps.entropy_coding_mode_cabac && !matches!(slice_type, SliceType::I | SliceType::Si) {
            Some(r.ue()?)
        } else {
            None
        };
    let slice_qp_delta = r.se()?;
    if slice_type == SliceType::Sp {
        r.flag()?; // sp_for_switch
    }
    if matches!(slice_type, SliceType::Sp | SliceType::Si) {
        r.se()?; // slice_qs_delta
    }
    let mut disable_deblocking_filter_idc = None;
    if pps.deblocking_filter_control_present {
        let idc = r.ue()?;
        disable_deblocking_filter_idc = Some(idc);
        if idc != 1 {
            r.se()?; // slice_alpha_c0_offset_div2
            r.se()?; // slice_beta_offset_div2
        }
    }
    Ok(SliceHeader {
        first_mb_in_slice,
        slice_type,
        all_slices_same_type: raw_type >= 5,
        pps_id,
        frame_num,
        field_pic,
        bottom_field,
        idr_pic_id,
        pic_order_cnt_lsb,
        delta_pic_order_cnt_bottom,
        delta_pic_order_cnt,
        redundant_pic_cnt,
        direct_spatial_mv_pred,
        num_ref_idx_l0_active: num_l0,
        num_ref_idx_l1_active: num_l1,
        cabac_init_idc,
        slice_qp_delta,
        slice_qp: pps.pic_init_qp + slice_qp_delta,
        disable_deblocking_filter_idc,
        header_bits: r.pos,
    })
}

/// One access unit's structural summary from an Annex B stream.
#[derive(Clone, Debug, PartialEq)]
pub struct AccessUnitInfo {
    pub nal_types: Vec<NalType>,
    pub slices: Vec<SliceHeader>,
    pub is_idr: bool,
}

/// Group an Annex B stream into access units and parse every
/// slice header. A new picture starts at an AUD, or at a slice
/// with `first_mb_in_slice == 0` whose frame number / POC /
/// IDR identity differs from the picture being accumulated.
/// SPS/PPS NALs encountered update the parameter sets in scope.
pub fn parse_annex_b_access_units(data: &[u8]) -> DecodeResult<Vec<AccessUnitInfo>> {
    let mut spss: Vec<Sps> = Vec::new();
    let mut ppss: Vec<Pps> = Vec::new();
    let mut units: Vec<AccessUnitInfo> = Vec::new();
    let mut current: Option<AccessUnitInfo> = None;
    let mut flush = |current: &mut Option<AccessUnitInfo>, units: &mut Vec<AccessUnitInfo>| {
        if let Some(au) = current.take() {
            if !au.slices.is_empty() {
                units.push(au);
            }
        }
    };
    for nal in split_annex_b(data) {
        let header = parse_nal_header(nal)?;
        match header.nal_type {
            NalType::Sps => {
                let sps = parse_sps(nal)?;
                spss.retain(|s| s.sps_id != sps.sps_id);
                spss.push(sps);
            }
            NalType::Pps => {
                let sps_id_hint = None;
                let pps = parse_pps(nal, sps_id_hint)?;
                // Re-parse with SPS for the extension block.
                let sps = spss.iter().find(|s| s.sps_id == pps.sps_id);
                let pps = parse_pps(nal, sps)?;
                ppss.retain(|p| p.pps_id != pps.pps_id);
                ppss.push(pps);
            }
            NalType::Aud => {
                flush(&mut current, &mut units);
                current = Some(AccessUnitInfo {
                    nal_types: vec![header.nal_type],
                    slices: Vec::new(),
                    is_idr: false,
                });
                continue;
            }
            t if t.is_slice() => {
                let slice = parse_slice_header(nal, &spss, &ppss)?;
                let new_picture = match &current {
                    None => true,
                    Some(au) => {
                        !au.slices.is_empty()
                            && slice.first_mb_in_slice == 0
                            && (au.is_idr != (t == NalType::IdrSlice)
                                || au.slices[0].frame_num != slice.frame_num
                                || au.slices[0].pic_order_cnt_lsb != slice.pic_order_cnt_lsb
                                || au.slices[0].idr_pic_id != slice.idr_pic_id)
                    }
                };
                if new_picture {
                    flush(&mut current, &mut units);
                    current = Some(AccessUnitInfo {
                        nal_types: Vec::new(),
                        slices: Vec::new(),
                        is_idr: t == NalType::IdrSlice,
                    });
                }
                let au = current.as_mut().expect("access unit started");
                au.is_idr |= t == NalType::IdrSlice;
                au.slices.push(slice);
            }
            _ => {}
        }
        if let Some(au) = &mut current {
            au.nal_types.push(header.nal_type);
        }
    }
    flush(&mut current, &mut units);
    Ok(units)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Fixtures: FFmpeg 8.1.2 libx264, testsrc2.
    // tone-h264-high.mp4: High profile, 128x96, 10 fps, 10
    // frames, B-frames, CABAC, GOP 5 (IDR at 0 and 5).
    // tone-h264-baseline.mp4: Constrained Baseline, 96x80,
    // 10 fps, 5 frames, no B-frames, CAVLC.
    // tone-h264-high.h264: Annex B copy of the High stream
    // (h264_mp4toannexb). Cross-checked with ffprobe stream /
    // frame output (profile, level, dims, pict types).
    const HIGH_MP4: &[u8] = include_bytes!("../tests/fixtures/tone-h264-high.mp4");
    const BASE_MP4: &[u8] = include_bytes!("../tests/fixtures/tone-h264-baseline.mp4");
    const HIGH_ANNEXB: &[u8] = include_bytes!("../tests/fixtures/tone-h264-high.h264");

    /// Extract the avcC record and sample payloads from an MP4
    /// fixture with a minimal box walk (test-only; the real
    /// demux lives in video.rs/mp4.rs).
    fn mp4_avcc_and_samples(data: &[u8]) -> (Vec<u8>, Vec<Vec<u8>>) {
        fn boxes<'a>(d: &'a [u8], mut s: usize, e: usize) -> Vec<(&'a [u8], usize, usize)> {
            let mut out = Vec::new();
            while s + 8 <= e {
                let sz = u32::from_be_bytes(d[s..s + 4].try_into().unwrap()) as usize;
                if sz < 8 || s + sz > e {
                    break;
                }
                out.push((&d[s + 4..s + 8], s + 8, s + sz));
                s += sz;
            }
            out
        }
        fn find<'a>(d: &'a [u8], path: &[&[u8]], s: usize, e: usize) -> Vec<(usize, usize)> {
            let mut out = Vec::new();
            for (typ, a, b) in boxes(d, s, e) {
                if typ == path[0] {
                    if path.len() == 1 {
                        out.push((a, b));
                    } else {
                        out.extend(find(d, &path[1..], a, b));
                    }
                }
            }
            out
        }
        let stsd = find(
            data,
            &[b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd"],
            0,
            data.len(),
        )[0];
        // stsd header 8, sample entry header 78, then children.
        let entry = stsd.0 + 8;
        let entry_size = u32::from_be_bytes(data[entry..entry + 4].try_into().unwrap()) as usize;
        let avcc = boxes(data, entry + 8 + 78, entry + entry_size)
            .into_iter()
            .find(|(t, _, _)| *t == b"avcC")
            .map(|(_, a, b)| data[a..b].to_vec())
            .expect("avcC present");
        // Samples via stsz + stco/stsc is overkill here: the
        // fixtures are single-chunk-per-sample faststart files,
        // so walk mdat by stsz sizes in order.
        let stsz = find(
            data,
            &[b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsz"],
            0,
            data.len(),
        )[0];
        let count = u32::from_be_bytes(data[stsz.0 + 8..stsz.0 + 12].try_into().unwrap()) as usize;
        let sizes: Vec<usize> = (0..count)
            .map(|i| {
                u32::from_be_bytes(
                    data[stsz.0 + 12 + i * 4..stsz.0 + 16 + i * 4]
                        .try_into()
                        .unwrap(),
                ) as usize
            })
            .collect();
        // These fixtures store samples contiguously in mdat in
        // decode order (verified against ffprobe packet
        // positions), so slice sequentially by stsz sizes.
        let mdat = find(data, &[b"mdat"], 0, data.len())[0];
        let mut pos = mdat.0;
        let samples = sizes
            .iter()
            .map(|&s| {
                let sample = data[pos..pos + s].to_vec();
                pos += s;
                sample
            })
            .collect();
        (avcc, samples)
    }

    #[test]
    fn avcc_sps_pps_high_profile() {
        let (avcc, _) = mp4_avcc_and_samples(HIGH_MP4);
        let cfg = parse_avcc(&avcc).unwrap();
        assert_eq!(cfg.profile_idc, 100);
        assert_eq!(cfg.level_idc, 10);
        assert_eq!(cfg.length_size, 4);
        assert_eq!(cfg.sps_nals.len(), 1);
        assert_eq!(cfg.pps_nals.len(), 1);
        assert_eq!(cfg.chroma_format_idc, Some(1));
        let sps = parse_sps(&cfg.sps_nals[0]).unwrap();
        assert_eq!(sps.profile_label(), "High");
        assert_eq!(sps.display_size(), (128, 96));
        assert_eq!(sps.chroma_format_idc, 1);
        assert_eq!(sps.bit_depth_luma, 8);
        assert!(sps.frame_mbs_only);
        assert_eq!(sps.pic_order_cnt_type, 0);
        assert!(sps.max_num_ref_frames >= 1);
        let pps = parse_pps(&cfg.pps_nals[0], Some(&sps)).unwrap();
        assert!(pps.entropy_coding_mode_cabac, "x264 High defaults to CABAC");
        assert_eq!(pps.num_slice_groups, 1);
        assert_eq!(pps.transform_8x8_mode, Some(true));
    }

    #[test]
    fn avcc_sps_pps_baseline_cavlc() {
        let (avcc, _) = mp4_avcc_and_samples(BASE_MP4);
        let cfg = parse_avcc(&avcc).unwrap();
        assert_eq!(cfg.profile_idc, 66);
        let sps = parse_sps(&cfg.sps_nals[0]).unwrap();
        assert_eq!(sps.profile_label(), "Constrained Baseline");
        assert_eq!(sps.display_size(), (96, 80));
        assert_eq!(sps.chroma_format_idc, 1, "implied for Baseline");
        let pps = parse_pps(&cfg.pps_nals[0], Some(&sps)).unwrap();
        assert!(!pps.entropy_coding_mode_cabac, "Baseline is CAVLC");
    }

    #[test]
    fn mp4_samples_slice_headers_match_ffprobe_pict_types() {
        // ffprobe presentation order is I B B P P I B P P P;
        // decode (sample) order with B-pyramid reordering is
        // I P B B P I P B P P, GOP 5.
        let (avcc, samples) = mp4_avcc_and_samples(HIGH_MP4);
        let cfg = parse_avcc(&avcc).unwrap();
        let sps = parse_sps(&cfg.sps_nals[0]).unwrap();
        let pps = parse_pps(&cfg.pps_nals[0], Some(&sps)).unwrap();
        assert_eq!(samples.len(), 10);
        let mut types = Vec::new();
        let mut frame_nums = Vec::new();
        for sample in &samples {
            for nal in split_length_prefixed(sample, cfg.length_size).unwrap() {
                let h = parse_nal_header(nal).unwrap();
                if h.nal_type.is_slice() {
                    let sh = parse_slice_header(
                        nal,
                        std::slice::from_ref(&sps),
                        std::slice::from_ref(&pps),
                    )
                    .unwrap();
                    assert_eq!(sh.first_mb_in_slice, 0);
                    assert!((0..=51).contains(&sh.slice_qp), "qp {}", sh.slice_qp);
                    types.push(sh.slice_type);
                    frame_nums.push(sh.frame_num);
                }
            }
        }
        assert_eq!(
            types,
            vec![
                SliceType::I,
                SliceType::P,
                SliceType::B,
                SliceType::B,
                SliceType::P,
                SliceType::I,
                SliceType::P,
                SliceType::B,
                SliceType::P,
                SliceType::P
            ]
        );
        // frame_num increments per reference picture, resets
        // at the second IDR (sample 5).
        assert_eq!(frame_nums[0], 0);
        assert_eq!(frame_nums[5], 0);
    }

    #[test]
    fn annex_b_access_units() {
        let units = parse_annex_b_access_units(HIGH_ANNEXB).unwrap();
        assert_eq!(units.len(), 10);
        assert!(units[0].is_idr);
        assert!(units[5].is_idr);
        assert_eq!(units[0].slices[0].slice_type, SliceType::I);
        assert_eq!(units[1].slices[0].slice_type, SliceType::P);
        // POC lsb steps by 2 per frame in presentation order;
        // decode order is I(0) P(6) B(2) B(4) P(8)...
        let pocs: Vec<u32> = units
            .iter()
            .map(|u| u.slices[0].pic_order_cnt_lsb.unwrap())
            .collect();
        assert_eq!(pocs[0], 0);
        assert!(pocs[1] > pocs[2]);
    }

    #[test]
    fn annex_b_and_length_prefixed_agree() {
        let (avcc, samples) = mp4_avcc_and_samples(HIGH_MP4);
        let cfg = parse_avcc(&avcc).unwrap();
        let mut mp4_slices = 0usize;
        for sample in &samples {
            for nal in split_length_prefixed(sample, cfg.length_size).unwrap() {
                if parse_nal_header(nal).unwrap().nal_type.is_slice() {
                    mp4_slices += 1;
                }
            }
        }
        let annex_slices = split_annex_b(HIGH_ANNEXB)
            .iter()
            .filter(|n| parse_nal_header(n).unwrap().nal_type.is_slice())
            .count();
        assert_eq!(mp4_slices, annex_slices);
        assert_eq!(mp4_slices, 10);
    }

    #[test]
    fn rbsp_unescape_and_golomb() {
        assert_eq!(
            rbsp_unescape(&[0, 0, 3, 1, 0, 0, 3, 0]),
            vec![0, 0, 1, 0, 0, 0]
        );
        // ue: 1->0, 010->1, 011->2, 00100->3 ; se: 1->0,010->1,011->-1
        let mut r = BitReader::new(&[0b1010_0110, 0b0100_0000]);
        assert_eq!(r.ue().unwrap(), 0);
        assert_eq!(r.ue().unwrap(), 1);
        assert_eq!(r.ue().unwrap(), 2);
        let mut r = BitReader::new(&[0b1010_0110]);
        assert_eq!(r.se().unwrap(), 0);
        assert_eq!(r.se().unwrap(), 1);
        assert_eq!(r.se().unwrap(), -1);
    }

    #[test]
    fn corrupt_inputs_refuse_not_panic() {
        assert!(parse_sps(&[]).is_err());
        assert!(parse_sps(&[0x67]).is_err());
        assert!(parse_sps(&[0xe7, 100, 0, 10]).is_err(), "forbidden bit");
        assert!(parse_pps(&[0x68, 0xff], None).is_err());
        assert!(parse_avcc(&[2, 100, 0, 10, 0xff, 0xe1, 0]).is_err());
        assert!(split_length_prefixed(&[0, 0, 0, 9, 0x65], 4).is_err());
        assert!(split_length_prefixed(&[0x65], 3).is_err());
        assert!(split_annex_b(&[1, 2, 3]).is_empty());
        // Every truncation + strided mutation of the Annex B
        // stream: parse must return, never panic.
        for cut in 0..HIGH_ANNEXB.len() {
            let _ = parse_annex_b_access_units(&HIGH_ANNEXB[..cut]);
        }
        let mut mutated = HIGH_ANNEXB.to_vec();
        for i in (0..mutated.len()).step_by(37) {
            mutated[i] ^= 0xff;
            let _ = parse_annex_b_access_units(&mutated);
            mutated[i] ^= 0xff;
        }
    }
}
