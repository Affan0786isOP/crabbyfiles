//! Opus SILK/Hybrid LP-layer parsing, stages 1-2 (RFC 6716
//! §4.2.2–§4.2.7.7) plus normalized-LSF reconstruction and
//! stabilization (§4.2.7.5.3–§4.2.7.5.4), LSF interpolation
//! (§4.2.7.5.5), LSF-to-LPC conversion with range and
//! prediction-gain limiting (§4.2.7.5.6–§4.2.7.5.8), the
//! LPC synthesis filter (§4.2.7.9.2), and first-frame
//! excitation decoding
//! (§4.2.7.8): config derivation, header bits (VAD + LBRR
//! flags), per-frame LBRR flags, stereo prediction weights
//! and mid-only flag, and the first SILK frame's indices
//! through frame type, subframe gains, normalized-LSF
//! stage-1 + stage-2 residuals (with backwards-prediction
//! residual dequantization), the reconstructed stabilized
//! NLSF vector in Q15, LSF interpolation factor, pitch
//! lag/contour, LTP periodicity/filter indices and taps,
//! LTP scaling, the LCG seed, and the decoded excitation.
//!
//! LSF interpolation is exact integer math over decoded
//! normalized LSF vectors ([`interpolate_lsf_q15`],
//! [`silk_lsf_halves`]). [`parse_silk_frame`] exposes the
//! current frame's reconstructed `lsf_q15` and factor;
//! interpolating against the previous frame needs
//! cross-frame state, which the caller supplies.
//!
//! Excitation decoding covers the first SILK frame: rate
//! level, per-shell-block pulse counts with the value-17
//! LSB escape, recursive shell pulse-location splits,
//! excitation LSBs, sign decoding, and the §4.2.7.8.6
//! reconstruction (quantization offset plus LCG dither)
//! yielding the Q23 excitation signal. That is the
//! excitation only — by itself it is not PCM.
//!
//! [`lsf_to_lpc_q12`] converts a normalized LSF vector to
//! the Q12 LPC coefficients of §4.2.7.5.6–§4.2.7.5.8, and
//! [`lpc_synthesize`] is the §4.2.7.9.2 synthesis filter.
//! [`synthesize_first_frame_lpc`] composes them with the
//! decoded gains and excitation for an unvoiced/inactive
//! first frame, where the LPC residual is exactly the
//! normalized excitation (§4.2.7.9.1). That output is
//! still not PCM: voiced frames need LTP synthesis and
//! rewhitening (not here, and refused rather than faked),
//! and stereo unmixing, the normative delay, resampling,
//! cross-frame state, and the Hybrid CELT high band are
//! all still missing. Only the first SILK frame is decoded:
//! later frames (second/third regular frame, side channel,
//! regular frame after an LBRR frame) follow it in the
//! stream and use state-dependent delta coding (gains,
//! pitch lag) this stage does not yet track. Nothing here
//! makes Opus `decodable()`; SILK/Hybrid PCM synthesis is
//! still missing and [`crate::ogg`] keeps saying so.
//!
//! Table provenance: every PDF below is transcribed from
//! RFC 6716 §4.2 (Tables 4, 6–14), the same normative-spec
//! source as the CELT tables in [`crate::celt`]. No
//! reference (BSD) or other implementation tables were
//! copied. Stage 2 adds Tables 15-22 and 26, 29-43 on the
//! same basis; the LSF reconstruction stage adds the
//! stage-1 codebook vectors (Tables 23-24) and minimum
//! spacings (Table 25); the excitation stage adds
//! Tables 44-53 (shell-block counts, rate-level /
//! pulse-count / shell-split / LSB / sign PDFs,
//! quantization offsets). The LSF-to-LPC stage uses the
//! §4.2.7.5.6 mathematical P/Q reconstruction (true
//! cosine, natural order) rather than transcribing the
//! Tables 27-28 piecewise-linear approximation, so it is
//! not bit-exact against `silk_NLSF2A`; the §4.2.7.5.7
//! range and §4.2.7.5.8 prediction-gain limiting are
//! exact.

use crate::celt::RangeDecoder;
use crate::decoder::{DecodeError, DecodeResult};
use crate::opus::OpusMode;

/// Decode one symbol from a PDF whose entries sum to 256.
/// Zero-probability symbols at either end are trimmed first:
/// their inverse-CDF entries would be 256 or repeat 0, which
/// [`RangeDecoder::icdf`]'s `u8` table cannot represent (the
/// frame-type and LBRR PDFs both start with a zero).
fn dec_pdf(dec: &mut RangeDecoder<'_>, pdf: &[u16]) -> usize {
    let first = pdf.iter().position(|p| *p > 0).unwrap_or(0);
    let last = pdf.iter().rposition(|p| *p > 0).unwrap_or(first);
    let mut icdf = Vec::with_capacity(last - first + 1);
    let mut acc = 256u16;
    for p in &pdf[first..=last] {
        acc -= p;
        icdf.push(acc as u8);
    }
    first + dec.icdf(&icdf, 8)
}

/// Per-frame LBRR flag PDFs (RFC Table 4), indexed by
/// frames-per-packet minus 2 (40 ms, then 60 ms). The symbol
/// is the flag bitmask, LSB = first 20 ms frame; symbol 0
/// has probability 0 when the header LBRR flag is set.
const LBRR_FLAGS_PDF: [&[u16]; 2] = [&[0, 53, 53, 150], &[0, 41, 20, 29, 41, 15, 28, 82]];

/// Stereo prediction weight PDFs (RFC Table 6): stage 1
/// jointly codes both weights' high parts, stages 2 and 3
/// code each weight's low part and interpolation offset.
const STEREO_STAGE1_PDF: [u16; 25] = [
    7, 2, 1, 1, 1, 10, 24, 8, 1, 1, 3, 23, 92, 23, 3, 1, 1, 8, 24, 10, 1, 1, 1, 2, 7,
];
const STEREO_STAGE2_PDF: [u16; 3] = [85, 86, 85];
const STEREO_STAGE3_PDF: [u16; 5] = [51, 51, 52, 51, 51];
/// Stereo weight table in Q13 (RFC Table 7); 16 entries so
/// indices 0..=14 can interpolate toward the next entry.
const STEREO_WEIGHTS_Q13: [i32; 16] = [
    -13732, -10050, -8266, -7526, -6500, -5000, -2950, -820, 820, 2950, 5000, 6500, 7526, 8266,
    10050, 13732,
];
/// Mid-only flag PDF (RFC Table 8): symbol 1 = side skipped.
const MID_ONLY_PDF: [u16; 2] = [192, 64];

/// Frame-type PDFs (RFC Table 9), indexed by VAD active.
/// Symbol = 2 * signal_type + quant_offset_type (Table 10).
const FRAME_TYPE_PDF: [[u16; 6]; 2] = [[26, 230, 0, 0, 0, 0], [0, 0, 24, 74, 148, 10]];

/// Independent gain MSB PDFs by signal type (RFC Table 11);
/// the 3 LSBs use the uniform PDF of Table 12.
const GAIN_MSB_PDF: [[u16; 8]; 3] = [
    [32, 112, 68, 29, 12, 1, 1, 1],
    [2, 17, 45, 60, 62, 47, 19, 4],
    [1, 3, 26, 71, 94, 50, 9, 2],
];
/// Delta gain PDF (RFC Table 13), symbols 0..=40.
const DELTA_GAIN_PDF: [u16; 41] = [
    6, 5, 11, 31, 132, 21, 8, 4, 3, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
];

/// LSF stage-1 PDFs (RFC Table 14), indexed
/// `[wideband][voiced]`; NB/MB share the order-10 tables,
/// WB/SWB/FB the order-16 tables. 32-entry codebook.
const LSF_STAGE1_PDF: [[[u16; 32]; 2]; 2] = [
    [
        [
            44, 34, 30, 19, 21, 12, 11, 3, 3, 2, 16, 2, 2, 1, 5, 2, 1, 3, 3, 1, 1, 2, 2, 2, 3, 1,
            9, 9, 2, 7, 2, 1,
        ],
        [
            1, 10, 1, 8, 3, 8, 8, 14, 13, 14, 1, 14, 12, 13, 11, 11, 12, 11, 10, 10, 11, 8, 9, 8,
            7, 8, 1, 1, 6, 1, 6, 5,
        ],
    ],
    [
        [
            31, 21, 3, 17, 1, 8, 17, 4, 1, 18, 16, 4, 2, 3, 1, 10, 1, 3, 16, 11, 16, 2, 2, 3, 2,
            11, 1, 4, 9, 8, 7, 3,
        ],
        [
            1, 4, 16, 5, 18, 11, 5, 14, 15, 1, 3, 12, 13, 14, 14, 6, 14, 12, 2, 6, 1, 12, 12, 11,
            10, 3, 10, 5, 1, 1, 1, 3,
        ],
    ],
];

/// LSF stage-2 PDFs (RFC Tables 15-16), `[wideband][codebook]`;
/// symbol - 4 is the residual index, +/-4 escapes via Table 19.
const LSF_STAGE2_PDF: [[[u16; 9]; 8]; 2] = [
    [
        [1, 1, 1, 15, 224, 11, 1, 1, 1],
        [1, 1, 2, 34, 183, 32, 1, 1, 1],
        [1, 1, 4, 42, 149, 55, 2, 1, 1],
        [1, 1, 8, 52, 123, 61, 8, 1, 1],
        [1, 3, 16, 53, 101, 74, 6, 1, 1],
        [1, 3, 17, 55, 90, 73, 15, 1, 1],
        [1, 7, 24, 53, 74, 67, 26, 3, 1],
        [1, 1, 18, 63, 78, 58, 30, 6, 1],
    ],
    [
        [1, 1, 1, 9, 232, 9, 1, 1, 1],
        [1, 1, 2, 28, 186, 35, 1, 1, 1],
        [1, 1, 3, 42, 152, 53, 2, 1, 1],
        [1, 1, 10, 49, 126, 65, 2, 1, 1],
        [1, 4, 19, 48, 100, 77, 5, 1, 1],
        [1, 1, 14, 54, 100, 72, 12, 1, 1],
        [1, 1, 15, 61, 87, 61, 25, 4, 1],
        [1, 7, 21, 50, 77, 81, 17, 1, 1],
    ],
];
/// LSF stage-2 codebook selection (RFC Tables 17-18): one
/// letter per coefficient, a-h for NB/MB, i-p for WB, indexed
/// by stage-1 index. (Table 17's row 6 is mislabelled "g" in
/// the RFC; it is I1 = 6.)
const LSF_STAGE2_SELECT_NB: [&str; 32] = [
    "aaaaaaaaaa",
    "bdbccbcbbb",
    "cbbbbbbbbb",
    "bccccbcbbb",
    "cddddccccc",
    "afddccccbb",
    "accccccccb",
    "cdgeeefeff",
    "ceffefegee",
    "ceehefeffe",
    "edddcdcccc",
    "bffgefefff",
    "chegffffff",
    "chfffffgfe",
    "ddfeefefee",
    "cddffeeeee",
    "ceegefefff",
    "cfegfffefe",
    "chefefefff",
    "cfeghgfgfe",
    "dghegffgef",
    "chgeeefeff",
    "effeggfgfe",
    "cffgfgegee",
    "efffdheffe",
    "cdeffgeffe",
    "cdcddecddd",
    "bbcccccdcc",
    "effgggfgef",
    "dffeeeeddc",
    "cfdhffeefe",
    "eefefgfgfe",
];
const LSF_STAGE2_SELECT_WB: [&str; 32] = [
    "iiiiiiiiiiiiiiii",
    "klllllkkkkkjjjil",
    "knnlpmmnknmnnmll",
    "ikjkkjjjjjiiiiij",
    "ionmompnmmmnnmml",
    "ilnnmllnllllllkm",
    "iiiiiiiiiiiiiiii",
    "ikolpknlmnnmllkl",
    "iokoomnmonmmnlll",
    "kjiiiiiiiiiiiiii",
    "ijiiiiiiiiiiiiij",
    "kklmnlllllllkkjl",
    "kkllmllllllllkjl",
    "lmmmommnlnmmnmlm",
    "iomnmpnkonpmmlnl",
    "ijijjjjjjjiiiiji",
    "jonpnmnlmnmmmllm",
    "jllmmllnkllnnnlm",
    "kllkkklkjkjkjjjm",
    "iklnllkkkjjiiiii",
    "lmlnllkkjjjjjkkm",
    "kolppmnmnlnllkll",
    "klnoolnlmmllllkm",
    "jllmmmmlnnnljjjj",
    "knloompmmnlmmlll",
    "iojjiiiiiiiiiiii",
    "ioolnnknnlmppmmm",
    "llplnmlllkklllkl",
    "iijiiikjkjjkkkjj",
    "ilklnllklkjiijij",
    "lnnmpnllklkkjiji",
    "klnlmlllkjkomiii",
];
/// LSF index extension PDF (RFC Table 19).
const LSF_EXT_PDF: [u16; 7] = [156, 60, 24, 9, 4, 2, 1];
/// LSF prediction weights Q8 (RFC Table 20): columns A, B for
/// NB/MB coefficients 0..=8, C, D for WB coefficients 0..=14.
const LSF_PRED_Q8: [[i32; 15]; 4] = [
    [
        179, 138, 140, 148, 151, 149, 153, 151, 163, 0, 0, 0, 0, 0, 0,
    ],
    [116, 67, 82, 59, 92, 72, 100, 89, 92, 0, 0, 0, 0, 0, 0],
    [
        175, 148, 160, 176, 178, 173, 174, 164, 177, 174, 196, 182, 198, 192, 182,
    ],
    [
        68, 62, 66, 60, 72, 117, 85, 90, 118, 136, 151, 142, 160, 142, 155,
    ],
];
/// Prediction-weight selection (RFC Tables 21-22), A/B or C/D
/// per coefficient, indexed by stage-1 index.
const LSF_PRED_SELECT_NB: [&str; 32] = [
    "ABAAAAAAA",
    "BAAAAAAAA",
    "AAAAAAAAA",
    "BBBAAAABA",
    "ABAAAAAAA",
    "ABAAAAAAA",
    "BABBAAABA",
    "ABBAABBAA",
    "AABBABABB",
    "AABBAABBB",
    "AAAAAAAAA",
    "ABABBBBBA",
    "ABABBBBBA",
    "ABBBBBBBA",
    "BABBABBBB",
    "ABBBBBABA",
    "AABBABABA",
    "AABBBABBB",
    "ABBAABBBA",
    "AAABBBABA",
    "ABBAABABA",
    "ABBAAABBA",
    "AAAAABBBB",
    "AABBAAABB",
    "AAABABBBB",
    "ABBBBBBBA",
    "AAAAAAAAA",
    "AAAAAAAAA",
    "AABABBABA",
    "BAABAAAAA",
    "AAABBABAB",
    "BABBABBBB",
];
const LSF_PRED_SELECT_WB: [&str; 32] = [
    "CCCCCCCCCCCCCCD",
    "CCCCCCCCCCCCCCC",
    "CCDCCDDDCDDDDCC",
    "CCCCCCCCCCCCDCC",
    "CDDCDCDDCDDDDDC",
    "CCDCCCCCCCCCCCC",
    "DCCCCCCCCCCDCDC",
    "CDDCCCDCDDDCDCD",
    "CDCDDCDCDCDDDDD",
    "CCCCCCCCCCCCCCD",
    "CDCCCCCCCCCCCCC",
    "CCDCDDDDDDDCDCC",
    "CCDCCDCDCDCCDCC",
    "CCCCDDCDCDDDDCC",
    "CDCCCDDCDDDCDDD",
    "CCDDCCCCCCCCDDC",
    "CDDCDCDDDDDCDCC",
    "CCDCCCCDCCDDDCC",
    "CCCCCCCCCCCCCCD",
    "CCCCCCCCCCCCDCC",
    "CCCCCCCCCCCCCCC",
    "CDCDCDDCDCDCDDC",
    "CCDDDDCDDCCDDCC",
    "CDDCDCDCDCCCCDC",
    "CCCDDCDCDDDDDDD",
    "CCCCCCCCCCCCCCD",
    "CDDCCCDDCCDDDDD",
    "CCCCCDCDDDDCDDD",
    "CCCCCCCCCCCCCCD",
    "CCCCCCCCCCCCCCD",
    "DCCCCCCCCCCDCCC",
    "CCDCCDDDCCDCCDC",
];
/// Stage-1 normalized-LSF codebook vectors in Q8, NB/MB
/// (RFC Table 23), indexed by stage-1 index.
const LSF_CODEBOOK_NB_Q8: [[u8; 10]; 32] = [
    [12, 35, 60, 83, 108, 132, 157, 180, 206, 228],
    [15, 32, 55, 77, 101, 125, 151, 175, 201, 225],
    [19, 42, 66, 89, 114, 137, 162, 184, 209, 230],
    [12, 25, 50, 72, 97, 120, 147, 172, 200, 223],
    [26, 44, 69, 90, 114, 135, 159, 180, 205, 225],
    [13, 22, 53, 80, 106, 130, 156, 180, 205, 228],
    [15, 25, 44, 64, 90, 115, 142, 168, 196, 222],
    [19, 24, 62, 82, 100, 120, 145, 168, 190, 214],
    [22, 31, 50, 79, 103, 120, 151, 170, 203, 227],
    [21, 29, 45, 65, 106, 124, 150, 171, 196, 224],
    [30, 49, 75, 97, 121, 142, 165, 186, 209, 229],
    [19, 25, 52, 70, 93, 116, 143, 166, 192, 219],
    [26, 34, 62, 75, 97, 118, 145, 167, 194, 217],
    [25, 33, 56, 70, 91, 113, 143, 165, 196, 223],
    [21, 34, 51, 72, 97, 117, 145, 171, 196, 222],
    [20, 29, 50, 67, 90, 117, 144, 168, 197, 221],
    [22, 31, 48, 66, 95, 117, 146, 168, 196, 222],
    [24, 33, 51, 77, 116, 134, 158, 180, 200, 224],
    [21, 28, 70, 87, 106, 124, 149, 170, 194, 217],
    [26, 33, 53, 64, 83, 117, 152, 173, 204, 225],
    [27, 34, 65, 95, 108, 129, 155, 174, 210, 225],
    [20, 26, 72, 99, 113, 131, 154, 176, 200, 219],
    [34, 43, 61, 78, 93, 114, 155, 177, 205, 229],
    [23, 29, 54, 97, 124, 138, 163, 179, 209, 229],
    [30, 38, 56, 89, 118, 129, 158, 178, 200, 231],
    [21, 29, 49, 63, 85, 111, 142, 163, 193, 222],
    [27, 48, 77, 103, 133, 158, 179, 196, 215, 232],
    [29, 47, 74, 99, 124, 151, 176, 198, 220, 237],
    [33, 42, 61, 76, 93, 121, 155, 174, 207, 225],
    [29, 53, 87, 112, 136, 154, 170, 188, 208, 227],
    [24, 30, 52, 84, 131, 150, 166, 186, 203, 229],
    [37, 48, 64, 84, 104, 118, 156, 177, 201, 230],
];
/// Stage-1 normalized-LSF codebook vectors in Q8, WB
/// (RFC Table 24), indexed by stage-1 index.
const LSF_CODEBOOK_WB_Q8: [[u8; 16]; 32] = [
    [
        7, 23, 38, 54, 69, 85, 100, 116, 131, 147, 162, 178, 193, 208, 223, 239,
    ],
    [
        13, 25, 41, 55, 69, 83, 98, 112, 127, 142, 157, 171, 187, 203, 220, 236,
    ],
    [
        15, 21, 34, 51, 61, 78, 92, 106, 126, 136, 152, 167, 185, 205, 225, 240,
    ],
    [
        10, 21, 36, 50, 63, 79, 95, 110, 126, 141, 157, 173, 189, 205, 221, 237,
    ],
    [
        17, 20, 37, 51, 59, 78, 89, 107, 123, 134, 150, 164, 184, 205, 224, 240,
    ],
    [
        10, 15, 32, 51, 67, 81, 96, 112, 129, 142, 158, 173, 189, 204, 220, 236,
    ],
    [
        8, 21, 37, 51, 65, 79, 98, 113, 126, 138, 155, 168, 179, 192, 209, 218,
    ],
    [
        12, 15, 34, 55, 63, 78, 87, 108, 118, 131, 148, 167, 185, 203, 219, 236,
    ],
    [
        16, 19, 32, 36, 56, 79, 91, 108, 118, 136, 154, 171, 186, 204, 220, 237,
    ],
    [
        11, 28, 43, 58, 74, 89, 105, 120, 135, 150, 165, 180, 196, 211, 226, 241,
    ],
    [
        6, 16, 33, 46, 60, 75, 92, 107, 123, 137, 156, 169, 185, 199, 214, 225,
    ],
    [
        11, 19, 30, 44, 57, 74, 89, 105, 121, 135, 152, 169, 186, 202, 218, 234,
    ],
    [
        12, 19, 29, 46, 57, 71, 88, 100, 120, 132, 148, 165, 182, 199, 216, 233,
    ],
    [
        17, 23, 35, 46, 56, 77, 92, 106, 123, 134, 152, 167, 185, 204, 222, 237,
    ],
    [
        14, 17, 45, 53, 63, 75, 89, 107, 115, 132, 151, 171, 188, 206, 221, 240,
    ],
    [
        9, 16, 29, 40, 56, 71, 88, 103, 119, 137, 154, 171, 189, 205, 222, 237,
    ],
    [
        16, 19, 36, 48, 57, 76, 87, 105, 118, 132, 150, 167, 185, 202, 218, 236,
    ],
    [
        12, 17, 29, 54, 71, 81, 94, 104, 126, 136, 149, 164, 182, 201, 221, 237,
    ],
    [
        15, 28, 47, 62, 79, 97, 115, 129, 142, 155, 168, 180, 194, 208, 223, 238,
    ],
    [
        8, 14, 30, 45, 62, 78, 94, 111, 127, 143, 159, 175, 192, 207, 223, 239,
    ],
    [
        17, 30, 49, 62, 79, 92, 107, 119, 132, 145, 160, 174, 190, 204, 220, 235,
    ],
    [
        14, 19, 36, 45, 61, 76, 91, 108, 121, 138, 154, 172, 189, 205, 222, 238,
    ],
    [
        12, 18, 31, 45, 60, 76, 91, 107, 123, 138, 154, 171, 187, 204, 221, 236,
    ],
    [
        13, 17, 31, 43, 53, 70, 83, 103, 114, 131, 149, 167, 185, 203, 220, 237,
    ],
    [
        17, 22, 35, 42, 58, 78, 93, 110, 125, 139, 155, 170, 188, 206, 224, 240,
    ],
    [
        8, 15, 34, 50, 67, 83, 99, 115, 131, 146, 162, 178, 193, 209, 224, 239,
    ],
    [
        13, 16, 41, 66, 73, 86, 95, 111, 128, 137, 150, 163, 183, 206, 225, 241,
    ],
    [
        17, 25, 37, 52, 63, 75, 92, 102, 119, 132, 144, 160, 175, 191, 212, 231,
    ],
    [
        19, 31, 49, 65, 83, 100, 117, 133, 147, 161, 174, 187, 200, 213, 227, 242,
    ],
    [
        18, 31, 52, 68, 88, 103, 117, 126, 138, 149, 163, 177, 192, 207, 223, 239,
    ],
    [
        16, 29, 47, 61, 76, 90, 106, 119, 133, 147, 161, 176, 193, 209, 224, 240,
    ],
    [
        15, 21, 35, 50, 61, 73, 86, 97, 110, 119, 129, 141, 175, 198, 218, 237,
    ],
];
/// Minimum NLSF spacing in Q15 (RFC Table 25); entry `k` is
/// the minimum `NLSF[k] - NLSF[k-1]`, with `NLSF[-1] = 0`
/// and `NLSF[d_LPC] = 32768`, hence `d_LPC + 1` entries.
const LSF_DELTA_MIN_NB_Q15: [i32; 11] = [250, 3, 6, 3, 3, 3, 4, 3, 3, 3, 461];
const LSF_DELTA_MIN_WB_Q15: [i32; 17] =
    [100, 3, 40, 3, 3, 3, 5, 14, 14, 10, 11, 3, 8, 9, 7, 3, 347];
