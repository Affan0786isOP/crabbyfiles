//! Opus SILK/Hybrid LP-layer parsing, stages 1-2 (RFC 6716
//! §4.2.2–§4.2.7.7) plus normalized-LSF reconstruction,
//! stabilization, and interpolation (§4.2.7.5.3–§4.2.7.5.5):
//! config derivation, header bits (VAD + LBRR flags),
//! per-frame LBRR flags, stereo prediction weights and
//! mid-only flag, and the first SILK frame's indices through
//! frame type, subframe gains, normalized-LSF stage-1 +
//! stage-2 residuals (with backwards-prediction residual
//! dequantization), the reconstructed stabilized NLSF vector
//! in Q15, LSF interpolation factor, pitch lag/contour, LTP
//! periodicity/filter indices and taps, LTP scaling, and
//! the LCG seed. [`SilkLsfState`] carries the previous coded
//! frame's NLSF vector across frames and produces the
//! interpolated first-half vector for 20 ms frames; it is
//! not yet wired into a streaming decoder, because only the
//! first frame of each packet is reachable (see below), so
//! no packet sequence is interpolated here.
//!
//! What is not here: LSF-to-LPC conversion (§4.2.7.5.6,
//! Tables 27-28), excitation (shell) decoding, LPC/LTP
//! synthesis, stereo unmixing, resampling, and the Hybrid
//! CELT high band. Only the first SILK frame's indices are
//! reachable without excitation decoding, because every
//! later frame's indices follow the previous frame's
//! excitation in the range-coded stream. Nothing here makes
//! Opus `decodable()`; SILK/Hybrid PCM synthesis is still
//! missing and [`crate::ogg`] keeps saying so.
//!
//! Table provenance: every PDF below is transcribed from
//! RFC 6716 §4.2 (Tables 4, 6–14), the same normative-spec
//! source as the CELT tables in [`crate::celt`]. No reference
//! (BSD) or other implementation tables were copied. Stage 2
//! adds Tables 15-22 and 26, 29-43 on the same basis; the
//! LSF reconstruction stage adds the stage-1 codebook
//! vectors (Tables 23-24) and minimum spacings (Table 25)
//! on the same basis. The remaining SILK stages need the
//! cosine/ordering tables (27-28) and excitation tables
//! (44-52); whether to transcribe those from the RFC or
//! seek another provenance is a coordinator decision,
//! flagged like the AAC Huffman tables.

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
    "cdgeeeefef",
    "ceffefegee",
    "ceehfefefe",
    "eddcdccccc",
    "bffgefefff",
    "chegffffff",
    "chfffffgfe",
    "ddfeefeeff",
    "cddffeeeff",
    "ceegfeffff",
    "cfegffffef",
    "chefffffff",
    "cfeghgfgfe",
    "dghegffgef",
    "chgeeeeeff",
    "effeggfgef",
    "cfgefgffef",
    "efffdheffe",
    "cddefeefef",
    "cdcddeeddd",
    "bbbccccdcc",
    "effgggfgef",
    "dffeeeeddc",
    "cfdhffeeff",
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
    "ikolpknlmnnnlmll",
    "iokoomnmonmmnlll",
    "kjiiiiiiiiiiiiii",
    "ijiiiiiiiiiiiiij",
    "kklmnlllllllkkjl",
    "kkllmllllllllkjl",
    "lmmmommnlnmmnmlm",
    "iomnmpnkonpmmlnl",
    "ijijjjjjjjiiiiji",
    "jonpnmnnnlnmlmlm",
    "jllmnmnnnnnlnnlm",
    "kllkkklkjkjkjjjm",
    "iklnllkkjjiiiiii",
    "lmlnllkkjjjjjkkm",
    "kolppmnmnlnllkll",
    "klnlooolnlmlnnlm",
    "jllmmmmmmlnjjjjj",
    "knloompmmnlmmlll",
    "iojjiiiiiiiiiiii",
    "ioolnnknnlmppmmm",
    "llplnmlllkklllkl",
    "iijiiikjkjkkjjjj",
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
    "BABBBBBBB",
    "ABBBBABAB",
    "AABBABABA",
    "AABBBABAB",
    "ABABAAABA",
    "AABABABAB",
    "ABBABABAB",
    "AABBAABAB",
    "AAAAABBBB",
    "AABBABBAB",
    "AAABAABAB",
    "ABBBBBBBA",
    "AAAAAAAAA",
    "AAAAAAAAA",
    "AABAABABA",
    "BAAABAAAA",
    "AAABABABA",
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
    "CCDCDDDDDDDCCDC",
    "CCDCDCCDDDDCCDC",
    "CCCCDDCDCDDDDCC",
    "CDCCDCDCDDDCDDD",
    "CCDDCCCCCCCCDDC",
    "CDDCDCDDDDDCDCC",
    "CCDCCCCDCCDDDCC",
    "CCCCCCCCCCCCCCD",
    "CCCCCCCCCCCCDCC",
    "CCCCCCCCCCCCCCC",
    "CDCDCDDCDDCDDDC",
    "CCDDDDCDDCCDDCC",
    "CCDCDCCCDCCCDCC",
    "CCCDDCDCDDDDDDD",
    "CCCCCCCCCCCCCCD",
    "CDDCCCDDCCDDDDD",
    "CCCCCDCCCDCDDDC",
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

/// Indices of the first SILK frame in an Opus frame, decoded
/// through the LCG seed. The range decoder stops there;
/// excitation follows in the stream.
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
    /// Feed it (with `lsf_interp_q2`) to [`SilkLsfState`] for
    /// first-half interpolation; not yet converted to LPC
    /// coefficients.
    pub lsf_q15: Vec<i32>,
    /// LSF interpolation factor w_Q2, 0..=4 (20 ms frames
    /// only; `None` for 10 ms). The raw decoded value:
    /// [`SilkLsfState`] forces it to 4 after a reset or an
    /// uncoded side-channel frame (RFC §4.2.7.5.5).
    pub lsf_interp_q2: Option<usize>,
    /// Pitch/LTP parameters (voiced frames only).
    pub pitch: Option<SilkPitch>,
    /// LCG seed, 0..=3 (RFC §4.2.7.7).
    pub lcg_seed: usize,
}

/// Parsed SILK/Hybrid LP layer of one Opus frame (stages 1-2).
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
    /// Range-decoder bits consumed through the LCG seed
    /// (`tell()`), against `frame_bits` total.
    pub bits_consumed: i32,
    pub frame_bits: usize,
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

/// True when `lsf_q15` is a stabilized normalized-LSF
/// vector: order 10 or 16 and every gap (including to 0 and
/// to 32768) at least the Table 25 minimum for that order.
/// This is the invariant [`reconstruct_lsf_q15`] output
/// satisfies and interpolation inputs must satisfy.
fn valid_stabilized_lsf_q15(lsf_q15: &[i32]) -> bool {
    let delta_min_q15: &[i32] = match lsf_q15.len() {
        10 => &LSF_DELTA_MIN_NB_Q15,
        16 => &LSF_DELTA_MIN_WB_Q15,
        _ => return false,
    };
    let mut prev = 0i32;
    for (k, value) in lsf_q15.iter().enumerate() {
        if value - prev < delta_min_q15[k] {
            return false;
        }
        prev = *value;
    }
    32768 - prev >= delta_min_q15[lsf_q15.len()]
}