/// LSF interpolation factor PDF (RFC Table 26), 20 ms only.
const LSF_INTERP_PDF: [u16; 5] = [13, 22, 29, 11, 181];
/// Pitch lag high-part PDF (RFC Table 29).
const PITCH_LAG_HIGH_PDF: [u16; 32] = [
    3, 3, 6, 11, 21, 30, 32, 19, 11, 10, 12, 13, 13, 12, 11, 9, 8, 7, 6, 4, 2, 2, 2, 1, 1, 1, 1, 1,
    1, 1, 1, 1,
];
/// Pitch contour PDFs (RFC Table 32): [NB10, NB20, MBWB10, MBWB20].
const PITCH_CONTOUR_PDF: [&[u16]; 4] = [
    &[143, 50, 63],
    &[68, 12, 21, 17, 19, 22, 30, 24, 17, 16, 10],
    &[91, 46, 39, 19, 14, 12, 8, 7, 6, 5, 5, 4],
    &[
        33, 22, 18, 16, 15, 14, 14, 13, 13, 10, 9, 9, 8, 6, 6, 6, 5, 4, 4, 4, 3, 3, 3, 2, 2, 2, 2,
        2, 2, 2, 1, 1, 1, 1,
    ],
];
/// Pitch contour offsets (RFC Tables 33-36), same order.
const PITCH_CONTOUR_NB10: [[i32; 2]; 3] = [[0, 0], [1, 0], [0, 1]];
const PITCH_CONTOUR_NB20: [[i32; 4]; 11] = [
    [0, 0, 0, 0],
    [2, 1, 0, -1],
    [-1, 0, 1, 2],
    [-1, 0, 0, 1],
    [-1, 0, 0, 0],
    [0, 0, 0, 1],
    [0, 0, 1, 1],
    [1, 1, 0, 0],
    [1, 0, 0, 0],
    [0, 0, 0, -1],
    [1, 0, 0, -1],
];
const PITCH_CONTOUR_MBWB10: [[i32; 2]; 12] = [
    [0, 0],
    [0, 1],
    [1, 0],
    [-1, 1],
    [1, -1],
    [-1, 2],
    [2, -1],
    [-2, 2],
    [2, -2],
    [-2, 3],
    [3, -2],
    [-3, 3],
];
const PITCH_CONTOUR_MBWB20: [[i32; 4]; 34] = [
    [0, 0, 0, 0],
    [0, 0, 1, 1],
    [1, 1, 0, 0],
    [-1, 0, 0, 0],
    [0, 0, 0, 1],
    [1, 0, 0, 0],
    [-1, 0, 0, 1],
    [0, 0, 0, -1],
    [-1, 0, 1, 2],
    [1, 0, 0, -1],
    [-2, -1, 1, 2],
    [2, 1, 0, -1],
    [-2, 0, 0, 2],
    [-2, 0, 1, 3],
    [2, 1, -1, -2],
    [-3, -1, 1, 3],
    [2, 0, 0, -2],
    [3, 1, 0, -2],
    [-3, -1, 2, 4],
    [-4, -1, 1, 4],
    [3, 1, -1, -3],
    [-4, -1, 2, 5],
    [4, 2, -1, -3],
    [4, 1, -1, -4],
    [-5, -1, 2, 6],
    [5, 2, -1, -4],
    [-6, -2, 2, 6],
    [-5, -2, 2, 5],
    [6, 2, -1, -5],
    [-7, -2, 3, 8],
    [6, 2, -2, -6],
    [5, 2, -2, -5],
    [8, 3, -2, -7],
    [-9, -3, 3, 9],
];
/// LTP periodicity PDF (RFC Table 37) and filter PDFs (Table 38).
const LTP_PERIODICITY_PDF: [u16; 3] = [77, 80, 99];
const LTP_FILTER_PDF: [&[u16]; 3] = [
    &[185, 15, 13, 13, 9, 9, 6, 6],
    &[57, 34, 21, 20, 15, 13, 12, 13, 10, 10, 9, 10, 9, 8, 7, 8],
    &[
        15, 16, 14, 12, 12, 12, 11, 11, 11, 10, 9, 9, 9, 9, 8, 8, 8, 8, 7, 7, 6, 6, 5, 4, 5, 4, 4,
        4, 3, 4, 3, 2,
    ],
];
/// LTP 5-tap filter codebooks Q7 (RFC Tables 39-41).
const LTP_TAPS: [&[[i32; 5]]; 3] = [
    &[
        [4, 6, 24, 7, 5],
        [0, 0, 2, 0, 0],
        [12, 28, 41, 13, -4],
        [-9, 15, 42, 25, 14],
        [1, -2, 62, 41, -9],
        [-10, 37, 65, -4, 3],
        [-6, 4, 66, 7, -8],
        [16, 14, 38, -3, 33],
    ],
    &[
        [13, 22, 39, 23, 12],
        [-1, 36, 64, 27, -6],
        [-7, 10, 55, 43, 17],
        [1, 1, 8, 1, 1],
        [6, -11, 74, 53, -9],
        [-12, 55, 76, -12, 8],
        [-3, 3, 93, 27, -4],
        [26, 39, 59, 3, -8],
        [2, 0, 77, 11, 9],
        [-8, 22, 44, -6, 7],
        [40, 9, 26, 3, 9],
        [-7, 20, 101, -7, 4],
        [3, -8, 42, 26, 0],
        [-15, 33, 68, 2, 23],
        [-2, 55, 46, -2, 15],
        [3, -1, 21, 16, 41],
    ],
    &[
        [-6, 27, 61, 39, 5],
        [-11, 42, 88, 4, 1],
        [-2, 60, 65, 6, -4],
        [-1, -5, 73, 56, 1],
        [-9, 19, 94, 29, -9],
        [0, 12, 99, 6, 4],
        [8, -19, 102, 46, -13],
        [3, 2, 13, 3, 2],
        [9, -21, 84, 72, -18],
        [-11, 46, 104, -22, 8],
        [18, 38, 48, 23, 0],
        [-16, 70, 83, -21, 11],
        [5, -11, 117, 22, -8],
        [-6, 23, 117, -12, 3],
        [3, -8, 95, 28, 4],
        [-10, 15, 77, 60, -15],
        [-1, 4, 124, 2, -4],
        [3, 38, 84, 24, -25],
        [2, 13, 42, 13, 31],
        [21, -4, 56, 46, -1],
        [-1, 35, 79, -13, 19],
        [-7, 65, 88, -9, -14],
        [20, 4, 81, 49, -29],
        [20, 0, 75, 3, -17],
        [5, -9, 44, 92, -8],
        [1, -3, 22, 69, 31],
        [-6, 95, 41, -12, 5],
        [39, 67, 16, -4, 1],
        [0, -6, 120, 55, -36],
        [-13, 44, 122, 4, -24],
        [81, 5, 11, 3, 7],
        [2, 0, 9, 10, 88],
    ],
];
/// LTP scaling PDF (RFC Table 42); values Q14.
const LTP_SCALING_PDF: [u16; 3] = [128, 64, 64];
const LTP_SCALING_Q14: [i32; 3] = [15565, 12288, 8192];

/// Excitation rate-level PDFs (RFC Table 45), indexed by
/// voiced (inactive/unvoiced share row 0). Symbol 0..=8.
const RATE_LEVEL_PDF: [[u16; 9]; 2] = [
    [15, 51, 12, 46, 45, 13, 33, 27, 14],
    [33, 30, 36, 17, 34, 49, 18, 21, 18],
];
/// Pulse-count PDFs per shell block (RFC Table 46),
/// indexed by rate level 0..=10. Symbol 0..=16 is the
/// pulse count; 17 is the extra-LSB escape (probability
/// 0 at the special level 10, capping LSBs at 10).
const PULSE_COUNT_PDF: [[u16; 18]; 11] = [
    [131, 74, 25, 8, 3, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
    [58, 93, 60, 23, 7, 3, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
    [43, 51, 46, 33, 24, 16, 11, 8, 6, 3, 3, 3, 2, 1, 1, 2, 1, 2],
    [17, 52, 71, 57, 31, 12, 5, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1],
    [6, 21, 41, 53, 49, 35, 21, 11, 6, 3, 2, 2, 1, 1, 1, 1, 1, 1],
    [
        7, 14, 22, 28, 29, 28, 25, 20, 17, 13, 11, 9, 7, 5, 4, 4, 3, 10,
    ],
    [2, 5, 14, 29, 42, 46, 41, 31, 19, 11, 6, 3, 2, 1, 1, 1, 1, 1],
    [
        1, 2, 4, 10, 19, 29, 35, 37, 34, 28, 20, 14, 8, 5, 4, 2, 2, 2,
    ],
    [
        1, 2, 2, 5, 9, 14, 20, 24, 27, 28, 26, 23, 20, 15, 11, 8, 6, 15,
    ],
    [1, 1, 1, 6, 27, 58, 56, 39, 25, 14, 10, 6, 3, 3, 2, 1, 1, 2],
    [2, 1, 6, 27, 58, 56, 39, 25, 14, 10, 6, 3, 3, 2, 1, 1, 2, 0],
];
/// Shell split PDFs (RFC Tables 47-50): for partition
/// sizes 16/8/4/2 and pulse counts 1..=16, the PDF of
/// how many pulses fall in the left half (0..=count).
const SHELL_SPLIT_PDF: [[&[u16]; 16]; 4] = [
    [
        &[126, 130],
        &[56, 142, 58],
        &[25, 101, 104, 26],
        &[12, 60, 108, 64, 12],
        &[7, 35, 84, 87, 37, 6],
        &[4, 20, 59, 86, 63, 21, 3],
        &[3, 12, 38, 72, 75, 42, 12, 2],
        &[2, 8, 25, 54, 73, 59, 27, 7, 1],
        &[2, 5, 17, 39, 63, 65, 42, 18, 4, 1],
        &[1, 4, 12, 28, 49, 63, 54, 30, 11, 3, 1],
        &[1, 4, 8, 20, 37, 55, 57, 41, 22, 8, 2, 1],
        &[1, 3, 7, 15, 28, 44, 53, 48, 33, 16, 6, 1, 1],
        &[1, 2, 6, 12, 21, 35, 47, 48, 40, 25, 12, 5, 1, 1],
        &[1, 1, 4, 10, 17, 27, 37, 47, 43, 33, 21, 9, 4, 1, 1],
        &[1, 1, 1, 8, 14, 22, 33, 40, 43, 38, 28, 16, 8, 1, 1, 1],
        &[1, 1, 1, 1, 13, 18, 27, 36, 41, 41, 34, 24, 14, 1, 1, 1, 1],
    ],
    [
        &[127, 129],
        &[53, 149, 54],
        &[22, 105, 106, 23],
        &[11, 61, 111, 63, 10],
        &[6, 35, 86, 88, 36, 5],
        &[4, 20, 59, 87, 62, 21, 3],
        &[3, 13, 40, 71, 73, 41, 13, 2],
        &[3, 9, 27, 53, 70, 56, 28, 9, 1],
        &[3, 8, 19, 37, 57, 61, 44, 20, 6, 1],
        &[3, 7, 15, 28, 44, 54, 49, 33, 17, 5, 1],
        &[1, 7, 13, 22, 34, 46, 48, 38, 28, 14, 4, 1],
        &[1, 1, 11, 22, 27, 35, 42, 47, 33, 25, 10, 1, 1],
        &[1, 1, 6, 14, 26, 37, 43, 43, 37, 26, 14, 6, 1, 1],
        &[1, 1, 4, 10, 20, 31, 40, 42, 40, 31, 20, 10, 4, 1, 1],
        &[1, 1, 3, 8, 16, 26, 35, 38, 38, 35, 26, 16, 8, 3, 1, 1],
        &[1, 1, 2, 6, 12, 21, 30, 36, 38, 36, 30, 21, 12, 6, 2, 1, 1],
    ],
    [
        &[127, 129],
        &[49, 157, 50],
        &[20, 107, 109, 20],
        &[11, 60, 113, 62, 10],
        &[7, 36, 84, 87, 36, 6],
        &[6, 24, 57, 82, 60, 23, 4],
        &[5, 18, 39, 64, 68, 42, 16, 4],
        &[6, 14, 29, 47, 61, 52, 30, 14, 3],
        &[1, 15, 23, 35, 51, 50, 40, 30, 10, 1],
        &[1, 1, 21, 32, 42, 52, 46, 41, 18, 1, 1],
        &[1, 6, 16, 27, 36, 42, 42, 36, 27, 16, 6, 1],
        &[1, 5, 12, 21, 31, 38, 40, 38, 31, 21, 12, 5, 1],
        &[1, 3, 9, 17, 26, 34, 38, 38, 34, 26, 17, 9, 3, 1],
        &[1, 3, 7, 14, 22, 29, 34, 36, 34, 29, 22, 14, 7, 3, 1],
        &[1, 2, 5, 10, 17, 25, 32, 36, 36, 32, 25, 17, 10, 5, 2, 1],
        &[1, 1, 4, 9, 15, 21, 28, 32, 34, 32, 28, 21, 15, 9, 4, 1, 1],
    ],
    [
        &[128, 128],
        &[42, 172, 42],
        &[21, 107, 107, 21],
        &[12, 60, 112, 61, 11],
        &[8, 34, 86, 86, 35, 7],
        &[8, 23, 55, 90, 55, 20, 5],
        &[5, 15, 38, 72, 72, 36, 15, 3],
        &[6, 12, 27, 52, 77, 47, 20, 10, 5],
        &[6, 19, 28, 35, 40, 40, 35, 28, 19, 6],
        &[4, 14, 22, 31, 37, 40, 37, 31, 22, 14, 4],
        &[3, 10, 18, 26, 33, 38, 38, 33, 26, 18, 10, 3],
        &[2, 8, 13, 21, 29, 36, 38, 36, 29, 21, 13, 8, 2],
        &[1, 5, 10, 17, 25, 32, 38, 38, 32, 25, 17, 10, 5, 1],
        &[1, 4, 7, 13, 21, 29, 35, 36, 35, 29, 21, 13, 7, 4, 1],
        &[1, 2, 5, 10, 17, 25, 32, 36, 36, 32, 25, 17, 10, 5, 2, 1],
        &[1, 2, 4, 7, 13, 21, 28, 34, 36, 34, 28, 21, 13, 7, 4, 2, 1],
    ],
];
/// Excitation LSB PDF (RFC Table 51).
const EXCITATION_LSB_PDF: [u16; 2] = [136, 120];
/// Excitation sign PDFs (RFC Table 52), indexed
/// `[signal_type][quant_offset_high][min(pulse_count, 6)]`;
/// symbol 0 negates the coefficient.
const SIGN_PDF: [[[[u16; 2]; 7]; 2]; 3] = [
    [
        [
            [2, 254],
            [207, 49],
            [189, 67],
            [179, 77],
            [174, 82],
            [163, 93],
            [157, 99],
        ],
        [
            [58, 198],
            [245, 11],
            [238, 18],
            [232, 24],
            [225, 31],
            [220, 36],
            [211, 45],
        ],
    ],
    [
        [
            [1, 255],
            [210, 46],
            [190, 66],
            [178, 78],
            [169, 87],
            [162, 94],
            [152, 104],
        ],
        [
            [48, 208],
            [242, 14],
            [235, 21],
            [224, 32],
            [214, 42],
            [205, 51],
            [190, 66],
        ],
    ],
    [
        [
            [1, 255],
            [162, 94],
            [152, 104],
            [147, 109],
            [144, 112],
            [141, 115],
            [138, 118],
        ],
        [
            [8, 248],
            [203, 53],
            [187, 69],
            [176, 80],
            [168, 88],
            [161, 95],
            [154, 102],
        ],
    ],
];
/// Excitation quantization offsets Q23 (RFC Table 53),
/// indexed `[signal_type][quant_offset_high]`.
const QUANT_OFFSET_Q23: [[i32; 2]; 3] = [[25, 60], [25, 60], [8, 25]];

/// SILK parameters derived from a TOC config (RFC 6716
/// Table 2 and §4.2.2). `None` for CELT configs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SilkConfig {
    pub mode: OpusMode,
    /// Audio bandwidth label: NB, MB, WB, SWB, or FB.
    pub bandwidth: &'static str,
    /// Internal SILK sample rate in Hz (8/12/16 kHz; Hybrid
    /// SILK always runs at 16 kHz).
    pub internal_rate: u32,
    /// Duration of one SILK frame in ms (10 or 20; 40/60 ms
    /// Opus frames carry 2/3 SILK frames of 20 ms).
    pub silk_frame_ms: u32,
    /// SILK frames per Opus frame (1, 2, or 3).
    pub frames_per_packet: usize,
    /// 5 ms subframes per SILK frame (2 or 4).
    pub subframes: usize,
    /// LPC order: 10 for NB/MB, 16 for WB and Hybrid.
    pub lpc_order: usize,
}

pub fn silk_config(config: u8) -> Option<SilkConfig> {
    let (bandwidth, internal_rate, lpc_order) = match config {
        0..=3 => ("NB", 8_000, 10),
        4..=7 => ("MB", 12_000, 10),
        8..=11 => ("WB", 16_000, 16),
        12..=13 => ("SWB", 16_000, 16),
        14..=15 => ("FB", 16_000, 16),
        _ => return None,
    };
    // Within each SILK bandwidth group the configs cycle
    // 10/20/40/60 ms; Hybrid has only 10/20 ms.
    let (silk_frame_ms, frames_per_packet) = match config % 4 {
        0 => (10, 1),
        1 => (20, 1),
        2 if config < 12 => (20, 2),
        _ if config < 12 => (20, 3),
        2 => (10, 1),
        _ => (20, 1),
    };
    Some(SilkConfig {
        mode: OpusMode::from_config(config),
        bandwidth,
        internal_rate,
        silk_frame_ms,
        frames_per_packet,
        subframes: if silk_frame_ms == 10 { 2 } else { 4 },
        lpc_order,
    })
}

/// Signal type of a SILK frame (RFC Table 10).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SilkSignalType {
    Inactive,
    Unvoiced,
    Voiced,
}

/// Pitch/LTP parameters of a voiced first SILK frame
/// (RFC §4.2.7.6). The first frame of its type always uses
/// absolute lag coding and carries LTP scaling.
#[derive(Clone, Debug, PartialEq)]
pub struct SilkPitch {
    /// Primary pitch lag in internal-rate samples.
    pub primary_lag: i32,
    pub contour_index: usize,
    /// Per-subframe pitch lags, contour applied and clamped
    /// to the bandwidth's lag range.
    pub subframe_lags: Vec<i32>,
    pub periodicity_index: usize,
    pub ltp_filter_indices: Vec<usize>,
    /// Per-subframe 5-tap LTP filters, Q7.
    pub ltp_taps_q7: Vec<[i32; 5]>,
    pub ltp_scaling_q14: i32,
}

/// Decoded excitation of one SILK frame (RFC §4.2.7.8).
/// This is the excitation signal only: LPC/LTP synthesis
/// has not been applied, so neither vector is PCM.
#[derive(Clone, Debug, PartialEq)]
pub struct SilkExcitation {
    /// Rate level, 0..=8 (§4.2.7.8.1).
    pub rate_level: usize,
    /// Shell blocks of 16 samples (RFC Table 44).
    pub shell_blocks: usize,
    /// Pulse count per shell block, 0..=16, before any
    /// extra LSBs (§4.2.7.8.2). The sign PDF is selected
    /// by this count, LSBs excluded.
    pub pulse_counts: Vec<usize>,
    /// Extra LSBs per coefficient in each block, 0..=10.
    pub lsb_counts: Vec<usize>,
    /// Signed raw excitation `e_raw` (§4.2.7.8.5), one
    /// value per frame sample at the internal rate. For
    /// 10 ms MB frames the final 8 coded samples of the
    /// last shell block are parsed and discarded, as the
    /// RFC specifies, so this is 120 values, not 128.
    pub raw: Vec<i32>,
    /// Reconstructed excitation `e_Q23` (§4.2.7.8.6):
    /// quantization offset applied and LCG-dithered.
    pub excitation_q23: Vec<i32>,
}

/// Indices and excitation of the first SILK frame in an
/// Opus frame, decoded through the end of its excitation.
/// Later frames in the packet are not decoded yet.
#[derive(Clone, Debug, PartialEq)]
pub struct SilkFirstFrame {
    /// True when this is an LBRR (FEC) frame rather than a
    /// regular frame; LBRR frames precede regular frames.
    pub lbrr: bool,
    /// True when this frame is the side channel (only when a
    /// side LBRR frame is present without a mid LBRR frame).
    pub side_channel: bool,
    /// Stereo prediction weights in Q13 (mid frame of a
    /// stereo Opus frame only).
    pub stereo_weights_q13: Option<(i32, i32)>,
    /// Mid-only flag when signalled: `Some(true)` means the
    /// side frame is skipped for this interval.
    pub mid_only: Option<bool>,
    pub signal_type: SilkSignalType,
    /// Quantization offset type: false = low, true = high.
    pub quant_offset_high: bool,
    /// Per-subframe log gains, 0..=63 (RFC §4.2.7.4).
    pub log_gains: Vec<u8>,
    /// Per-subframe linear gains in Q16, dequantized exactly
    /// as RFC §4.2.7.4 specifies.
    pub gains_q16: Vec<i32>,
    /// Normalized-LSF stage-1 codebook index, 0..=31.
    pub lsf_stage1: usize,
    /// LSF stage-2 residual indices I2[k], -10..=10, one per
    /// LPC coefficient.
    pub lsf_stage2: Vec<i32>,
    /// Backwards-prediction residual dequantized, Q10
    /// (RFC §4.2.7.5.2), weighted by the inverse-harmonic-
    /// mean weights during reconstruction.
    pub lsf_residual_q10: Vec<i32>,
    /// Reconstructed normalized LSF coefficients in Q15,
    /// stabilized (RFC §4.2.7.5.3–§4.2.7.5.4): strictly
    /// increasing, each gap (including to 0 and to 32768)
    /// at least the Table 25 minimum for the bandwidth.
    /// Interpolation against the previous frame is the
    /// caller's cross-frame state ([`silk_lsf_halves`]);
    /// not yet converted to LPC coefficients.
    pub lsf_q15: Vec<i32>,
    /// LSF interpolation factor w_Q2, 0..=4 (20 ms frames
    /// only; `None` for 10 ms).
    pub lsf_interp_q2: Option<usize>,
    /// Pitch/LTP parameters (voiced frames only).
    pub pitch: Option<SilkPitch>,
    /// LCG seed, 0..=3 (RFC §4.2.7.7).
    pub lcg_seed: usize,
    /// Decoded excitation (RFC §4.2.7.8).
    pub excitation: SilkExcitation,
}

/// Parsed SILK/Hybrid LP layer of one Opus frame (stages
/// 1-2, LSF reconstruction, first-frame excitation).
#[derive(Clone, Debug, PartialEq)]
pub struct SilkFrame {
    pub config: SilkConfig,
    pub stereo: bool,
    /// VAD flags per channel (mid, then side when stereo),
    /// one per SILK frame in the packet.
    pub vad: Vec<Vec<bool>>,
    /// Header LBRR flag per channel.
    pub lbrr_present: Vec<bool>,
    /// Per-frame LBRR bitmask per channel (bit i = LBRR
    /// frame for interval i); 0 when no LBRR.
    pub lbrr_flags: Vec<u8>,
    pub first_frame: SilkFirstFrame,
    /// Range-decoder bits consumed through the first
    /// frame's excitation (`tell()`), against `frame_bits`
    /// total. For a packet whose only SILK frame this is
    /// (mono, no LBRR, not Hybrid) the remainder is just
    /// range-coder finalization/padding.
    pub bits_consumed: i32,
    pub frame_bits: usize,
}

/// Normalized LSF vectors for the two halves of a SILK
/// frame, Q15 (RFC §4.2.7.5.5). For a 20 ms frame the
/// first half (subframes 0-1) may be interpolated from the
/// previous frame; the second half (subframes 2-3) always
/// uses the current frame's LSFs. For a 10 ms frame both
/// halves are the current frame's LSFs.
#[derive(Clone, Debug, PartialEq)]
pub struct SilkLsfHalves {
    pub first_half_q15: Vec<i32>,
    pub second_half_q15: Vec<i32>,
    /// Factor actually applied (4 when ignored after reset).
    pub effective_w_q2: usize,
}

/// A decoded normalized LSF vector: LPC order 10 (NB/MB)
/// or 16 (WB/Hybrid), strictly increasing Q15 values in
/// the open interval (0, 1) — the shape reconstruction +
/// stabilization (§4.2.7.5.3-4) guarantee.
fn validate_lsf_q15(name: &str, lsf_q15: &[i32]) -> DecodeResult<()> {
    if !matches!(lsf_q15.len(), 10 | 16) {
        return Err(DecodeError::Invalid(format!(
            "{name} LSF order {} is not 10 or 16",
            lsf_q15.len()
        )));
    }
    if lsf_q15.iter().any(|v| *v <= 0 || *v >= 32_768) {
        return Err(DecodeError::Invalid(format!(
            "{name} LSF values must lie in (0, 32768) Q15"
        )));
    }
    if lsf_q15.windows(2).any(|w| w[1] <= w[0]) {
        return Err(DecodeError::Invalid(format!(
            "{name} LSF values must be strictly increasing"
        )));
    }
    Ok(())
}

/// Interpolate normalized LSFs exactly as RFC 6716
/// §4.2.7.5.5 specifies, in Q15 integer arithmetic:
///
/// `n1[k] = n0[k] + ((w_Q2 * (n2[k] - n0[k])) >> 2)`
///
/// where `n0` is the previous coded frame's LSF vector in
/// the same channel, `n2` the current frame's, and `w_Q2`
/// the decoded interpolation factor (0..=4; 4 = no
/// interpolation, yielding `n2`). The shift is arithmetic,
/// so negative deltas round toward negative infinity,
/// matching the RFC's integer formula bit for bit.
///
/// Both inputs must be valid decoded LSF vectors (see
/// [`validate_lsf_q15`]) of the same order. The result is
/// componentwise between the inputs and stays strictly
/// increasing with each gap at least the smaller of the
/// two input gaps, so a stabilized pair stays stabilized
/// at that spacing. This is interpolation math only:
/// reconstruction from stage-1/stage-2 indices is
/// [`reconstruct_lsf_q15`] (exposed per frame as
/// `SilkFirstFrame::lsf_q15`), and no LPC/PCM claim is
/// made.
pub fn interpolate_lsf_q15(
    prev_q15: &[i32],
    curr_q15: &[i32],
    w_q2: usize,
) -> DecodeResult<Vec<i32>> {
    if w_q2 > 4 {
        return Err(DecodeError::Invalid(format!(
            "LSF interpolation factor {w_q2} is not in 0..=4"
        )));
    }
    validate_lsf_q15("previous", prev_q15)?;
    validate_lsf_q15("current", curr_q15)?;
    if prev_q15.len() != curr_q15.len() {
        return Err(DecodeError::Invalid(format!(
            "LSF order mismatch: previous {} vs current {}",
            prev_q15.len(),
            curr_q15.len()
        )));
    }
    let w = w_q2 as i64;
    Ok(prev_q15
        .iter()
        .zip(curr_q15)
        .map(|(n0, n2)| n0 + ((w * (*n2 as i64 - *n0 as i64)) >> 2) as i32)
        .collect())
}

/// Resolve the LSF vectors for both halves of a SILK frame
/// (RFC §4.2.7.5.5), given the previous coded frame's LSFs
/// in the same channel (`None` after a reset / for the
/// first frame, when the decoded factor is ignored and
/// the current LSFs are used throughout), the current
/// frame's LSFs, the decoded interpolation factor
/// (`SilkFirstFrame::lsf_interp_q2`: `Some` for 20 ms
/// frames, `None` for 10 ms), and the subframe count
/// (2 for 10 ms, 4 for 20 ms).
pub fn silk_lsf_halves(
    prev_q15: Option<&[i32]>,
    curr_q15: &[i32],
    interp_q2: Option<usize>,
    subframes: usize,
) -> DecodeResult<SilkLsfHalves> {
    validate_lsf_q15("current", curr_q15)?;
    if let Some(prev) = prev_q15 {
        validate_lsf_q15("previous", prev)?;
        if prev.len() != curr_q15.len() {
            return Err(DecodeError::Invalid(format!(
                "LSF order mismatch: previous {} vs current {}",
                prev.len(),
                curr_q15.len()
            )));
        }
    }
    let first_half_q15 = match (subframes, interp_q2) {
        // 10 ms: no factor is coded, no interpolation.
        (2, None) => curr_q15.to_vec(),
        (2, Some(_)) => {
            return Err(DecodeError::Invalid(
                "10 ms SILK frames carry no LSF interpolation factor".into(),
            ))
        }
        (4, None) => {
            return Err(DecodeError::Invalid(
                "20 ms SILK frames require an LSF interpolation factor".into(),
            ))
        }
        (4, Some(w_q2)) => match prev_q15 {
            // First frame / after reset: factor decoded but
            // ignored, current LSFs used (still range-checked
            // so a corrupt factor cannot pass silently).
            None => {
                if w_q2 > 4 {
                    return Err(DecodeError::Invalid(format!(
                        "LSF interpolation factor {w_q2} is not in 0..=4"
                    )));
                }
                curr_q15.to_vec()
            }
            Some(prev) => interpolate_lsf_q15(prev, curr_q15, w_q2)?,
        },
        _ => {
            return Err(DecodeError::Invalid(format!(
                "SILK subframe count {subframes} is not 2 or 4"
            )))
        }
    };
    let effective_w_q2 = match (subframes, interp_q2, prev_q15) {
        (4, Some(w), Some(_)) => w,
        _ => 4,
    };
    Ok(SilkLsfHalves {
        first_half_q15,
        second_half_q15: curr_q15.to_vec(),
        effective_w_q2,
    })
}

/// LPC coefficients converted from normalized LSFs
/// (RFC §4.2.7.5.6–§4.2.7.5.8), ready for the synthesis
/// filter of §4.2.7.9.2: `A(z) = 1 - sum_k a[k] z^-(k+1)`
/// with `a[k] = a_q12[k] / 4096`.
#[derive(Clone, Debug, PartialEq)]
pub struct SilkLpcCoefficients {
    /// Final LPC coefficients in Q12, one per LPC order
    /// (10 for NB/MB, 16 for WB/Hybrid), each in the
    /// signed 16-bit range the range limiting guarantees.
    pub a_q12: Vec<i32>,
    /// Bandwidth-expansion rounds the §4.2.7.5.7 range
    /// limiting needed (0 for ordinary decoded LSFs;
    /// clustered LSFs can need several, up to 10).
    pub range_expansion_rounds: usize,
    /// Bandwidth-expansion rounds the §4.2.7.5.8
    /// prediction-gain limiting needed (0 when the filter
    /// already passes the stability checks, up to 16).
    pub prediction_gain_expansion_rounds: usize,
}