/// Interpolate normalized LSF coefficients for the first
/// half of a 20 ms SILK frame (RFC 6716 §4.2.7.5.5):
/// `n1[k] = n0[k] + (w_Q2 * (n2[k] - n0[k]) >> 2)`, where
/// `n0` is the previous coded frame's stabilized vector in
/// the same channel, `n2` the current frame's, and `w_Q2`
/// the decoded factor, 0..=4 (4 = no interpolation, so the
/// result is `n2`; 0 = the result is `n0`). The shift is
/// arithmetic, so negative differences round toward
/// negative infinity exactly as the RFC formula states.
///
/// Both vectors must be stabilized (see
/// [`reconstruct_lsf_q15`]) and the same order; anything
/// else, or a factor past 4, returns `None`. The result
/// needs no re-stabilization: each of its gaps exceeds the
/// corresponding weighted average of the two input gaps
/// minus one, and both input gaps are at least the Table 25
/// minimum, so every result gap still meets that minimum
/// (asserted over all codebook-vector pairs in tests).
pub fn interpolate_lsf_q15(
    previous_q15: &[i32],
    current_q15: &[i32],
    w_q2: usize,
) -> Option<Vec<i32>> {
    if w_q2 > 4
        || previous_q15.len() != current_q15.len()
        || !valid_stabilized_lsf_q15(previous_q15)
        || !valid_stabilized_lsf_q15(current_q15)
    {
        return None;
    }
    let w = w_q2 as i32;
    Some(
        previous_q15
            .iter()
            .zip(current_q15)
            .map(|(n0, n2)| n0 + ((w * (n2 - n0)) >> 2))
            .collect(),
    )
}

/// The two normalized-LSF vectors a 20 ms SILK frame is
/// reconstructed with: the interpolated vector for the
/// first two subframes and the current frame's own vector
/// for the last two (RFC 6716 §4.2.7.5.5, §4.2.7.9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SilkLsfHalves {
    /// First-half coefficients n1_Q15.
    pub first_half_q15: Vec<i32>,
    /// Second-half coefficients: the current frame's
    /// stabilized vector n2_Q15, unchanged.
    pub second_half_q15: Vec<i32>,
    /// Factor actually applied: the decoded `w_Q2`, or 4
    /// when it was forced (no previous coded frame, i.e.
    /// after a decoder reset or an uncoded side-channel
    /// frame).
    pub effective_w_q2: usize,
}

/// Stateless form of the RFC 6716 §4.2.7.5.5 halves rule
/// (worker PR #66), for callers that track the previous
/// vector themselves instead of using [`SilkLsfState`]:
/// given the previous coded frame's stabilized LSFs (`None`
/// after a reset / first frame, when the decoded factor is
/// ignored and the current LSFs are used throughout), the
/// current frame's stabilized LSFs, the decoded factor
/// (`Some` for 20 ms frames, `None` for 10 ms) and the
/// subframe count (2 for 10 ms, 4 for 20 ms), resolve both
/// halves. Frame-shape combinations the bitstream cannot
/// produce, a factor past 4, an order mismatch, or a
/// non-stabilized vector are honest `Invalid` errors,
/// never clamped.
pub fn silk_lsf_halves(
    prev_q15: Option<&[i32]>,
    curr_q15: &[i32],
    interp_q2: Option<usize>,
    subframes: usize,
) -> DecodeResult<SilkLsfHalves> {
    if !valid_stabilized_lsf_q15(curr_q15) {
        return Err(DecodeError::Invalid(
            "current LSF vector is not a stabilized order-10/16 Q15 vector".into(),
        ));
    }
    if let Some(prev) = prev_q15 {
        if !valid_stabilized_lsf_q15(prev) {
            return Err(DecodeError::Invalid(
                "previous LSF vector is not a stabilized order-10/16 Q15 vector".into(),
            ));
        }
        if prev.len() != curr_q15.len() {
            return Err(DecodeError::Invalid(format!(
                "LSF order mismatch: previous {} vs current {}",
                prev.len(),
                curr_q15.len()
            )));
        }
    }
    let (first_half_q15, effective_w_q2) = match (subframes, interp_q2) {
        (2, None) => (curr_q15.to_vec(), 4),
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
        (4, Some(w_q2)) => {
            if w_q2 > 4 {
                return Err(DecodeError::Invalid(format!(
                    "LSF interpolation factor {w_q2} is not in 0..=4"
                )));
            }
            match prev_q15 {
                None => (curr_q15.to_vec(), 4),
                Some(prev) => (
                    interpolate_lsf_q15(prev, curr_q15, w_q2).expect("validated LSF inputs"),
                    w_q2,
                ),
            }
        }
        _ => {
            return Err(DecodeError::Invalid(format!(
                "SILK subframe count {subframes} is not 2 or 4"
            )))
        }
    };
    Ok(SilkLsfHalves {
        first_half_q15,
        second_half_q15: curr_q15.to_vec(),
        effective_w_q2,
    })
}