/// One step of the §4.2.7.5.6 polynomial recurrence:
/// given the first `k` coefficients `prev` (Q16) of the
/// product of the first `k` root pairs, return the first
/// `k + 1` coefficients after multiplying by the next
/// pair `(1 - 2*cos(pi*n) z^-1 + z^-2)`, where `c_q17`
/// is `cos(pi*n)` in Q17 (the Q17-in-Q16 scaling supplies
/// the factor of 2). Coefficients past the stored prefix
/// follow from the product's symmetry, as the RFC notes.
fn lsf_poly_step(prev_q16: &[i64], c_q17: i64, k: usize) -> Vec<i64> {
    debug_assert_eq!(prev_q16.len(), k + 1);
    let at = |j: i64| -> i64 {
        if j < 0 {
            0
        } else if (j as usize) <= k {
            prev_q16[j as usize]
        } else {
            // prev[k + 1] = prev[k - 1] by symmetry.
            prev_q16[k - 1]
        }
    };
    (0..=k + 1)
        .map(|j| {
            let j = j as i64;
            at(j) + at(j - 2) - ((c_q17 * at(j - 1) + 32_768) >> 16)
        })
        .collect()
}

/// Bandwidth expansion (`silk_bwexpander_32`, RFC
/// §4.2.7.5.7): scale `a32_q17[k]` by `sc0^(k+1)` in Q16
/// fixed point, moving every pole toward the origin by
/// the chirp factor `sc0 / 65536`.
fn bandwidth_expand(a32_q17: &mut [i64], sc_q16_0: i64) {
    let mut sc_q16 = sc_q16_0;
    for coeff in a32_q17.iter_mut() {
        *coeff = (*coeff * sc_q16) >> 16;
        sc_q16 = (sc_q16_0 * sc_q16 + 32_768) >> 16;
    }
}

/// Stability check of §4.2.7.5.8
/// (`silk_LPC_inverse_pred_gain_QA`): DC response plus
/// the fixed-point Levinson recurrence over the Q12
/// coefficients that synthesis will actually use. True
/// only when every reflection coefficient is bounded
/// away from 1 and the inverse prediction gain stays
/// above roughly 1/10000.
fn lpc_filter_stable(a32_q17: &[i64]) -> bool {
    let a_q12: Vec<i64> = a32_q17.iter().map(|a| (a + 16) >> 5).collect();
    if a_q12.iter().sum::<i64>() > 4096 {
        return false;
    }
    let order = a_q12.len();
    let mut inv_gain_q30: i64 = 1 << 30;
    let mut row_q24: Vec<i64> = a_q12.iter().map(|a| a << 12).collect();
    for k in (0..order).rev() {
        if row_q24[k].abs() > 16_773_022 {
            return false;
        }
        let rc_q31 = (-row_q24[k]) << 7;
        let div_q30 = (1i64 << 30) - ((rc_q31 * rc_q31) >> 32);
        inv_gain_q30 = ((inv_gain_q30 * div_q30) >> 32) << 2;
        if inv_gain_q30 < 107_374 {
            return false;
        }
        if k == 0 {
            break;
        }
        // Multiplicative inverse of div_q30, computed the
        // RFC's fixed-point way (b1 = ilog(div), the bit
        // length, ranging 20..=31 for a filter that got
        // this far; div_q30 is positive because the
        // reflection bound above keeps rc^2 below 2^62).
        if div_q30 <= 0 {
            return false;
        }
        let b1 = 64 - div_q30.leading_zeros() as i64;
        let b2 = b1 - 16;
        let inv_qb2 = ((1i64 << 29) - 1) / (div_q30 >> (b2 + 1));
        let err_q29 = (1i64 << 29) - (((div_q30 << (15 - b2)) * inv_qb2) >> 16);
        let gain_qb1 = (inv_qb2 << 16) + ((err_q29 * inv_qb2) >> 13);
        row_q24 = (0..k)
            .map(|n| {
                let num_q24 = row_q24[n] - ((row_q24[k - n - 1] * rc_q31 + (1i64 << 30)) >> 31);
                (num_q24 * gain_qb1 + (1i64 << (b1 - 1))) >> b1
            })
            .collect();
    }
    true
}

/// Range limiting (§4.2.7.5.7, up to 10 bandwidth-
/// expansion rounds plus the 10th-round saturation)
/// followed by prediction-gain limiting (§4.2.7.5.8, up
/// to 16 further rounds; the last zeroes the filter).
/// Both operate on the Q17 coefficients exactly as the
/// RFC formulas specify; only the final Q12 values are
/// returned.
fn limit_lpc_coefficients(mut a32_q17: Vec<i64>) -> SilkLpcCoefficients {
    let mut range_expansion_rounds = 0;
    for _ in 0..10 {
        // Largest-magnitude coefficient, ties to the
        // lowest index.
        let (k, maxabs_q17) =
            a32_q17
                .iter()
                .enumerate()
                .map(|(k, a)| (k, a.abs()))
                .fold(
                    (0, -1i64),
                    |best, cur| if cur.1 > best.1 { cur } else { best },
                );
        let maxabs_q12 = ((maxabs_q17 + 16) >> 5).min(163_838);
        if maxabs_q12 <= 32_767 {
            break;
        }
        let sc_q16_0 =
            65_470 - (((maxabs_q12 - 32_767) << 14) / ((maxabs_q12 * (k as i64 + 1)) >> 2));
        bandwidth_expand(&mut a32_q17, sc_q16_0);
        range_expansion_rounds += 1;
        if range_expansion_rounds == 10 {
            // Saturation after the 10th round, in the Q12
            // domain, converted back to Q17 for the
            // prediction-gain stage.
            for coeff in a32_q17.iter_mut() {
                *coeff = ((*coeff + 16) >> 5).clamp(-32_768, 32_767) << 5;
            }
        }
    }
    let mut prediction_gain_expansion_rounds = 0;
    for i in 0..16 {
        if lpc_filter_stable(&a32_q17) {
            break;
        }
        bandwidth_expand(&mut a32_q17, 65_536 - (2i64 << i));
        prediction_gain_expansion_rounds += 1;
    }
    SilkLpcCoefficients {
        a_q12: a32_q17
            .iter()
            .map(|a| (((a + 16) >> 5).clamp(-32_768, 32_767)) as i32)
            .collect(),
        range_expansion_rounds,
        prediction_gain_expansion_rounds,
    }
}

/// Convert normalized LSF coefficients (Q15, as
/// reconstructed by [`reconstruct_lsf_q15`] and
/// interpolated by [`silk_lsf_halves`]) to LPC
/// coefficients (RFC §4.2.7.5.6–§4.2.7.5.8).
///
/// The even LSFs are the conjugate root pairs of the
/// symmetric polynomial `P(z) = (1 + z^-1) * prod
/// (1 - 2cos(pi*n[2k]) z^-1 + z^-2)`, the odd LSFs those
/// of the anti-symmetric `Q(z)` with `(1 - z^-1)`, and
/// `A(z) = (P(z) + Q(z)) / 2 = 1 - sum_k a[k] z^-(k+1)`.
/// This evaluates that mathematical reconstruction
/// directly — true cosine rounded to Q17, LSFs in
/// natural order, the RFC's Q16 polynomial recurrence —
/// rather than transcribing the ordering/cosine tables
/// (Tables 27-28) `silk_NLSF2A()` uses for its
/// piecewise-linear approximation. The coefficients are
/// therefore mathematically correct but not bit-exact
/// against the reference fixed-point approximation (see
/// the module docs); the §4.2.7.5.7 range limiting and
/// §4.2.7.5.8 prediction-gain limiting that follow are
/// the RFC's exact fixed-point formulas, so the result
/// always fits Q12 in 16 bits and passes the RFC
/// stability checks.
pub fn lsf_to_lpc_q12(lsf_q15: &[i32]) -> DecodeResult<SilkLpcCoefficients> {
    validate_lsf_q15("input", lsf_q15)?;
    let order = lsf_q15.len();
    let half = order / 2;
    let c_q17: Vec<i64> = lsf_q15
        .iter()
        .map(|n| {
            ((std::f64::consts::PI * f64::from(*n) / 32_768.0).cos() * 131_072.0).round() as i64
        })
        .collect();
    let mut p_q16 = vec![1i64 << 16, -c_q17[0]];
    let mut q_q16 = vec![1i64 << 16, -c_q17[1]];
    for k in 1..half {
        p_q16 = lsf_poly_step(&p_q16, c_q17[2 * k], k);
        q_q16 = lsf_poly_step(&q_q16, c_q17[2 * k + 1], k);
    }
    // The (1 + z^-1) / (1 - z^-1) factors and the 1/2:
    // sums and differences of adjacent P/Q coefficients,
    // promoted from Q16 to Q17.
    let mut a32_q17 = vec![0i64; order];
    for k in 0..half {
        let q_diff = q_q16[k + 1] - q_q16[k];
        let p_sum = p_q16[k + 1] + p_q16[k];
        a32_q17[k] = -q_diff - p_sum;
        a32_q17[order - k - 1] = q_diff - p_sum;
    }
    Ok(limit_lpc_coefficients(a32_q17))
}

/// LPC synthesis filter (RFC §4.2.7.9.2), floating point
/// as that section describes it (reconstruction need not
/// be bit-exact):
///
/// `lpc[i] = (gain_q16 / 65536) * res[i]
///           + sum_k (a_q12[k] / 4096) * lpc[i - k - 1]`
///
/// `history` holds the last `a_q12.len()` unclamped
/// synthesis outputs in chronological order (oldest
/// first, so `history[order - 1]` is `lpc[i - 1]`; zeros
/// after a reset) and is updated in place to the final
/// `order` outputs, so subframes and frames chain
/// exactly as the RFC's saved state does. The returned
/// samples are unclamped `lpc[i]`; the caller clamps to
/// `[-1.0, 1.0]` for the nominal output while the
/// history keeps the unclamped values, per §4.2.7.9.2.
pub fn lpc_synthesize(
    a_q12: &[i32],
    gain_q16: i32,
    residual: &[f64],
    history: &mut [f64],
) -> DecodeResult<Vec<f64>> {
    let order = a_q12.len();
    if !matches!(order, 10 | 16) {
        return Err(DecodeError::Invalid(format!(
            "LPC order {order} is not 10 or 16"
        )));
    }
    if a_q12.iter().any(|a| !(-32_768..=32_767).contains(a)) {
        return Err(DecodeError::Invalid(
            "LPC coefficients must fit Q12 in 16 bits".into(),
        ));
    }
    if gain_q16 < 0 {
        return Err(DecodeError::Invalid(format!(
            "subframe gain {gain_q16} Q16 is negative"
        )));
    }
    if history.len() != order {
        return Err(DecodeError::Invalid(format!(
            "LPC history length {} does not match order {order}",
            history.len()
        )));
    }
    if residual
        .iter()
        .chain(history.iter())
        .any(|v| !v.is_finite())
    {
        return Err(DecodeError::Invalid(
            "LPC residual/history must be finite".into(),
        ));
    }
    let gain = f64::from(gain_q16) / 65_536.0;
    let mut state: Vec<f64> = history.to_vec();
    let mut out = Vec::with_capacity(residual.len());
    for &res in residual {
        let mut sample = gain * res;
        for (k, a) in a_q12.iter().enumerate() {
            sample += f64::from(*a) / 4096.0 * state[order - 1 - k];
        }
        out.push(sample);
        state.remove(0);
        state.push(sample);
    }
    history.copy_from_slice(&state);
    Ok(out)
}

/// Compose the LPC stage for the first SILK frame of a
/// packet: LSF halves (§4.2.7.5.5, against the caller's
/// previous-frame LSFs) to LPC coefficients, then LPC
/// synthesis (§4.2.7.9.2) driven by the decoded
/// excitation and per-subframe gains, from zero history
/// (first frame after a reset), clamped to the nominal
/// `[-1.0, 1.0]` output range.
///
/// Only unvoiced/inactive frames are composed: there the
/// LPC residual is exactly `e_Q23 / 2^23` (§4.2.7.9.1).
/// A voiced frame's residual additionally passes through
/// LTP synthesis with rewhitening, which is not
/// implemented yet, so voiced frames are an honest
/// `Unsupported` error rather than excitation passed off
/// as a residual. Even for unvoiced frames this is not
/// PCM playback: it is one frame at the internal SILK
/// rate, with no stereo unmixing, normative delay,
/// resampling, Hybrid CELT band, or cross-frame state
/// (including the previous-frame gain clamp), and the
/// LPC coefficients carry the non-bit-exact cosine
/// caveat of [`lsf_to_lpc_q12`]. Opus stays indexed-only.
pub fn synthesize_first_frame_lpc(
    frame: &SilkFrame,
    prev_lsf_q15: Option<&[i32]>,
) -> DecodeResult<Vec<f64>> {
    let first = &frame.first_frame;
    if first.signal_type == SilkSignalType::Voiced {
        return Err(DecodeError::Unsupported(
            "voiced SILK frame needs LTP synthesis/rewhitening \
             (RFC 6716 4.2.7.9.1), not yet implemented; the \
             excitation is not the LPC residual"
                .into(),
        ));
    }
    if first.lsf_q15.len() != frame.config.lpc_order {
        return Err(DecodeError::Invalid(format!(
            "LSF order {} does not match config LPC order {}",
            first.lsf_q15.len(),
            frame.config.lpc_order
        )));
    }
    let subframes = frame.config.subframes;
    let excitation = &first.excitation.excitation_q23;
    if first.gains_q16.len() != subframes || excitation.len() % subframes != 0 {
        return Err(DecodeError::Invalid(
            "gains/excitation do not divide into subframes".into(),
        ));
    }
    let halves = silk_lsf_halves(prev_lsf_q15, &first.lsf_q15, first.lsf_interp_q2, subframes)?;
    let first_half = lsf_to_lpc_q12(&halves.first_half_q15)?;
    let second_half = lsf_to_lpc_q12(&halves.second_half_q15)?;
    let per_subframe = excitation.len() / subframes;
    let mut history = vec![0.0f64; frame.config.lpc_order];
    let mut out = Vec::with_capacity(excitation.len());
    for sub in 0..subframes {
        // Subframes 0-1 use the (possibly interpolated)
        // first-half coefficients, 2-3 the current
        // frame's; a 10 ms frame has only subframes 0-1
        // and both halves are the current LSFs anyway.
        let a_q12 = if sub < 2 {
            &first_half.a_q12
        } else {
            &second_half.a_q12
        };
        let residual: Vec<f64> = excitation[sub * per_subframe..(sub + 1) * per_subframe]
            .iter()
            .map(|e| f64::from(*e) / 8_388_608.0)
            .collect();
        let synthesized = lpc_synthesize(a_q12, first.gains_q16[sub], &residual, &mut history)?;
        out.extend(synthesized.iter().map(|v| v.clamp(-1.0, 1.0)));
    }
    Ok(out)
}

/// Cross-frame normalized-LSF state for one channel
/// (RFC 6716 §4.2.7.5.5): most recent coded frame's
/// stabilized vector. Fresh/reset/uncoded-side state has
/// no previous vector, so the next 20 ms factor is ignored
/// (effective 4). State machinery only; not yet fed from a
/// streaming packet sequence.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SilkLsfState {
    previous_q15: Option<Vec<i32>>,
}

impl SilkLsfState {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn reset(&mut self) {
        self.previous_q15 = None;
    }
    pub fn note_uncoded_side_frame(&mut self) {
        self.previous_q15 = None;
    }
    pub fn previous_q15(&self) -> Option<&[i32]> {
        self.previous_q15.as_deref()
    }
    pub fn advance_20ms(&mut self, current_q15: &[i32], w_q2: usize) -> Option<SilkLsfHalves> {
        if w_q2 > 4 || validate_lsf_q15("current", current_q15).is_err() {
            return None;
        }
        if let Some(prev) = &self.previous_q15 {
            if prev.len() != current_q15.len() {
                return None;
            }
        }
        let halves =
            silk_lsf_halves(self.previous_q15.as_deref(), current_q15, Some(w_q2), 4).ok()?;
        self.previous_q15 = Some(current_q15.to_vec());
        Some(halves)
    }
    pub fn advance_10ms(&mut self, current_q15: &[i32]) -> Option<Vec<i32>> {
        if validate_lsf_q15("current", current_q15).is_err() {
            return None;
        }
        if let Some(prev) = &self.previous_q15 {
            if prev.len() != current_q15.len() {
                return None;
            }
        }
        self.previous_q15 = Some(current_q15.to_vec());
        Some(current_q15.to_vec())
    }
}

fn signal_index(signal_type: SilkSignalType) -> usize {
    match signal_type {
        SilkSignalType::Inactive => 0,
        SilkSignalType::Unvoiced => 1,
        SilkSignalType::Voiced => 2,
    }
}

/// Shell blocks per SILK frame (RFC Table 44). 10 ms MB
/// codes 8 blocks (128 samples) for a 120-sample frame;
/// the final 8 samples are parsed and discarded.
fn shell_blocks(cfg: &SilkConfig) -> usize {
    // By internal rate, so Hybrid SWB/FB (16 kHz SILK)
    // take the WB row of Table 44.
    match (cfg.internal_rate, cfg.silk_frame_ms) {
        (8_000, 10) => 5,
        (12_000, 10) => 8,
        (16_000, 10) => 10,
        (8_000, _) => 10,
        (12_000, _) => 15,
        _ => 20,
    }
}

/// Shell split decoding (§4.2.7.8.3): recursively split
/// a partition's pulse count into left/right halves
/// (16 -> 8 -> 4 -> 2 -> 1 samples), decoding the left
/// half's splits before the right half's (preorder).
/// Zero-pulse partitions code nothing. `out` is 16 long.
fn shell_decode(dec: &mut RangeDecoder<'_>, pulses: usize, out: &mut [i32]) {
    debug_assert_eq!(out.len(), 16);
    fn split(dec: &mut RangeDecoder<'_>, pulses: usize, table: usize, out: &mut [i32]) {
        if pulses == 0 {
            return;
        }
        if out.len() == 1 {
            out[0] = pulses as i32;
            return;
        }
        let left = dec_pdf(dec, SHELL_SPLIT_PDF[table][pulses - 1]);
        let half = out.len() / 2;
        let (left_out, right_out) = out.split_at_mut(half);
        split(dec, left, table + 1, left_out);
        split(dec, pulses - left, table + 1, right_out);
    }
    split(dec, pulses, 0, out);
}