/// Cross-frame normalized-LSF state for one channel
/// (RFC 6716 §4.2.7.5.5): the most recent coded frame's
/// stabilized vector, against which the next 20 ms frame's
/// first half interpolates.
///
/// Advance it once per coded frame in decode order. A
/// fresh or reset state has no previous vector, so the
/// first 20 ms frame's decoded factor is ignored and 4 is
/// used, as the RFC requires after a decoder reset or an
/// uncoded regular side-channel frame; call
/// [`SilkLsfState::note_uncoded_side_frame`] for the latter
/// and [`SilkLsfState::reset`] on any configuration or
/// bandwidth switch (RFC §4.5.2 resets the decoder there,
/// which also covers an LPC-order change). 10 ms frames
/// store no factor but still become the previous vector
/// for the next frame.
///
/// This is state machinery for the future streaming
/// decoder, not a claim about any packet sequence: the
/// parser above reaches only each packet's first frame, so
/// nothing here is fed from real packets yet, and LBRR/FEC
/// frames must not be advanced through it until excitation
/// decoding defines their place in decode order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SilkLsfState {
    previous_q15: Option<Vec<i32>>,
}

impl SilkLsfState {
    /// State after a decoder reset: no previous vector.
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget the previous vector (decoder reset or
    /// configuration/bandwidth switch).
    pub fn reset(&mut self) {
        self.previous_q15 = None;
    }

    /// Record an uncoded regular side-channel frame: the
    /// next coded frame in this channel ignores its decoded
    /// interpolation factor and uses 4.
    pub fn note_uncoded_side_frame(&mut self) {
        self.previous_q15 = None;
    }

    /// The previous coded frame's stabilized vector, if any.
    pub fn previous_q15(&self) -> Option<&[i32]> {
        self.previous_q15.as_deref()
    }

    /// Advance with a 20 ms frame's stabilized vector and
    /// decoded factor `w_q2` (0..=4), returning both
    /// halves. The stored previous vector becomes the
    /// current frame's own vector, never the interpolated
    /// one. Returns `None`, leaving the state unchanged,
    /// for a factor past 4, a non-stabilized vector, or an
    /// order change without a reset.
    pub fn advance_20ms(&mut self, current_q15: &[i32], w_q2: usize) -> Option<SilkLsfHalves> {
        if w_q2 > 4 || !valid_stabilized_lsf_q15(current_q15) {
            return None;
        }
        let (first_half_q15, effective_w_q2) = match &self.previous_q15 {
            Some(previous) => {
                if previous.len() != current_q15.len() {
                    return None;
                }
                // Both vectors are stabilized and w_q2 <= 4,
                // so the helper's preconditions hold.
                let first = interpolate_lsf_q15(previous, current_q15, w_q2)
                    .expect("validated LSF interpolation inputs");
                (first, w_q2)
            }
            None => (current_q15.to_vec(), 4),
        };
        let halves = SilkLsfHalves {
            first_half_q15,
            second_half_q15: current_q15.to_vec(),
            effective_w_q2,
        };
        self.previous_q15 = Some(current_q15.to_vec());
        Some(halves)
    }

    /// Advance with a 10 ms frame's stabilized vector,
    /// which stores no interpolation factor: the whole
    /// frame uses its own vector, returned here, and it
    /// becomes the previous vector for the next frame.
    /// Returns `None`, leaving the state unchanged, for a
    /// non-stabilized vector or an order change without a
    /// reset.
    pub fn advance_10ms(&mut self, current_q15: &[i32]) -> Option<Vec<i32>> {
        if !valid_stabilized_lsf_q15(current_q15) {
            return None;
        }
        if let Some(previous) = &self.previous_q15 {
            if previous.len() != current_q15.len() {
                return None;
            }
        }
        self.previous_q15 = Some(current_q15.to_vec());
        Some(current_q15.to_vec())
    }
}

/// Parse the LP layer of one SILK or Hybrid Opus frame.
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