/// Reconstruct the excitation signal exactly as RFC
/// §4.2.7.8.6 specifies: per sample,
/// `e_Q23 = (e_raw << 8) - sign(e_raw)*20 + offset_Q23`,
/// then the LCG (`seed = 196314165*seed + 907633515`,
/// mod 2^32) pseudorandomly negates it, and the seed
/// absorbs `e_raw` before the next sample. `lcg_seed` is
/// the decoded 2-bit seed (§4.2.7.7). This is excitation,
/// not PCM: gains and LPC/LTP synthesis come later.
pub fn reconstruct_excitation_q23(
    raw: &[i32],
    signal_type: SilkSignalType,
    quant_offset_high: bool,
    lcg_seed: usize,
) -> Vec<i32> {
    let offset = QUANT_OFFSET_Q23[signal_index(signal_type)][usize::from(quant_offset_high)];
    let mut seed = lcg_seed as u32;
    raw.iter()
        .map(|e_raw| {
            let mut e_q23 = (e_raw << 8) - e_raw.signum() * 20 + offset;
            seed = 196_314_165u32.wrapping_mul(seed).wrapping_add(907_633_515);
            if seed & 0x8000_0000 != 0 {
                e_q23 = -e_q23;
            }
            seed = seed.wrapping_add(*e_raw as u32);
            e_q23
        })
        .collect()
}

/// Decode one frame's excitation (§4.2.7.8.1-5) from the
/// range decoder positioned just after the LCG seed, and
/// reconstruct it (§4.2.7.8.6). Order in the stream: rate
/// level, all blocks' pulse counts, all blocks' pulse
/// locations, LSBs block by block, then signs.
fn decode_excitation(
    dec: &mut RangeDecoder<'_>,
    cfg: &SilkConfig,
    signal_type: SilkSignalType,
    quant_offset_high: bool,
    lcg_seed: usize,
) -> SilkExcitation {
    let blocks = shell_blocks(cfg);
    let rate_level = dec_pdf(
        dec,
        &RATE_LEVEL_PDF[usize::from(signal_type == SilkSignalType::Voiced)],
    );

    // Pulse counts (§4.2.7.8.2): 17 escapes to extra LSBs,
    // re-reading the count at special rate level 9, then
    // 10 after ten escapes (where 17 has probability 0).
    let mut pulse_counts = Vec::with_capacity(blocks);
    let mut lsb_counts = Vec::with_capacity(blocks);
    for _ in 0..blocks {
        let mut level = rate_level;
        let mut lsbs = 0usize;
        let count = loop {
            let value = dec_pdf(dec, &PULSE_COUNT_PDF[level]);
            if value < 17 {
                break value;
            }
            lsbs += 1;
            level = if lsbs >= 10 { 10 } else { 9 };
        };
        pulse_counts.push(count);
        lsb_counts.push(lsbs);
    }

    // Pulse locations (§4.2.7.8.3), all blocks first.
    let mut magnitudes = vec![0i32; blocks * 16];
    for block in 0..blocks {
        shell_decode(
            dec,
            pulse_counts[block],
            &mut magnitudes[block * 16..(block + 1) * 16],
        );
    }

    // LSBs (§4.2.7.8.4): per block, per coefficient (even
    // zero-magnitude ones, and the discarded MB tail),
    // most significant first: magnitude = 2*magnitude+bit.
    for block in 0..blocks {
        for coeff in 0..16 {
            let idx = block * 16 + coeff;
            for _ in 0..lsb_counts[block] {
                magnitudes[idx] = magnitudes[idx] * 2 + dec_pdf(dec, &EXCITATION_LSB_PDF) as i32;
            }
        }
    }

    // Signs (§4.2.7.8.5): one per non-zero coefficient,
    // PDF by signal type, offset type, and the block's
    // pre-LSB pulse count; symbol 0 negates.
    let sign_row = &SIGN_PDF[signal_index(signal_type)][usize::from(quant_offset_high)];
    let mut raw = magnitudes;
    for block in 0..blocks {
        let pdf = &sign_row[pulse_counts[block].min(6)];
        for coeff in 0..16 {
            let idx = block * 16 + coeff;
            if raw[idx] != 0 && dec_pdf(dec, pdf) == 0 {
                raw[idx] = -raw[idx];
            }
        }
    }

    // Discard the coded-but-unused MB 10 ms tail.
    let frame_samples = (cfg.internal_rate * cfg.silk_frame_ms / 1000) as usize;
    raw.truncate(frame_samples);
    let excitation_q23 = reconstruct_excitation_q23(&raw, signal_type, quant_offset_high, lcg_seed);
    SilkExcitation {
        rate_level,
        shell_blocks: blocks,
        pulse_counts,
        lsb_counts,
        raw,
        excitation_q23,
    }
}

/// `silk_log2lin` (RFC §4.2.7.4): approximate `2^(x/128)`.
fn log2lin(in_log_q7: i32) -> i32 {
    let i = in_log_q7 >> 7;
    let f = in_log_q7 & 127;
    (1 << i) + (((-174 * f * (128 - f)) >> 16) + f) * ((1 << i) >> 7)
}

fn gain_q16(log_gain: u8) -> i32 {
    log2lin(((0x1D1C71 * log_gain as i32) >> 16) + 2090)
}

/// Inverse-harmonic-mean weight in Q9 for one stage-1
/// codebook coefficient (RFC §4.2.7.5.3), from the gaps to
/// its neighbours (`cb1[-1] = 0`, `cb1[d_LPC] = 256`).
fn lsf_weight_q9(cb1_q8: &[u8], k: usize) -> i32 {
    let prev = if k == 0 { 0 } else { i32::from(cb1_q8[k - 1]) };
    let next = if k + 1 == cb1_q8.len() {
        256
    } else {
        i32::from(cb1_q8[k + 1])
    };
    let cur = i32::from(cb1_q8[k]);
    // Codebook vectors are strictly increasing (asserted in
    // tests), so both gaps are positive.
    let w2_q18 = ((1024 / (cur - prev)) + (1024 / (next - cur))) << 16;
    // ilog: number of bits needed to represent the value
    // (RFC §1.1.10), i.e. floor(log2(w2)) + 1 for w2 > 0.
    let i = 32 - w2_q18.leading_zeros() as i32;
    let f = (w2_q18 >> (i - 8)) & 127;
    let y = if i & 1 == 1 { 32768 } else { 46214 } >> ((32 - i) >> 1);
    y + ((213 * f * y) >> 16)
}

/// Stabilize reconstructed NLSF coefficients in place
/// (RFC §4.2.7.5.4): up to 20 minimum-distortion
/// adjustments of the most-violated gap, then the sorting
/// fallback that guarantees every Table 25 spacing.
fn stabilize_lsf_q15(nlsf_q15: &mut [i32], delta_min_q15: &[i32]) {
    let order = nlsf_q15.len();
    debug_assert_eq!(delta_min_q15.len(), order + 1);
    let at = |nlsf: &[i32], k: i32| -> i32 {
        if k < 0 {
            0
        } else if k as usize >= order {
            32768
        } else {
            nlsf[k as usize]
        }
    };
    for _ in 0..20 {
        // Index i (0..=order) whose gap is furthest below
        // its minimum; ties go to the lower index.
        let mut worst_i = 0usize;
        let mut worst = i32::MAX;
        for i in 0..=order {
            let slack = at(nlsf_q15, i as i32) - at(nlsf_q15, i as i32 - 1) - delta_min_q15[i];
            if slack < worst {
                worst = slack;
                worst_i = i;
            }
        }
        if worst >= 0 {
            break;
        }
        if worst_i == 0 {
            nlsf_q15[0] = delta_min_q15[0];
        } else if worst_i == order {
            nlsf_q15[order - 1] = 32768 - delta_min_q15[order];
        } else {
            let half = delta_min_q15[worst_i] >> 1;
            let min_center = half + delta_min_q15[..worst_i].iter().sum::<i32>();
            let max_center = 32768 - half - delta_min_q15[worst_i + 1..].iter().sum::<i32>();
            let center = ((nlsf_q15[worst_i - 1] + nlsf_q15[worst_i] + 1) >> 1)
                .clamp(min_center, max_center);
            nlsf_q15[worst_i - 1] = center - half;
            nlsf_q15[worst_i] = nlsf_q15[worst_i - 1] + delta_min_q15[worst_i];
        }
    }
    // Fallback (a no-op when the loop already satisfied
    // every spacing): sort, then enforce minima forwards
    // and backwards.
    nlsf_q15.sort_unstable();
    for k in 0..order {
        let floor = at(nlsf_q15, k as i32 - 1) + delta_min_q15[k];
        if nlsf_q15[k] < floor {
            nlsf_q15[k] = floor;
        }
    }
    for k in (0..order).rev() {
        let ceil = at(nlsf_q15, k as i32 + 1) - delta_min_q15[k + 1];
        if nlsf_q15[k] > ceil {
            nlsf_q15[k] = ceil;
        }
    }
}

/// Reconstruct the stabilized normalized LSF coefficients
/// in Q15 from a stage-1 codebook index and the
/// dequantized stage-2 residual (RFC §4.2.7.5.3–§4.2.7.5.4).
/// `lpc_order` is 10 (NB/MB) or 16 (WB/Hybrid); returns
/// `None` for any other order, a stage-1 index past 31, or
/// a residual of the wrong length. Arbitrary residual
/// values cannot overflow or panic: the weighted term is
/// computed in 64 bits and clamped to `0..=32767` before
/// stabilization, exactly as the RFC formula clamps.
pub fn reconstruct_lsf_q15(
    lpc_order: usize,
    stage1: usize,
    residual_q10: &[i32],
) -> Option<Vec<i32>> {
    let (cb1_q8, delta_min_q15): (&[u8], &[i32]) = match lpc_order {
        10 => (LSF_CODEBOOK_NB_Q8.get(stage1)?, &LSF_DELTA_MIN_NB_Q15),
        16 => (LSF_CODEBOOK_WB_Q8.get(stage1)?, &LSF_DELTA_MIN_WB_Q15),
        _ => return None,
    };
    if residual_q10.len() != lpc_order {
        return None;
    }
    let mut nlsf_q15: Vec<i32> = (0..lpc_order)
        .map(|k| {
            let weighted = (i64::from(residual_q10[k]) << 14) / i64::from(lsf_weight_q9(cb1_q8, k));
            (i64::from(cb1_q8[k]) << 7)
                .saturating_add(weighted)
                .clamp(0, 32767) as i32
        })
        .collect();
    stabilize_lsf_q15(&mut nlsf_q15, delta_min_q15);
    Some(nlsf_q15)
}

/// Parse the LP layer and first-frame excitation of one
/// SILK or Hybrid Opus frame.
/// `frame` is the frame payload after the TOC byte (one
/// entry of [`crate::opus::OpusPacket::frames`]).
///
/// For Hybrid frames the CELT high band shares the range
/// coder after the SILK layer; this parser reads only the
/// SILK prefix, which is identical either way.
///
/// Corrupt input cannot panic: the range decoder reads zero
/// bytes past the end (RFC §4.1), and every symbol here is
/// bounded by its PDF. Empty frames and CELT configs are
/// honest errors.
pub fn parse_silk_frame(config: u8, stereo: bool, frame: &[u8]) -> DecodeResult<SilkFrame> {
    let cfg = silk_config(config).ok_or_else(|| {
        DecodeError::Unsupported(format!("Opus config {config} is CELT, not SILK/Hybrid"))
    })?;
    if frame.is_empty() {
        return Err(DecodeError::Invalid("empty SILK frame".into()));
    }
    let channels = if stereo { 2 } else { 1 };
    let mut dec = RangeDecoder::new(frame);

    // Header bits (§4.2.3): per channel, one VAD bit per
    // SILK frame then the LBRR flag, all uniform binary.
    let mut vad = Vec::with_capacity(channels);
    let mut lbrr_present = Vec::with_capacity(channels);
    for _ in 0..channels {
        vad.push(
            (0..cfg.frames_per_packet)
                .map(|_| dec.bit_logp(1))
                .collect::<Vec<_>>(),
        );
        lbrr_present.push(dec.bit_logp(1));
    }
    // Per-frame LBRR flags (§4.2.4).
    let mut lbrr_flags = vec![0u8; channels];
    for ch in 0..channels {
        if lbrr_present[ch] {
            lbrr_flags[ch] = match cfg.frames_per_packet {
                1 => 1,
                2 => dec_pdf(&mut dec, LBRR_FLAGS_PDF[0]) as u8,
                _ => dec_pdf(&mut dec, LBRR_FLAGS_PDF[1]) as u8,
            };
        }
    }
    Ok(finish(
        cfg,
        stereo,
        frame,
        dec,
        vad,
        lbrr_present,
        lbrr_flags,
    ))
}

fn finish(
    cfg: SilkConfig,
    stereo: bool,
    frame: &[u8],
    mut dec: RangeDecoder<'_>,
    vad: Vec<Vec<bool>>,
    lbrr_present: Vec<bool>,
    lbrr_flags: Vec<u8>,
) -> SilkFrame {
    let channels = vad.len();
    // The first coded SILK frame is the interval-0 LBRR
    // frame when present (mid before side), else the
    // interval-0 regular mid frame (§4.2.5/§4.2.6).
    let lbrr_first = lbrr_flags.iter().any(|f| f & 1 != 0);
    let side_channel = lbrr_first && lbrr_flags[0] & 1 == 0;
    let active = lbrr_first || vad[usize::from(side_channel)][0];

    // Stereo weights + mid-only (§4.2.7.1/§4.2.7.2) precede
    // a mid frame; a side-only LBRR frame carries neither.
    let mut stereo_weights_q13 = None;
    let mut mid_only = None;
    if stereo && !side_channel {
        let n = dec_pdf(&mut dec, &STEREO_STAGE1_PDF);
        let i0 = dec_pdf(&mut dec, &STEREO_STAGE2_PDF);
        let i1 = dec_pdf(&mut dec, &STEREO_STAGE3_PDF) as i32;
        let i2 = dec_pdf(&mut dec, &STEREO_STAGE2_PDF);
        let i3 = dec_pdf(&mut dec, &STEREO_STAGE3_PDF) as i32;
        let wi0 = i0 + 3 * (n / 5);
        let wi1 = i2 + 3 * (n % 5);
        let w = STEREO_WEIGHTS_Q13;
        let w1 = w[wi1] + (((w[wi1 + 1] - w[wi1]) * 6554) >> 16) * (2 * i3 + 1);
        let w0 = w[wi0] + (((w[wi0 + 1] - w[wi0]) * 6554) >> 16) * (2 * i1 + 1) - w1;
        stereo_weights_q13 = Some((w0, w1));
        let side_coded = if lbrr_first {
            channels > 1 && lbrr_flags[1] & 1 != 0
        } else {
            channels > 1 && vad[1][0]
        };
        if !side_coded {
            mid_only = Some(dec_pdf(&mut dec, &MID_ONLY_PDF) == 1);
        }
    }

    // Frame type (§4.2.7.3). LBRR frames are always active.
    let frame_type = dec_pdf(&mut dec, &FRAME_TYPE_PDF[usize::from(active)]);
    let signal_type = match frame_type / 2 {
        0 => SilkSignalType::Inactive,
        1 => SilkSignalType::Unvoiced,
        _ => SilkSignalType::Voiced,
    };
    let quant_offset_high = frame_type % 2 == 1;

    // Subframe gains (§4.2.7.4). This is the first frame of
    // its type for the channel, so subframe 0 is coded
    // independently; the rest are delta-coded. The
    // previous-frame clamp on the independent gain needs
    // cross-packet state this stage does not keep, so the
    // raw index is reported (the clamp only raises gains
    // more than 16 steps below the previous frame's).
    let mut log_gains = Vec::with_capacity(cfg.subframes);
    for sub in 0..cfg.subframes {
        let log_gain = if sub == 0 {
            let msb = dec_pdf(&mut dec, &GAIN_MSB_PDF[frame_type / 2]);
            let lsb = dec_pdf(&mut dec, &[32; 8]);
            (msb * 8 + lsb) as i32
        } else {
            let delta = dec_pdf(&mut dec, &DELTA_GAIN_PDF) as i32;
            let prev = *log_gains.last().unwrap() as i32;
            (2 * delta - 16).max(prev + delta - 4).clamp(0, 63)
        };
        log_gains.push(log_gain as u8);
    }
    let gains_q16 = log_gains.iter().map(|g| gain_q16(*g)).collect();

    // LSF stage-1 index (§4.2.7.5.1).
    let wideband = usize::from(cfg.lpc_order == 16);
    let voiced = usize::from(signal_type == SilkSignalType::Voiced);
    let lsf_stage1 = dec_pdf(&mut dec, &LSF_STAGE1_PDF[wideband][voiced]);

    // LSF stage-2 residuals (§4.2.7.5.2): per-coefficient PDF
    // selected by stage-1 index, +/-4 escapes via Table 19.
    let select = if wideband == 1 {
        LSF_STAGE2_SELECT_WB[lsf_stage1]
    } else {
        LSF_STAGE2_SELECT_NB[lsf_stage1]
    };
    let base = if wideband == 1 { b'i' } else { b'a' };
    let mut lsf_stage2 = Vec::with_capacity(cfg.lpc_order);
    for k in 0..cfg.lpc_order {
        let codebook = (select.as_bytes()[k] - base) as usize;
        let mut idx = dec_pdf(&mut dec, &LSF_STAGE2_PDF[wideband][codebook]) as i32 - 4;
        if idx.abs() == 4 {
            let ext = dec_pdf(&mut dec, &LSF_EXT_PDF) as i32;
            idx += ext * idx.signum();
        }
        lsf_stage2.push(idx);
    }
    // Backwards-prediction residual dequantization, from the
    // last coefficient backwards.
    let pred_select = if wideband == 1 {
        LSF_PRED_SELECT_WB[lsf_stage1]
    } else {
        LSF_PRED_SELECT_NB[lsf_stage1]
    };
    let pred_base = if wideband == 1 { 2 } else { 0 };
    let qstep: i32 = if wideband == 1 { 9830 } else { 11796 };
    let mut lsf_residual_q10 = vec![0i32; cfg.lpc_order];
    for k in (0..cfg.lpc_order).rev() {
        let pred = if k + 1 < cfg.lpc_order {
            let col = pred_base
                + usize::from(
                    pred_select.as_bytes()[k] == b'B' || pred_select.as_bytes()[k] == b'D',
                );
            (lsf_residual_q10[k + 1] * LSF_PRED_Q8[col][k]) >> 8
        } else {
            0
        };
        let i2 = lsf_stage2[k];
        lsf_residual_q10[k] = pred + ((((i2 << 10) - i2.signum() * 102) * qstep) >> 16);
    }

    // Reconstruction + stabilization (§4.2.7.5.3–.4). The
    // index/residual just decoded always satisfy the
    // helper's preconditions.
    let lsf_q15 = reconstruct_lsf_q15(cfg.lpc_order, lsf_stage1, &lsf_residual_q10)
        .expect("decoded LSF indices reconstruct");

    // LSF interpolation factor (§4.2.7.5.5), 20 ms only.
    let lsf_interp_q2 = if cfg.silk_frame_ms == 20 {
        Some(dec_pdf(&mut dec, &LSF_INTERP_PDF))
    } else {
        None
    };

    // Pitch/LTP (§4.2.7.6), voiced only. First frame of its
    // type: absolute lag, scaling present.
    let pitch = if signal_type == SilkSignalType::Voiced {
        let (scale, lag_min, lag_max, low_pdf): (i32, i32, i32, &[u16]) = match cfg.bandwidth {
            "NB" => (4, 16, 144, &[64, 64, 64, 64]),
            "MB" => (6, 24, 216, &[43, 42, 43, 43, 42, 43]),
            _ => (8, 32, 288, &[32; 8]),
        };
        let lag_high = dec_pdf(&mut dec, &PITCH_LAG_HIGH_PDF) as i32;
        let lag_low = dec_pdf(&mut dec, low_pdf) as i32;
        let primary_lag = lag_high * scale + lag_low + lag_min;
        let contour_kind = match (cfg.bandwidth == "NB", cfg.silk_frame_ms) {
            (true, 10) => 0,
            (true, _) => 1,
            (false, 10) => 2,
            (false, _) => 3,
        };
        let contour_index = dec_pdf(&mut dec, PITCH_CONTOUR_PDF[contour_kind]);
        let offsets: Vec<i32> = match contour_kind {
            0 => PITCH_CONTOUR_NB10[contour_index].to_vec(),
            1 => PITCH_CONTOUR_NB20[contour_index].to_vec(),
            2 => PITCH_CONTOUR_MBWB10[contour_index].to_vec(),
            _ => PITCH_CONTOUR_MBWB20[contour_index].to_vec(),
        };
        let subframe_lags = offsets
            .iter()
            .map(|o| (primary_lag + o).clamp(lag_min, lag_max))
            .collect();
        let periodicity_index = dec_pdf(&mut dec, &LTP_PERIODICITY_PDF);
        let mut ltp_filter_indices = Vec::with_capacity(cfg.subframes);
        let mut ltp_taps_q7 = Vec::with_capacity(cfg.subframes);
        for _ in 0..cfg.subframes {
            let idx = dec_pdf(&mut dec, LTP_FILTER_PDF[periodicity_index]);
            ltp_filter_indices.push(idx);
            ltp_taps_q7.push(LTP_TAPS[periodicity_index][idx]);
        }
        let ltp_scaling_q14 = LTP_SCALING_Q14[dec_pdf(&mut dec, &LTP_SCALING_PDF)];
        Some(SilkPitch {
            primary_lag,
            contour_index,
            subframe_lags,
            periodicity_index,
            ltp_filter_indices,
            ltp_taps_q7,
            ltp_scaling_q14,
        })
    } else {
        None
    };

    // LCG seed (§4.2.7.7), then excitation (§4.2.7.8).
    let lcg_seed = dec_pdf(&mut dec, &[64, 64, 64, 64]);
    let excitation = decode_excitation(&mut dec, &cfg, signal_type, quant_offset_high, lcg_seed);

    SilkFrame {
        config: cfg,
        stereo,
        vad,
        lbrr_present,
        lbrr_flags,
        first_frame: SilkFirstFrame {
            lbrr: lbrr_first,
            side_channel,
            stereo_weights_q13,
            mid_only,
            signal_type,
            quant_offset_high,
            log_gains,
            gains_q16,
            lsf_stage1,
            lsf_stage2,
            lsf_residual_q10,
            lsf_q15,
            lsf_interp_q2,
            pitch,
            lcg_seed,
            excitation,
        },
        bits_consumed: dec.tell(),
        frame_bits: frame.len() * 8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ogg::demux_ogg;
    use crate::opus::parse_opus_packet;

    fn fixture_frames(data: &[u8]) -> Vec<SilkFrame> {
        let demux = demux_ogg(data).unwrap();
        demux.packets[2..]
            .iter()
            .map(|packet| {
                let parsed = parse_opus_packet(&packet.data).unwrap();
                assert_eq!(parsed.frames.len(), 1);
                let range = parsed.frames[0].clone();
                parse_silk_frame(parsed.config, parsed.stereo, &packet.data[range]).unwrap()
            })
            .collect()
    }

    #[test]
    fn config_derivation() {
        let nb60 = silk_config(3).unwrap();
        assert_eq!(
            (
                nb60.bandwidth,
                nb60.internal_rate,
                nb60.silk_frame_ms,
                nb60.frames_per_packet,
                nb60.subframes,
                nb60.lpc_order
            ),
            ("NB", 8_000, 20, 3, 4, 10)
        );
        let mb40 = silk_config(6).unwrap();
        assert_eq!(
            (mb40.bandwidth, mb40.internal_rate, mb40.frames_per_packet),
            ("MB", 12_000, 2)
        );
        let hyb = silk_config(13).unwrap();
        assert_eq!(
            (hyb.mode, hyb.bandwidth, hyb.internal_rate, hyb.lpc_order),
            (OpusMode::Hybrid, "SWB", 16_000, 16)
        );
        assert_eq!(silk_config(12).unwrap().subframes, 2);
        assert!(silk_config(16).is_none());
        assert!(silk_config(31).is_none());
    }

    #[test]
    fn pdfs_sum_to_256() {
        for pdf in LBRR_FLAGS_PDF {
            assert_eq!(pdf.iter().sum::<u16>(), 256);
        }
        assert_eq!(STEREO_STAGE1_PDF.iter().sum::<u16>(), 256);
        assert_eq!(DELTA_GAIN_PDF.iter().sum::<u16>(), 256);
        for row in LSF_STAGE1_PDF.iter().flatten() {
            assert_eq!(row.iter().sum::<u16>(), 256);
        }
        for row in GAIN_MSB_PDF {
            assert_eq!(row.iter().sum::<u16>(), 256);
        }
        for row in LSF_STAGE2_PDF.iter().flatten() {
            assert_eq!(row.iter().sum::<u16>(), 256);
        }
        for pdf in [
            &LSF_EXT_PDF[..],
            &LSF_INTERP_PDF[..],
            &PITCH_LAG_HIGH_PDF[..],
            &LTP_PERIODICITY_PDF[..],
            &LTP_SCALING_PDF[..],
        ] {
            assert_eq!(pdf.iter().sum::<u16>(), 256);
        }
        for pdf in PITCH_CONTOUR_PDF.iter().chain(LTP_FILTER_PDF.iter()) {
            assert_eq!(pdf.iter().sum::<u16>(), 256);
        }
        for row in RATE_LEVEL_PDF {
            assert_eq!(row.iter().sum::<u16>(), 256);
        }
        for row in PULSE_COUNT_PDF {
            assert_eq!(row.iter().sum::<u16>(), 256);
        }
        assert_eq!(PULSE_COUNT_PDF[10][17], 0);
        for (size, table) in SHELL_SPLIT_PDF.iter().enumerate() {
            assert_eq!(table.len(), 16);
            for (pulses, pdf) in table.iter().enumerate() {
                assert_eq!(pdf.len(), pulses + 2, "size {size} pulses {pulses}");
                assert_eq!(pdf.iter().sum::<u16>(), 256, "size {size} pulses {pulses}");
            }
        }
        assert_eq!(EXCITATION_LSB_PDF.iter().sum::<u16>(), 256);
        for row in SIGN_PDF.iter().flatten().flatten() {
            assert_eq!(row.iter().sum::<u16>(), 256);
        }
        assert!(LSF_STAGE2_SELECT_NB.iter().all(|r| r.len() == 10));
        assert!(LSF_STAGE2_SELECT_WB.iter().all(|r| r.len() == 16));
        assert!(LSF_PRED_SELECT_NB.iter().all(|r| r.len() == 9));
        assert!(LSF_PRED_SELECT_WB.iter().all(|r| r.len() == 15));
    }

    #[test]
    fn stage2_indices_pitch_and_ltp_on_fixtures() {
        for (data, order, lag_range) in [
            (
                &include_bytes!("../tests/fixtures/tone-silk-nb.opus")[..],
                10,
                (16, 144),
            ),
            (
                &include_bytes!("../tests/fixtures/tone-silk-wb-stereo.opus")[..],
                16,
                (32, 288),
            ),
            (
                &include_bytes!("../tests/fixtures/tone-hybrid-swb.opus")[..],
                16,
                (32, 288),
            ),
        ] {
            let frames = fixture_frames(data);
            let mut voiced = 0;
            let mut interp4 = 0;
            let mut small_residuals = 0;
            let mut near_codebook = 0;
            let mut residuals = 0;
            for f in &frames {
                let ff = &f.first_frame;
                assert_eq!(ff.lsf_stage2.len(), order);
                assert_eq!(ff.lsf_residual_q10.len(), order);
                assert_eq!(ff.lsf_q15.len(), order);
                assert_lsf_spacing(&ff.lsf_q15);
                // Reconstruction tracks the stage-1 codebook
                // vector: most coefficients stay within a
                // quarter of the Q15 range of it (individual
                // large residuals legitimately move further;
                // a desynced stage-1 index would not track
                // at all).
                let cb: &[u8] = if order == 10 {
                    &LSF_CODEBOOK_NB_Q8[ff.lsf_stage1]
                } else {
                    &LSF_CODEBOOK_WB_Q8[ff.lsf_stage1]
                };
                near_codebook += ff
                    .lsf_q15
                    .iter()
                    .zip(cb)
                    .filter(|(value, cb)| (*value - (i32::from(**cb) << 7)).abs() <= 8192)
                    .count();
                assert!(ff.lsf_stage2.iter().all(|i| (-10..=10).contains(i)));
                assert!(ff.lcg_seed < 4);
                assert!(f.bits_consumed <= f.frame_bits as i32 + 8);
                if ff.lsf_interp_q2 == Some(4) {
                    interp4 += 1;
                }
                small_residuals += ff.lsf_stage2.iter().filter(|i| i.abs() <= 1).count();
                residuals += order;
                match (&ff.pitch, ff.signal_type) {
                    (Some(p), SilkSignalType::Voiced) => {
                        voiced += 1;
                        assert!(
                            (lag_range.0..=lag_range.1).contains(&p.primary_lag),
                            "lag {}",
                            p.primary_lag
                        );
                        assert_eq!(p.subframe_lags.len(), f.config.subframes);
                        assert!(p
                            .subframe_lags
                            .iter()
                            .all(|l| (lag_range.0..=lag_range.1).contains(l)));
                        assert_eq!(p.ltp_taps_q7.len(), f.config.subframes);
                        assert!(p.periodicity_index < 3);
                        assert!(LTP_SCALING_Q14.contains(&p.ltp_scaling_q14));
                    }
                    (None, t) => assert_ne!(t, SilkSignalType::Voiced),
                    _ => panic!("pitch/signal mismatch"),
                }
            }
            assert!(voiced >= 10, "voiced {voiced}");
            // Table 26 puts 181/256 on 4 (no interpolation);
            // a desynced stream would not reproduce that.
            assert!(interp4 * 3 > frames.len(), "interp4 {interp4}");
            // Stage-2 PDFs peak at 0: most residuals are
            // -1..=1 in a correctly synced stream.
            assert!(
                small_residuals * 2 > residuals,
                "small {small_residuals}/{residuals}"
            );
            assert!(
                near_codebook * 2 > residuals,
                "near codebook {near_codebook}/{residuals}"
            );
        }
    }

    /// Fixtures: 1.2 s synthetic speech-like signal (voiced
    /// bursts, pauses, fricative noise; formula in the
    /// commit message) encoded with FFmpeg 8.1.2 libopus,
    /// `-application voip -fec 1 -packet_loss 10`:
    /// NB `-ac 1 -b:a 8k -cutoff 4000`, NB60 same with
    /// `-frame_duration 60`, WB stereo `-ac 2 -b:a 24k
    /// -cutoff 8000`, Hybrid SWB `-ac 2 -b:a 32k -cutoff
    /// 12000` (encoder drops to SILK WB after 9 packets).
    #[test]
    fn nb_fixture_header_and_indices() {
        let frames = fixture_frames(include_bytes!("../tests/fixtures/tone-silk-nb.opus"));
        assert_eq!(frames.len(), 61);
        assert!(frames
            .iter()
            .all(|f| f.config.bandwidth == "NB" && !f.stereo));
        // Loud bursts: most frames VAD-active, voiced or
        // unvoiced; inactive only where VAD is unset.
        let active = frames.iter().filter(|f| f.vad[0][0]).count();
        assert!(active >= 45, "active {active}");
        for f in &frames {
            assert_eq!(
                f.first_frame.signal_type == SilkSignalType::Inactive,
                !f.vad[0][0] && !f.first_frame.lbrr
            );
            assert_eq!(f.first_frame.log_gains.len(), 4);
            assert!(f.first_frame.lsf_stage1 < 32);
            assert!(f.bits_consumed > 0 && f.bits_consumed <= f.frame_bits as i32 + 8);
            assert!(f.first_frame.stereo_weights_q13.is_none());
        }
        let voiced = frames
            .iter()
            .filter(|f| f.first_frame.signal_type == SilkSignalType::Voiced)
            .count();
        assert!(voiced >= 20, "voiced {voiced}");
    }

    #[test]
    fn nb60_fixture_three_frames_per_packet() {
        let frames = fixture_frames(include_bytes!("../tests/fixtures/tone-silk-nb60.opus"));
        assert_eq!(frames.len(), 21);
        for f in &frames {
            assert_eq!(f.config.frames_per_packet, 3);
            assert_eq!(f.vad[0].len(), 3);
            // Per-frame LBRR mask is 0 or a non-zero 3-bit
            // value; symbol 0 has probability 0 (Table 4).
            assert!(f.lbrr_flags[0] < 8);
            assert_eq!(f.lbrr_present[0], f.lbrr_flags[0] != 0);
        }
    }

    #[test]
    fn wb_stereo_fixture_weights_mid_only_lbrr() {
        let frames = fixture_frames(include_bytes!("../tests/fixtures/tone-silk-wb-stereo.opus"));
        assert_eq!(frames.len(), 61);
        // FEC was on: LBRR present in most packets.
        let lbrr = frames.iter().filter(|f| f.lbrr_present[0]).count();
        assert!(lbrr >= 40, "lbrr {lbrr}");
        for f in &frames {
            assert!(f.stereo && f.config.lpc_order == 16);
            let (w0, w1) = f.first_frame.stereo_weights_q13.unwrap();
            assert!(w0.abs() <= 20_000 && w1.abs() <= 20_000, "{w0} {w1}");
            assert!(f.bits_consumed <= f.frame_bits as i32 + 8);
        }
        // Right channel is 0.8x left, so the side channel is
        // usually inactive and mid-only usually signalled.
        let mid_only = frames
            .iter()
            .filter(|f| f.first_frame.mid_only == Some(true))
            .count();
        assert!(mid_only >= 30, "mid_only {mid_only}");
    }

    #[test]
    fn hybrid_fixture_silk_prefix_parses() {
        let frames = fixture_frames(include_bytes!("../tests/fixtures/tone-hybrid-swb.opus"));
        assert_eq!(frames.len(), 61);
        let hybrid = frames
            .iter()
            .filter(|f| f.config.mode == OpusMode::Hybrid)
            .count();
        assert_eq!(hybrid, 9);
        assert!(frames[..9].iter().all(|f| f.config.bandwidth == "SWB"));
        assert!(frames[9..].iter().all(|f| f.config.bandwidth == "WB"));
        for f in &frames {
            assert!(f.bits_consumed <= f.frame_bits as i32 + 8);
        }
    }

    #[test]
    fn existing_hybrid_silk_fixture_parses() {
        // The pre-existing 32 kbit/s fixture: 9 Hybrid FB
        // packets then 4 SILK WB packets (see opus.rs).
        let frames = fixture_frames(include_bytes!("../tests/fixtures/tone-opus.opus"));
        assert_eq!(frames.len(), 13);
        assert!(frames[..9]
            .iter()
            .all(|f| f.config.mode == OpusMode::Hybrid && f.config.bandwidth == "FB"));
        assert!(frames[9..]
            .iter()
            .all(|f| f.config.mode == OpusMode::Silk && f.config.bandwidth == "WB"));
        for f in &frames {
            assert!(f.bits_consumed <= f.frame_bits as i32 + 8);
        }
    }

    /// Stage-2 fixtures (same synthetic signal/encoder as
    /// stage 1): MB `-b:a 12k -cutoff 6000`, WB10 `-b:a 16k
    /// -cutoff 8000 -frame_duration 10`, NB10 `-b:a 8k
    /// -cutoff 4000 -frame_duration 10`, all mono voip.
    #[test]
    fn mb_and_10ms_fixtures_stage2() {
        let mb = fixture_frames(include_bytes!("../tests/fixtures/tone-silk-mb.opus"));
        assert!(mb.len() >= 50);
        assert!(mb
            .iter()
            .all(|f| f.config.bandwidth == "MB" && f.config.lpc_order == 10));
        let mb_voiced = mb
            .iter()
            .filter_map(|f| f.first_frame.pitch.as_ref())
            .collect::<Vec<_>>();
        assert!(mb_voiced.len() >= 10);
        assert!(mb_voiced
            .iter()
            .all(|p| (24..=216).contains(&p.primary_lag) && p.subframe_lags.len() == 4));
        for (data, bw, lag_max) in [
            (
                &include_bytes!("../tests/fixtures/tone-silk-nb10.opus")[..],
                "NB",
                144,
            ),
            (
                &include_bytes!("../tests/fixtures/tone-silk-wb10.opus")[..],
                "WB",
                288,
            ),
        ] {
            let frames = fixture_frames(data);
            assert!(frames.len() >= 100, "{} {}", bw, frames.len());
            assert!(frames.iter().all(|f| f.config.bandwidth == bw
                && f.config.silk_frame_ms == 10
                && f.config.subframes == 2
                && f.first_frame.lsf_interp_q2.is_none()
                && f.bits_consumed <= f.frame_bits as i32 + 8));
            let voiced = frames
                .iter()
                .filter_map(|f| f.first_frame.pitch.as_ref())
                .collect::<Vec<_>>();
            assert!(voiced.len() >= 10, "{bw} voiced {}", voiced.len());
            assert!(voiced
                .iter()
                .all(|p| p.primary_lag <= lag_max && p.subframe_lags.len() == 2));
        }
    }

    #[test]
    fn header_bits_match_msb_extraction() {
        // RFC §4.2.3: uniform header bits are the MSBs of the
        // first payload byte. Mono 20 ms: VAD then LBRR.
        let demux = demux_ogg(include_bytes!("../tests/fixtures/tone-silk-nb.opus")).unwrap();
        for packet in &demux.packets[2..] {
            let parsed = parse_silk_frame(1, false, &packet.data[1..]).unwrap();
            assert_eq!(parsed.vad[0][0], packet.data[1] & 0x80 != 0);
            assert_eq!(parsed.lbrr_present[0], packet.data[1] & 0x40 != 0);
        }
    }

    fn assert_lsf_spacing(lsf_q15: &[i32]) {
        let delta_min: &[i32] = if lsf_q15.len() == 10 {
            &LSF_DELTA_MIN_NB_Q15
        } else {
            &LSF_DELTA_MIN_WB_Q15
        };
        assert_eq!(delta_min.len(), lsf_q15.len() + 1);
        let mut prev = 0;
        for (k, value) in lsf_q15.iter().enumerate() {
            assert!(
                value - prev >= delta_min[k],
                "gap {k}: {prev} -> {value} below {}",
                delta_min[k]
            );
            prev = *value;
        }
        assert!(32768 - prev >= delta_min[lsf_q15.len()]);
    }

    #[test]
    fn lsf_codebooks_monotonic_and_weights_in_rfc_range() {
        // RFC §4.2.7.5.3: weights are 13-bit, 1819..=5227.
        // That range plus strict monotonicity catches
        // transcription slips in Tables 23-24.
        for row in LSF_CODEBOOK_NB_Q8 {
            assert!(row.windows(2).all(|w| w[0] < w[1]), "{row:?}");
            for k in 0..row.len() {
                assert!((1819..=5227).contains(&lsf_weight_q9(&row, k)));
            }
        }
        for row in LSF_CODEBOOK_WB_Q8 {
            assert!(row.windows(2).all(|w| w[0] < w[1]), "{row:?}");
            for k in 0..row.len() {
                assert!((1819..=5227).contains(&lsf_weight_q9(&row, k)));
            }
        }
    }

    #[test]
    fn lsf_zero_residual_is_codebook_vector() {
        // Zero residual: NLSF_Q15[k] = cb1_Q8[k] << 7, and
        // every codebook vector already satisfies Table 25,
        // so stabilization must not move anything.
        for (order, stage1) in [(10, 0), (10, 31), (16, 0), (16, 31)] {
            let lsf = reconstruct_lsf_q15(order, stage1, &vec![0; order]).unwrap();
            let cb: &[u8] = if order == 10 {
                &LSF_CODEBOOK_NB_Q8[stage1]
            } else {
                &LSF_CODEBOOK_WB_Q8[stage1]
            };
            assert_eq!(
                lsf,
                cb.iter().map(|v| i32::from(*v) << 7).collect::<Vec<_>>()
            );
            assert_lsf_spacing(&lsf);
        }
    }

    #[test]
    fn lsf_extreme_residuals_stabilize() {
        // Residuals far past anything the bitstream can
        // produce (including i32 extremes) still clamp and
        // stabilize to a Table 25-satisfying vector.
        for order in [10, 16] {
            for residual in [
                vec![i32::MAX; order],
                vec![i32::MIN; order],
                (0..order)
                    .map(|k| if k % 2 == 0 { 100_000 } else { -100_000 })
                    .collect(),
                (0..order).map(|k| (order - k) as i32 * 10_000).collect(),
            ] {
                let lsf = reconstruct_lsf_q15(order, 7, &residual).unwrap();
                assert_lsf_spacing(&lsf);
            }
        }
        assert!(reconstruct_lsf_q15(12, 0, &[0; 12]).is_none());
        assert!(reconstruct_lsf_q15(10, 32, &[0; 10]).is_none());
        assert!(reconstruct_lsf_q15(16, 0, &[0; 10]).is_none());
    }

    #[test]
    fn reconstructed_lsf_feeds_interpolation_on_fixtures() {
        // Union check: the reconstructed/stabilized LSFs
        // parse_silk_frame exposes are exactly the shape
        // LSF interpolation validates, on real fixtures.
        // Consecutive packets' first frames stand in for
        // previous/current here; cross-frame state proper
        // is the caller's.
        let frames = fixture_frames(include_bytes!("../tests/fixtures/tone-silk-nb.opus"));
        let mut interpolated = 0;
        for pair in frames.windows(2) {
            let (prev, curr) = (&pair[0].first_frame, &pair[1].first_frame);
            let halves = silk_lsf_halves(
                Some(&prev.lsf_q15),
                &curr.lsf_q15,
                curr.lsf_interp_q2,
                pair[1].config.subframes,
            )
            .unwrap();
            assert_eq!(halves.second_half_q15, curr.lsf_q15);
            assert!(halves
                .first_half_q15
                .iter()
                .zip(&prev.lsf_q15)
                .zip(&curr.lsf_q15)
                .all(|((n1, n0), n2)| (n0.min(n2)..=n0.max(n2)).contains(&n1)));
            if curr.lsf_interp_q2.is_some_and(|w| w < 4) {
                interpolated += 1;
            }
        }
        assert!(interpolated > 0, "no interpolated fixture frame");
    }

    #[test]
    fn lsf_state_reset_uncoded_and_10ms_semantics() {
        let a: Vec<i32> = (1..=10).map(|k| k * 1000 + 400).collect();
        let b: Vec<i32> = (1..=10).map(|k| k * 1000 + 800).collect();
        let mut state = SilkLsfState::new();
        assert_eq!(state.previous_q15(), None);
        // No previous vector (reset state): decoded factor
        // 0 is ignored, effective 4, first half = current.
        let halves = state.advance_20ms(&a, 0).unwrap();
        assert_eq!(halves.effective_w_q2, 4);
        assert_eq!(halves.first_half_q15, a);
        assert_eq!(halves.second_half_q15, a);
        assert_eq!(state.previous_q15(), Some(&a[..]));
        // Next frame interpolates from a; w=2 is halfway.
        let halves = state.advance_20ms(&b, 2).unwrap();
        assert_eq!(halves.effective_w_q2, 2);
        assert_eq!(
            halves.first_half_q15,
            a.iter().map(|v| v + 200).collect::<Vec<_>>()
        );
        assert_eq!(halves.second_half_q15, b);
        // The stored previous vector is b itself, not the
        // interpolated half: w=0 reproduces b exactly.
        let halves = state.advance_20ms(&a, 0).unwrap();
        assert_eq!(halves.first_half_q15, b);
        // Reset forces 4 again.
        state.reset();
        let halves = state.advance_20ms(&a, 1).unwrap();
        assert_eq!(halves.effective_w_q2, 4);
        assert_eq!(halves.first_half_q15, a);
        // Uncoded side-channel frame forces 4 for the next
        // coded frame, which then becomes the previous.
        state.note_uncoded_side_frame();
        let halves = state.advance_20ms(&b, 1).unwrap();
        assert_eq!(halves.effective_w_q2, 4);
        assert_eq!(halves.first_half_q15, b);
        // A 10 ms frame stores no factor, uses its own
        // vector, and becomes the previous vector.
        assert_eq!(state.advance_10ms(&a).unwrap(), a);
        let halves = state.advance_20ms(&b, 2).unwrap();
        assert_eq!(halves.effective_w_q2, 2);
        assert_eq!(
            halves.first_half_q15,
            a.iter().map(|v| v + 200).collect::<Vec<_>>()
        );
        // Rejections leave the state unchanged: factor past
        // 4, non-stabilized vector, order change w/o reset.
        let wb = reconstruct_lsf_q15(16, 0, &vec![0; 16]).unwrap();
        assert!(state.advance_20ms(&a, 5).is_none());
        assert!(state.advance_20ms(&[0; 10], 2).is_none());
        assert!(state.advance_20ms(&wb, 2).is_none());
        assert!(state.advance_10ms(&wb).is_none());
        assert_eq!(state.previous_q15(), Some(&b[..]));
        // After a reset the other order is accepted.
        state.reset();
        let halves = state.advance_20ms(&wb, 3).unwrap();
        assert_eq!(halves.effective_w_q2, 4);
        assert_eq!(halves.first_half_q15, wb);
    }

    #[test]
    fn gain_dequant_bounds() {
        assert_eq!(gain_q16(0), 81920);
        assert!(gain_q16(63) > gain_q16(32) && gain_q16(32) > gain_q16(0));
        assert!(gain_q16(63) <= 1_686_110_208);
    }

    // Synthetic normalized LSF vectors (strictly increasing
    // Q15 in (0, 32768)); this branch has no reconstructed
    // LSFs to interpolate yet, so interpolation is proven
    // on vectors of exactly the shape reconstruction +
    // stabilization produce.
    const PREV10: [i32; 10] = [
        1000, 3000, 5000, 7000, 9000, 11000, 13000, 15000, 17000, 19000,
    ];
    const CURR10: [i32; 10] = [
        2000, 3200, 5600, 6800, 9800, 10400, 14200, 14800, 17800, 18600,
    ];

    #[test]
    fn lsf_interpolation_endpoints_and_quarters() {
        // w_Q2 = 0 yields the previous vector, 4 (the
        // Table 26 mode, "no interpolation") the current.
        assert_eq!(interpolate_lsf_q15(&PREV10, &CURR10, 0).unwrap(), PREV10);
        assert_eq!(interpolate_lsf_q15(&PREV10, &CURR10, 4).unwrap(), CURR10);
        // Midpoint (w=2) and quarters, exact RFC arithmetic:
        // n0 + ((w * (n2 - n0)) >> 2) per coefficient.
        assert_eq!(
            interpolate_lsf_q15(&PREV10, &CURR10, 2).unwrap(),
            [1500, 3100, 5300, 6900, 9400, 10700, 13600, 14900, 17400, 18800]
        );
        assert_eq!(
            interpolate_lsf_q15(&PREV10, &CURR10, 1).unwrap(),
            [1250, 3050, 5150, 6950, 9200, 10850, 13300, 14950, 17200, 18900]
        );
        assert_eq!(
            interpolate_lsf_q15(&PREV10, &CURR10, 3).unwrap(),
            [1750, 3150, 5450, 6850, 9600, 10550, 13900, 14850, 17600, 18700]
        );
        // Identical inputs are a fixed point at every factor.
        for w in 0..=4 {
            assert_eq!(interpolate_lsf_q15(&CURR10, &CURR10, w).unwrap(), CURR10);
        }
    }

    #[test]
    fn lsf_interpolation_negative_delta_rounds_down() {
        // Arithmetic shift: (1 * -1) >> 2 == -1, not 0, so a
        // one-step downward move applies in full at w=1.
        // Truncating division would give 1000 here.
        let prev = [
            1000, 3000, 5000, 7000, 9000, 11000, 13000, 15000, 17000, 19000,
        ];
        let mut curr = prev;
        curr[0] = 999;
        curr[1] = 2997; // delta -3: (-3 >> 2) == -1
        let out = interpolate_lsf_q15(&prev, &curr, 1).unwrap();
        assert_eq!(out[0], 999);
        assert_eq!(out[1], 2999);
        assert_eq!(&out[2..], &prev[2..]);
    }

    #[test]
    fn lsf_halves_frame_semantics() {
        // 20 ms with a previous frame: first half
        // interpolated, second half current.
        let halves = silk_lsf_halves(Some(&PREV10), &CURR10, Some(2), 4).unwrap();
        assert_eq!(
            halves.first_half_q15,
            interpolate_lsf_q15(&PREV10, &CURR10, 2).unwrap()
        );
        assert_eq!(halves.second_half_q15, CURR10);
        // w=4: no interpolation anywhere.
        let halves = silk_lsf_halves(Some(&PREV10), &CURR10, Some(4), 4).unwrap();
        assert_eq!(halves.first_half_q15, CURR10);
        // No previous frame (reset/first): factor ignored.
        for w in 0..=4 {
            let halves = silk_lsf_halves(None, &CURR10, Some(w), 4).unwrap();
            assert_eq!(halves.first_half_q15, CURR10);
            assert_eq!(halves.second_half_q15, CURR10);
        }
        // 10 ms: no factor coded, both halves current, with
        // or without a previous frame on record.
        for prev in [None, Some(&PREV10[..])] {
            let halves = silk_lsf_halves(prev, &CURR10, None, 2).unwrap();
            assert_eq!(halves.first_half_q15, CURR10);
            assert_eq!(halves.second_half_q15, CURR10);
        }
    }

    #[test]
    fn lsf_interpolation_preserves_order_and_spacing() {
        // Order-16 pair with uneven, tight gaps (min gap 40).
        let prev16: Vec<i32> = (0..16).map(|k| 800 + k * 1900 + (k % 3) * 37).collect();
        let curr16: Vec<i32> = (0..16).map(|k| 1200 + k * 1850 - (k % 4) * 53).collect();
        for (prev, curr) in [(&PREV10[..], &CURR10[..]), (&prev16[..], &curr16[..])] {
            for w in 0..=4 {
                let out = interpolate_lsf_q15(prev, curr, w).unwrap();
                for k in 0..out.len() {
                    // Componentwise between the inputs, in range.
                    assert!(out[k] >= prev[k].min(curr[k]) && out[k] <= prev[k].max(curr[k]));
                    assert!(out[k] > 0 && out[k] < 32_768);
                    if k > 0 {
                        // Strictly increasing, and each gap at
                        // least the smaller input gap: a
                        // stabilized pair stays stabilized.
                        let min_gap = (prev[k] - prev[k - 1]).min(curr[k] - curr[k - 1]);
                        assert!(out[k] - out[k - 1] >= min_gap, "w={w} k={k}");
                    }
                }
            }
        }
    }

    #[test]
    fn lsf_interpolation_rejects_invalid_inputs() {
        // Factor out of range, in every entry point.
        assert!(interpolate_lsf_q15(&PREV10, &CURR10, 5).is_err());
        assert!(silk_lsf_halves(Some(&PREV10), &CURR10, Some(5), 4).is_err());
        assert!(silk_lsf_halves(None, &CURR10, Some(5), 4).is_err());
        // Order mismatch and unsupported orders.
        let curr16: Vec<i32> = (0..16).map(|k| 1000 + k * 1900).collect();
        assert!(interpolate_lsf_q15(&PREV10, &curr16, 2).is_err());
        assert!(silk_lsf_halves(Some(&curr16), &CURR10, Some(2), 4).is_err());
        assert!(interpolate_lsf_q15(&PREV10[..9], &CURR10[..9], 2).is_err());
        assert!(interpolate_lsf_q15(&[], &[], 2).is_err());
        // Non-increasing, equal neighbours, out-of-range Q15.
        let mut bad = CURR10;
        bad[3] = bad[2];
        assert!(interpolate_lsf_q15(&PREV10, &bad, 2).is_err());
        let mut bad = PREV10;
        bad[0] = 0;
        assert!(interpolate_lsf_q15(&bad, &CURR10, 2).is_err());
        let mut bad = CURR10;
        bad[9] = 32_768;
        assert!(interpolate_lsf_q15(&PREV10, &bad, 2).is_err());
        // Frame-shape misuse: factor/subframe combinations
        // the bitstream cannot produce.
        assert!(silk_lsf_halves(Some(&PREV10), &CURR10, None, 4).is_err());
        assert!(silk_lsf_halves(Some(&PREV10), &CURR10, Some(2), 2).is_err());
        assert!(silk_lsf_halves(Some(&PREV10), &CURR10, Some(2), 3).is_err());
        assert!(silk_lsf_halves(None, &CURR10, None, 0).is_err());
    }

    #[test]
    fn shell_block_counts_table44() {
        for (config, blocks, samples) in [
            (0, 5, 80),   // NB 10 ms
            (1, 10, 160), // NB 20 ms
            (4, 8, 120),  // MB 10 ms (128 coded, 8 discarded)
            (5, 15, 240), // MB 20 ms
            (8, 10, 160), // WB 10 ms
            (9, 20, 320), // WB 20 ms
            (12, 10, 160),
            (15, 20, 320),
        ] {
            let cfg = silk_config(config).unwrap();
            assert_eq!(shell_blocks(&cfg), blocks, "config {config}");
            assert_eq!(
                (cfg.internal_rate * cfg.silk_frame_ms / 1000) as usize,
                samples,
                "config {config}"
            );
        }
    }

    #[test]
    fn excitation_reconstruction_synthetic() {
        // Hand-computed from RFC §4.2.7.8.6 (offset table
        // 53, LCG 196314165/907633515, sign absorption).
        assert_eq!(
            reconstruct_excitation_q23(&[0, 1, -1, 2, -3], SilkSignalType::Voiced, false, 0),
            [8, -244, -228, -500, 740]
        );
        assert_eq!(
            reconstruct_excitation_q23(&[0, 1, -1], SilkSignalType::Unvoiced, true, 3),
            [60, -296, -176]
        );
        // Zero raw excitation is just the (possibly
        // LCG-negated) offset; seed 1 keeps it positive here.
        assert_eq!(
            reconstruct_excitation_q23(&[0, 0, 0, 0], SilkSignalType::Inactive, false, 1),
            [25, 25, 25, 25]
        );
        assert!(reconstruct_excitation_q23(&[], SilkSignalType::Voiced, true, 2).is_empty());
    }

    #[test]
    fn excitation_decodes_and_syncs_on_fixtures() {
        // Mono fixtures: when no LBRR frame precedes it,
        // the first frame is the packet's only SILK frame,
        // so after its excitation the range decoder must
        // sit at the end of the frame (small finalization
        // remainder). A desync anywhere in rate level /
        // pulse counts / shell splits / LSBs / signs would
        // blow far past the frame size or leave a large
        // remainder.
        for (data, samples, blocks) in [
            (
                &include_bytes!("../tests/fixtures/tone-silk-nb.opus")[..],
                160,
                10,
            ),
            (
                &include_bytes!("../tests/fixtures/tone-silk-mb.opus")[..],
                240,
                15,
            ),
            (
                &include_bytes!("../tests/fixtures/tone-silk-nb10.opus")[..],
                80,
                5,
            ),
            (
                &include_bytes!("../tests/fixtures/tone-silk-wb10.opus")[..],
                160,
                10,
            ),
        ] {
            let frames = fixture_frames(data);
            let mut synced = 0;
            let mut voiced_energy = 0i64;
            let mut voiced = 0;
            for f in &frames {
                let ex = &f.first_frame.excitation;
                assert_eq!(ex.shell_blocks, blocks);
                assert_eq!(ex.pulse_counts.len(), blocks);
                assert_eq!(ex.lsb_counts.len(), blocks);
                assert!(ex.rate_level <= 8);
                assert!(ex.pulse_counts.iter().all(|c| *c <= 16));
                assert!(ex.lsb_counts.iter().all(|c| *c <= 10));
                assert_eq!(ex.raw.len(), samples);
                assert_eq!(ex.excitation_q23.len(), samples);
                // Reconstruction is a pure function of the
                // raw values, frame type, and seed.
                assert_eq!(
                    ex.excitation_q23,
                    reconstruct_excitation_q23(
                        &ex.raw,
                        f.first_frame.signal_type,
                        f.first_frame.quant_offset_high,
                        f.first_frame.lcg_seed
                    )
                );
                // Blocks without extra LSBs: magnitudes sum
                // to exactly the coded pulse count.
                for block in 0..blocks {
                    if ex.lsb_counts[block] == 0 {
                        let sum: i32 = ex.raw[block * 16..(block + 1) * 16]
                            .iter()
                            .map(|v| v.abs())
                            .sum();
                        assert_eq!(sum as usize, ex.pulse_counts[block]);
                    }
                }
                if f.first_frame.signal_type == SilkSignalType::Voiced {
                    voiced += 1;
                    voiced_energy += ex.raw.iter().map(|v| v.abs() as i64).sum::<i64>();
                }
                if !f.lbrr_present[0] {
                    synced += 1;
                    let remainder = f.frame_bits as i32 - f.bits_consumed;
                    assert!(
                        (-8..=16).contains(&remainder),
                        "remainder {remainder} of {} bits",
                        f.frame_bits
                    );
                } else {
                    // LBRR first frame: the regular frame
                    // still follows in the stream.
                    assert!(f.bits_consumed <= f.frame_bits as i32 + 8);
                }
            }
            assert!(synced >= 10, "synced {synced}");
            assert!(voiced >= 10, "voiced {voiced}");
            // Voiced bursts carry real pulse energy, not a
            // degenerate all-zero excitation.
            assert!(voiced_energy >= voiced as i64, "energy {voiced_energy}");
        }
    }

    #[test]
    fn excitation_stereo_and_hybrid_first_frame() {
        // Stereo/Hybrid: more follows the first frame (side
        // channel / CELT band), so only bounds and shape
        // are asserted, not end-of-frame sync.
        for (data, samples, blocks) in [
            (
                &include_bytes!("../tests/fixtures/tone-silk-wb-stereo.opus")[..],
                320,
                20,
            ),
            (
                &include_bytes!("../tests/fixtures/tone-hybrid-swb.opus")[..],
                320,
                20,
            ),
            (
                &include_bytes!("../tests/fixtures/tone-silk-nb60.opus")[..],
                160,
                10,
            ),
        ] {
            let frames = fixture_frames(data);
            assert!(!frames.is_empty());
            for f in &frames {
                let ex = &f.first_frame.excitation;
                assert_eq!(ex.shell_blocks, blocks);
                assert_eq!(ex.raw.len(), samples);
                assert_eq!(ex.excitation_q23.len(), samples);
                assert!(ex.pulse_counts.iter().all(|c| *c <= 16));
                assert!(ex.lsb_counts.iter().all(|c| *c <= 10));
                assert!(f.bits_consumed > 0);
                assert!(f.bits_consumed <= f.frame_bits as i32 + 8);
            }
        }
    }

    #[test]
    fn corrupt_input_never_panics() {
        assert!(parse_silk_frame(1, false, &[]).is_err());
        assert!(parse_silk_frame(31, true, &[1, 2, 3]).is_err());
        let demux =
            demux_ogg(include_bytes!("../tests/fixtures/tone-silk-wb-stereo.opus")).unwrap();
        let packet = &demux.packets[10].data;
        for cut in 1..packet.len() {
            if let Ok(parsed) = parse_silk_frame(9, true, &packet[1..cut]) {
                assert_lsf_spacing(&parsed.first_frame.lsf_q15);
            }
        }
        for i in 1..packet.len() {
            for flip in [0x01u8, 0x80, 0xff] {
                let mut mutated = packet.clone();
                mutated[i] ^= flip;
                let parsed = parse_silk_frame(9, true, &mutated[1..]).unwrap();
                assert!(parsed.first_frame.lsf_stage1 < 32);
                assert!(parsed
                    .first_frame
                    .lsf_stage2
                    .iter()
                    .all(|i| (-10..=10).contains(i)));
                assert!(parsed.first_frame.lcg_seed < 4);
                assert!(parsed.first_frame.log_gains.iter().all(|g| *g < 64));
                // Even a desynced stream reconstructs a
                // stabilized, correctly spaced LSF vector.
                assert_lsf_spacing(&parsed.first_frame.lsf_q15);
            }
        }
    }
    #[test]
    fn lsf_to_lpc_uniform_lsf_is_white() {
        // Uniformly spaced LSFs are the flat-spectrum
        // filter A(z) = 1: every LPC coefficient vanishes
        // (to Q12 rounding), no limiting rounds needed.
        for order in [10usize, 16] {
            let lsf: Vec<i32> = (0..order)
                .map(|k| ((k + 1) * 32_768 / (order + 1)) as i32)
                .collect();
            let lpc = lsf_to_lpc_q12(&lsf).unwrap();
            assert_eq!(lpc.a_q12.len(), order);
            assert!(
                lpc.a_q12.iter().all(|a| a.abs() <= 2),
                "order {order}: {:?}",
                lpc.a_q12
            );
            assert_eq!(lpc.range_expansion_rounds, 0);
            assert_eq!(lpc.prediction_gain_expansion_rounds, 0);
        }
    }

    #[test]
    fn lsf_to_lpc_matches_direct_pq_product() {
        // Independent check: build P(z)/Q(z) by direct
        // f64 polynomial multiplication of the RFC
        // §4.2.7.5.6 factors and compare A(z) = (P+Q)/2
        // against the fixed-point recurrence. This LSF
        // vector needs no limiting, so the only gap is
        // Q16/Q12 rounding.
        let lsf = [
            1500, 4200, 6100, 9800, 12300, 15900, 18400, 22100, 25600, 30100,
        ];
        let poly = |parity: usize, sign: f64| -> Vec<f64> {
            let mut coeff = vec![1.0, sign];
            for k in (parity..lsf.len()).step_by(2) {
                let c = (std::f64::consts::PI * f64::from(lsf[k]) / 32_768.0).cos();
                let factor = [1.0, -2.0 * c, 1.0];
                let mut next = vec![0.0; coeff.len() + 2];
                for (i, a) in coeff.iter().enumerate() {
                    for (j, b) in factor.iter().enumerate() {
                        next[i + j] += a * b;
                    }
                }
                coeff = next;
            }
            coeff
        };
        let p = poly(0, 1.0);
        let q = poly(1, -1.0);
        let lpc = lsf_to_lpc_q12(&lsf).unwrap();
        assert_eq!(lpc.range_expansion_rounds, 0);
        assert_eq!(lpc.prediction_gain_expansion_rounds, 0);
        for k in 0..lsf.len() {
            // A(z) = 1 - sum a[k] z^-(k+1), so a[k] is the
            // negated (k+1)-th coefficient of (P+Q)/2.
            let direct = -(p[k + 1] + q[k + 1]) / 2.0;
            let got = f64::from(lpc.a_q12[k]) / 4096.0;
            assert!(
                (got - direct).abs() < 0.002,
                "a[{k}]: got {got}, direct {direct}"
            );
        }
    }

    #[test]
    fn lsf_to_lpc_clustered_lsf_limiting() {
        // Tightly clustered LSFs (far tighter than the
        // Table 25 minima a decoder would produce, but
        // valid input to the conversion) give huge raw
        // coefficients: range limiting must engage, the
        // result must fit Q12 in 16 bits, and it must
        // pass the §4.2.7.5.8 stability checks.
        let low_cluster: Vec<i32> = (0..10).map(|k| 100 + 10 * k).collect();
        let lpc = lsf_to_lpc_q12(&low_cluster).unwrap();
        assert!(lpc.range_expansion_rounds > 0, "{lpc:?}");
        assert!(lpc.a_q12.iter().all(|a| (-32_768..=32_767).contains(a)));
        let a32: Vec<i64> = lpc.a_q12.iter().map(|a| i64::from(*a) << 5).collect();
        assert!(lpc_filter_stable(&a32));

        // WB cluster: all 10 range rounds plus the
        // saturation, then prediction-gain rounds.
        let wb_cluster: Vec<i32> = (0..16).map(|k| 100 + 10 * k).collect();
        let lpc = lsf_to_lpc_q12(&wb_cluster).unwrap();
        assert_eq!(lpc.range_expansion_rounds, 10, "{lpc:?}");
        assert!(lpc.prediction_gain_expansion_rounds > 0, "{lpc:?}");
        assert!(lpc.a_q12.iter().all(|a| (-32_768..=32_767).contains(a)));
        let a32: Vec<i64> = lpc.a_q12.iter().map(|a| i64::from(*a) << 5).collect();
        assert!(lpc_filter_stable(&a32));

        // Mid-band cluster: fits after range limiting but
        // is prediction-gain unstable until expanded.
        let mid_cluster: Vec<i32> = (0..10).map(|k| 16_000 + 10 * k).collect();
        let lpc = lsf_to_lpc_q12(&mid_cluster).unwrap();
        assert!(lpc.prediction_gain_expansion_rounds > 0, "{lpc:?}");
        let a32: Vec<i64> = lpc.a_q12.iter().map(|a| i64::from(*a) << 5).collect();
        assert!(lpc_filter_stable(&a32));
    }

    #[test]
    fn lpc_limiting_direct_unstable_and_huge() {
        // a[0] = 2.0 (Q17 262144): a pole outside the
        // unit circle. Prediction-gain limiting must
        // shrink it to a stable filter.
        let mut a32 = vec![0i64; 10];
        a32[0] = 262_144;
        assert!(!lpc_filter_stable(&a32));
        let limited = limit_lpc_coefficients(a32);
        assert!(limited.prediction_gain_expansion_rounds > 0);
        assert!((0..=4096).contains(&limited.a_q12[0]), "{limited:?}");
        let back: Vec<i64> = limited.a_q12.iter().map(|a| i64::from(*a) << 5).collect();
        assert!(lpc_filter_stable(&back));

        // A coefficient far past Q12/16-bit range: range
        // limiting must bring every coefficient into fit.
        let mut a32 = vec![0i64; 10];
        a32[4] = 40_000_000;
        let limited = limit_lpc_coefficients(a32);
        assert!(limited.range_expansion_rounds > 0);
        assert!(limited.a_q12.iter().all(|a| (-32_768..=32_767).contains(a)));
    }

    #[test]
    fn lsf_to_lpc_rejects_invalid_inputs() {
        assert!(lsf_to_lpc_q12(&[1000, 2000]).is_err());
        let mut flat = vec![1000; 10];
        assert!(lsf_to_lpc_q12(&flat).is_err());
        flat = (0..10).map(|k| 1000 + 1000 * k).collect();
        flat[0] = 0;
        assert!(lsf_to_lpc_q12(&flat).is_err());
        flat[0] = 500;
        flat[9] = 32_768;
        assert!(lsf_to_lpc_q12(&flat).is_err());
    }

    #[test]
    fn lpc_synthesis_known_filters_and_chaining() {
        // Zero coefficients: output is the gained residual.
        let zero = vec![0; 10];
        let mut history = vec![0.0; 10];
        let out = lpc_synthesize(&zero, 65_536, &[0.5, -0.25, 0.125], &mut history).unwrap();
        assert_eq!(out, vec![0.5, -0.25, 0.125]);
        assert_eq!(history[7..], [0.5, -0.25, 0.125]);

        // a[0] = 0.5, unit gain, unit impulse: geometric
        // decay, and splitting the residual across calls
        // with chained history matches one call exactly.
        let mut a = vec![0; 10];
        a[0] = 2048;
        let residual = [1.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let mut history = vec![0.0; 10];
        let whole = lpc_synthesize(&a, 65_536, &residual, &mut history).unwrap();
        assert_eq!(whole, vec![1.0, 0.5, 0.25, 0.125, 0.0625, 0.03125]);
        let mut history = vec![0.0; 10];
        let mut split = lpc_synthesize(&a, 65_536, &residual[..2], &mut history).unwrap();
        split.extend(lpc_synthesize(&a, 65_536, &residual[2..], &mut history).unwrap());
        assert_eq!(split, whole);

        // Gain scaling: gain_q16 = 32768 halves the input.
        let mut history = vec![0.0; 10];
        let out = lpc_synthesize(&zero, 32_768, &[1.0], &mut history).unwrap();
        assert_eq!(out, vec![0.5]);
    }

    #[test]
    fn lpc_synthesis_rejects_invalid_inputs() {
        let a = vec![0; 10];
        let mut short_history = vec![0.0; 9];
        assert!(lpc_synthesize(&a, 65_536, &[0.0], &mut short_history).is_err());
        let mut history = vec![0.0; 10];
        assert!(lpc_synthesize(&a, -1, &[0.0], &mut history).is_err());
        assert!(lpc_synthesize(&a, 65_536, &[f64::NAN], &mut history).is_err());
        assert!(lpc_synthesize(&[0; 12], 65_536, &[0.0], &mut vec![0.0; 12]).is_err());
        let mut huge = vec![0; 10];
        huge[0] = 40_000;
        assert!(lpc_synthesize(&huge, 65_536, &[0.0], &mut history).is_err());
    }

    #[test]
    fn lpc_conversion_and_synthesis_on_fixtures() {
        // Real decoded LSFs (NB, WB stereo, Hybrid)
        // convert to stable Q12 filters, and the synthesis
        // filter driven by the decoded excitation (unit
        // stage only: voiced frames would need LTP first)
        // stays finite with the excitation's length.
        let mut converted = 0;
        for data in [
            &include_bytes!("../tests/fixtures/tone-silk-nb.opus")[..],
            &include_bytes!("../tests/fixtures/tone-silk-wb-stereo.opus")[..],
            &include_bytes!("../tests/fixtures/tone-hybrid-swb.opus")[..],
        ] {
            for frame in fixture_frames(data) {
                let halves = silk_lsf_halves(
                    None,
                    &frame.first_frame.lsf_q15,
                    frame.first_frame.lsf_interp_q2,
                    frame.config.subframes,
                )
                .unwrap();
                for half in [&halves.first_half_q15, &halves.second_half_q15] {
                    let lpc = lsf_to_lpc_q12(half).unwrap();
                    assert_eq!(lpc.a_q12.len(), frame.config.lpc_order);
                    assert!(lpc.a_q12.iter().all(|a| (-32_768..=32_767).contains(a)));
                    let a32: Vec<i64> = lpc.a_q12.iter().map(|a| i64::from(*a) << 5).collect();
                    assert!(lpc_filter_stable(&a32), "{lpc:?}");
                }
                let lpc = lsf_to_lpc_q12(&frame.first_frame.lsf_q15).unwrap();
                let residual: Vec<f64> = frame
                    .first_frame
                    .excitation
                    .excitation_q23
                    .iter()
                    .map(|e| f64::from(*e) / 8_388_608.0)
                    .collect();
                let mut history = vec![0.0; frame.config.lpc_order];
                let out = lpc_synthesize(
                    &lpc.a_q12,
                    frame.first_frame.gains_q16[0],
                    &residual,
                    &mut history,
                )
                .unwrap();
                assert_eq!(out.len(), residual.len());
                assert!(out.iter().all(|v| v.is_finite()));
                converted += 1;
            }
        }
        assert!(converted >= 30, "converted {converted}");
    }

    #[test]
    fn first_frame_lpc_composition_unvoiced_only() {
        // Pick the NB fixture frame with the most
        // excitation energy, then compose it as unvoiced
        // (residual = normalized excitation exactly).
        let frames = fixture_frames(include_bytes!("../tests/fixtures/tone-silk-nb.opus"));
        let mut frame = frames
            .into_iter()
            .max_by_key(|f| {
                f.first_frame
                    .excitation
                    .raw
                    .iter()
                    .map(|v| i64::from(v.abs()))
                    .sum::<i64>()
            })
            .unwrap();

        // Voiced composition is refused: LTP synthesis is
        // not implemented and excitation is not residual.
        frame.first_frame.signal_type = SilkSignalType::Voiced;
        let err = synthesize_first_frame_lpc(&frame, None).unwrap_err();
        assert!(err.to_string().contains("LTP"), "{err}");

        frame.first_frame.signal_type = SilkSignalType::Unvoiced;
        let out = synthesize_first_frame_lpc(&frame, None).unwrap();
        assert_eq!(out.len(), frame.first_frame.excitation.excitation_q23.len());
        assert!(out
            .iter()
            .all(|v| v.is_finite() && (-1.0..=1.0).contains(v)));
        assert!(out.iter().any(|v| *v != 0.0), "silent LPC output");

        // Previous LSFs equal to the current ones make
        // interpolation a no-op, so the output is identical.
        let prev = frame.first_frame.lsf_q15.clone();
        let out_prev = synthesize_first_frame_lpc(&frame, Some(&prev)).unwrap();
        assert_eq!(out, out_prev);
    }
}