    // LCG seed (§4.2.7.7); excitation follows.
    let lcg_seed = dec_pdf(&mut dec, &[64, 64, 64, 64]);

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
                assert!((f.bits_consumed as usize) < f.frame_bits);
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
            assert!(interp4 * 2 > frames.len(), "interp4 {interp4}");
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
            assert!(f.bits_consumed > 0 && (f.bits_consumed as usize) < f.frame_bits);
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
            assert!((f.bits_consumed as usize) < f.frame_bits);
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
            assert!((f.bits_consumed as usize) < f.frame_bits);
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
            assert!((f.bits_consumed as usize) < f.frame_bits);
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
                && (f.bits_consumed as usize) <= f.frame_bits));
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
    fn lsf_interpolation_spec_formula() {
        // Hand-derived from RFC §4.2.7.5.5:
        // n1 = n0 + (w_Q2 * (n2 - n0) >> 2).
        let prev: Vec<i32> = (1..=10).map(|k| k * 1000).collect();
        let plus400: Vec<i32> = prev.iter().map(|v| v + 400).collect();
        for (w, offset) in [(0, 0), (1, 100), (2, 200), (3, 300), (4, 400)] {
            assert_eq!(
                interpolate_lsf_q15(&prev, &plus400, w).unwrap(),
                prev.iter().map(|v| v + offset).collect::<Vec<_>>(),
                "w {w}"
            );
        }
        // Rounding: the arithmetic shift floors, so negative
        // differences move further than positive ones of the
        // same magnitude (e.g. w=1, diff -1 -> -1 but
        // diff +1 -> 0).
        let diffs = [-1, -3, 1, 3, -5, 5, -7, 7, 0, -9];
        let current: Vec<i32> = prev.iter().zip(diffs).map(|(v, d)| v + d).collect();
        assert_eq!(
            interpolate_lsf_q15(&prev, &current, 1).unwrap(),
            [999, 1999, 3000, 4000, 4998, 6001, 6998, 8001, 9000, 9997]
        );
        assert_eq!(
            interpolate_lsf_q15(&prev, &current, 2).unwrap(),
            [999, 1998, 3000, 4001, 4997, 6002, 6996, 8003, 9000, 9995]
        );
        assert_eq!(
            interpolate_lsf_q15(&prev, &current, 3).unwrap(),
            [999, 1997, 3000, 4002, 4996, 6003, 6994, 8005, 9000, 9993]
        );
        // Invalid inputs are rejected, never clamped.
        assert!(interpolate_lsf_q15(&prev, &plus400, 5).is_none());
        assert!(interpolate_lsf_q15(&prev, &plus400[..9], 2).is_none());
        assert!(interpolate_lsf_q15(&[0; 10], &plus400, 2).is_none());
        assert!(interpolate_lsf_q15(&prev, &[32767; 10], 2).is_none());
        assert!(interpolate_lsf_q15(&[1000; 12], &[2000; 12], 2).is_none());
    }

    #[test]
    fn lsf_interpolation_preserves_spacing_and_betweenness() {
        // Every pair of stage-1 codebook vectors (zero
        // residual), both orders, every factor: the result
        // stays Table 25-spaced without re-stabilization and
        // each coefficient lies between its two inputs.
        for order in [10, 16] {
            let vectors: Vec<Vec<i32>> = (0..32)
                .map(|stage1| reconstruct_lsf_q15(order, stage1, &vec![0; order]).unwrap())
                .collect();
            for prev in &vectors {
                for current in &vectors {
                    for w in 0..=4 {
                        let n1 = interpolate_lsf_q15(prev, current, w).unwrap();
                        assert_lsf_spacing(&n1);
                        for k in 0..order {
                            let (lo, hi) = (prev[k].min(current[k]), prev[k].max(current[k]));
                            assert!((lo..=hi).contains(&n1[k]), "w {w} k {k}");
                        }
                        if w == 0 {
                            assert_eq!(&n1, prev);
                        }
                        if w == 4 {
                            assert_eq!(&n1, current);
                        }
                    }
                }
            }
        }
        // Same properties over pairs of real reconstructed
        // vectors from the NB and WB-stereo fixtures. These
        // are consecutive packets' first frames used purely
        // as vector pairs: LBRR/regular frames between them
        // are unreachable without excitation decoding, so
        // this asserts the interpolation properties on real
        // vectors, not a decoded stream sequence.
        for data in [
            &include_bytes!("../tests/fixtures/tone-silk-nb.opus")[..],
            &include_bytes!("../tests/fixtures/tone-silk-wb-stereo.opus")[..],
        ] {
            let frames = fixture_frames(data);
            assert!(frames.len() > 50);
            for pair in frames.windows(2) {
                let prev = &pair[0].first_frame.lsf_q15;
                let current = &pair[1].first_frame.lsf_q15;
                for w in 0..=4 {
                    let n1 = interpolate_lsf_q15(prev, current, w).unwrap();
                    assert_lsf_spacing(&n1);
                    for k in 0..current.len() {
                        let (lo, hi) = (prev[k].min(current[k]), prev[k].max(current[k]));
                        assert!((lo..=hi).contains(&n1[k]));
                    }
                }
            }
        }
    }

    #[test]
    fn lsf_halves_stateless_frame_semantics() {
        // Worker PR #66 semantics on synthetic stabilized
        // vectors (strictly increasing Q15, Table 25 gaps).
        const PREV10: [i32; 10] = [
            1000, 3000, 5000, 7000, 9000, 11000, 13000, 15000, 17000, 19000,
        ];
        const CURR10: [i32; 10] = [
            2000, 3200, 5600, 6800, 9800, 10400, 14200, 14800, 17800, 18600,
        ];
        let halves = silk_lsf_halves(Some(&PREV10), &CURR10, Some(2), 4).unwrap();
        assert_eq!(
            halves.first_half_q15,
            [1500, 3100, 5300, 6900, 9400, 10700, 13600, 14900, 17400, 18800]
        );
        assert_eq!(halves.second_half_q15, CURR10);
        assert_eq!(halves.effective_w_q2, 2);
        for w in 0..=4 {
            let halves = silk_lsf_halves(None, &CURR10, Some(w), 4).unwrap();
            assert_eq!(halves.first_half_q15, CURR10);
            assert_eq!(halves.effective_w_q2, 4);
        }
        for prev in [None, Some(&PREV10[..])] {
            let halves = silk_lsf_halves(prev, &CURR10, None, 2).unwrap();
            assert_eq!(halves.first_half_q15, CURR10);
            assert_eq!(halves.second_half_q15, CURR10);
        }
        // Invalid inputs refuse, never clamp.
        assert!(silk_lsf_halves(Some(&PREV10), &CURR10, Some(5), 4).is_err());
        assert!(silk_lsf_halves(None, &CURR10, Some(5), 4).is_err());
        assert!(silk_lsf_halves(Some(&PREV10), &CURR10, None, 4).is_err());
        assert!(silk_lsf_halves(Some(&PREV10), &CURR10, Some(2), 2).is_err());
        assert!(silk_lsf_halves(Some(&PREV10), &CURR10, Some(2), 3).is_err());
        let curr16: Vec<i32> = (0..16).map(|k| 1000 + k * 1900).collect();
        assert!(silk_lsf_halves(Some(&curr16), &CURR10, Some(2), 4).is_err());
        let mut bad = CURR10;
        bad[3] = bad[2];
        assert!(silk_lsf_halves(Some(&PREV10), &bad, Some(2), 4).is_err());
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
}
