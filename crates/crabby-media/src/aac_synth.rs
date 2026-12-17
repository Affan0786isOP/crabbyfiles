//! AAC synthesis filterbank: inverse quantization, IMDCT,
//! window shapes/sequences and overlap-add
//! (ISO/IEC 14496-3 §4.6.3 inverse quantization, §4.6.11
//! filterbank). This is the stage after spectral decoding:
//! it consumes dequantized spectral coefficients for one
//! channel and produces 1024 PCM samples per frame.
//!
//! What is real here: the sine and Kaiser-Bessel-derived
//! (KBD, alpha 4 long / 6 short) windows, all four window
//! sequences (only-long, long-start, eight-short, long-stop)
//! with previous/current window-shape transitions, the IMDCT
//! for 1024- and 128-coefficient blocks, stateful overlap-add,
//! and the `sign * |q|^(4/3) * 2^(0.25*(sf-100))`
//! inverse-quantization formula. Correctness evidence is in
//! the tests: independently computed known vectors for the
//! windows/IMDCT/dequantizer, the Princen-Bradley window
//! condition, and perfect reconstruction (analysis MDCT ->
//! this filterbank) across long/short transitions with shape
//! changes.
//!
//! What is not: playback wiring and three tools. Huffman
//! spectral/scalefactor decoding, section/grouping data,
//! element parsing, pulse data and mid/side stereo now feed
//! this filterbank from [`crate::aac_spectral`], but TNS
//! filtering, PNS noise generation and intensity-stereo
//! reconstruction are parsed-not-applied there, so
//! [`crate::aac::AacDecoder`] remains indexed-only
//! (`decodable()` false) and no AAC stream plays yet. The 960/120-sample AAC-LD frame length is also not
//! supported here (1024/128 only). The IMDCT is a direct
//! O(n^2) kernel over a cached cosine table (like the Vorbis
//! IMDCT in [`crate::vorbis`]): correct, not fast; an
//! FFT-based kernel is future work.

use std::sync::OnceLock;

/// Coefficients in a long AAC block (window length 2048).
pub const AAC_LONG_COEFFS: usize = 1024;
/// Coefficients in a short AAC block (window length 256).
pub const AAC_SHORT_COEFFS: usize = 128;
/// PCM samples produced per channel per frame.
pub const AAC_FRAME_SAMPLES: usize = 1024;
/// Flat/zero run in start/stop windows: `(1024 - 128) / 2`.
const TRANSITION_FLAT: usize = 448;
/// Corrupt-input bound: windowed samples and the overlap
/// state are clamped to this magnitude so a hostile spectrum
/// cannot poison the state with inf/NaN. Legitimate AAC PCM
/// stays near +/-1 (small float headroom above full scale is
/// possible), far inside this bound.
const SAMPLE_CLAMP: f32 = 16.0;

/// `window_shape` bit from `ics_info`: 0 = sine, 1 = KBD.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AacWindowShape {
    Sine,
    Kbd,
}

impl AacWindowShape {
    pub fn from_bit(bit: bool) -> Self {
        if bit {
            Self::Kbd
        } else {
            Self::Sine
        }
    }
    pub fn bit(&self) -> bool {
        matches!(self, Self::Kbd)
    }
}

/// `window_sequence` 2-bit field from `ics_info`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AacWindowSequence {
    OnlyLong,
    LongStart,
    EightShort,
    LongStop,
}

impl AacWindowSequence {
    pub fn from_bits(bits: u8) -> Option<Self> {
        match bits {
            0 => Some(Self::OnlyLong),
            1 => Some(Self::LongStart),
            2 => Some(Self::EightShort),
            3 => Some(Self::LongStop),
            _ => None,
        }
    }
    pub fn bits(&self) -> u8 {
        match self {
            Self::OnlyLong => 0,
            Self::LongStart => 1,
            Self::EightShort => 2,
            Self::LongStop => 3,
        }
    }
    pub fn is_eight_short(&self) -> bool {
        matches!(self, Self::EightShort)
    }
    /// Windows (transforms) in one frame: 1 long or 8 short.
    pub fn window_count(&self) -> usize {
        if self.is_eight_short() {
            8
        } else {
            1
        }
    }
}

/// Modified Bessel function of the first kind, order 0,
/// by its (everywhere convergent) power series. Only used
/// to build the KBD windows once.
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0f64;
    let mut term = 1.0f64;
    let quarter_x_sq = (x / 2.0) * (x / 2.0);
    for k in 1..=64u32 {
        term *= quarter_x_sq / f64::from(k * k);
        sum += term;
        if term < sum * 1e-17 {
            break;
        }
    }
    sum
}

fn build_window(shape: AacWindowShape, coeffs: usize) -> Vec<f32> {
    let n = coeffs;
    match shape {
        AacWindowShape::Sine => (0..2 * n)
            .map(|i| (std::f64::consts::PI * (i as f64 + 0.5) / (2.0 * n as f64)).sin() as f32)
            .collect(),
        AacWindowShape::Kbd => {
            // alpha = 4 for the long window, 6 for the short.
            let alpha = if n == AAC_LONG_COEFFS { 4.0 } else { 6.0 };
            let f: Vec<f64> = (0..=n)
                .map(|j| {
                    let t = 2.0 * j as f64 / n as f64 - 1.0;
                    bessel_i0(std::f64::consts::PI * alpha * (1.0 - t * t).max(0.0).sqrt())
                })
                .collect();
            let total: f64 = f.iter().sum();
            let mut prefix = vec![0.0f64; n + 1];
            for j in 0..=n {
                prefix[j] = f[j] + if j == 0 { 0.0 } else { prefix[j - 1] };
            }
            (0..2 * n)
                .map(|i| {
                    let m = if i < n { i } else { 2 * n - 1 - i };
                    (prefix[m] / total).sqrt() as f32
                })
                .collect()
        }
    }
}

/// Full window (length `2 * coeffs`) for a shape, or `None`
/// unless `coeffs` is 1024 (long) or 128 (short). Cached;
/// the returned slice is shared and immutable.
pub fn aac_window(shape: AacWindowShape, coeffs: usize) -> Option<&'static [f32]> {
    static SINE_LONG: OnceLock<Vec<f32>> = OnceLock::new();
    static KBD_LONG: OnceLock<Vec<f32>> = OnceLock::new();
    static SINE_SHORT: OnceLock<Vec<f32>> = OnceLock::new();
    static KBD_SHORT: OnceLock<Vec<f32>> = OnceLock::new();
    let cell = match (shape, coeffs) {
        (AacWindowShape::Sine, AAC_LONG_COEFFS) => &SINE_LONG,
        (AacWindowShape::Kbd, AAC_LONG_COEFFS) => &KBD_LONG,
        (AacWindowShape::Sine, AAC_SHORT_COEFFS) => &SINE_SHORT,
        (AacWindowShape::Kbd, AAC_SHORT_COEFFS) => &KBD_SHORT,
        _ => return None,
    };
    Some(cell.get_or_init(|| build_window(shape, coeffs)))
}

/// IMDCT cosine kernel, row-major `[i * coeffs + k]`:
/// `cos((pi/coeffs) * (i + (coeffs+1)/2) * (k + 1/2))`.
fn imdct_kernel(coeffs: usize) -> Option<&'static [f32]> {
    static LONG: OnceLock<Vec<f32>> = OnceLock::new();
    static SHORT: OnceLock<Vec<f32>> = OnceLock::new();
    let cell = match coeffs {
        AAC_LONG_COEFFS => &LONG,
        AAC_SHORT_COEFFS => &SHORT,
        _ => return None,
    };
    Some(cell.get_or_init(|| {
        let n = coeffs;
        let mut table = vec![0.0f32; 2 * n * n];
        for i in 0..2 * n {
            for k in 0..n {
                let angle = (std::f64::consts::PI / n as f64)
                    * (i as f64 + (n as f64 + 1.0) / 2.0)
                    * (k as f64 + 0.5);
                table[i * n + k] = angle.cos() as f32;
            }
        }
        table
    }))
}

/// AAC IMDCT (ISO/IEC 14496-3 §4.6.11.3.3): `coeffs`
/// spectral values (1024 or 128) to `2 * coeffs` time-domain
/// samples, `out[i] = (1/coeffs) * sum_k X[k] *
/// cos((pi/coeffs)(i + (coeffs+1)/2)(k + 1/2))` — the
/// spec's `2/N` factor with `N = 2 * coeffs` the window
/// length. Note the spec's spectrum is in 16-bit PCM units,
/// so a spectrum straight from [`aac_inverse_quantize`]
/// synthesizes PCM peaking near +/-32768; callers normalize
/// by 1/32768 for the +/-1.0 float domain (as
/// [`crate::aac_spectral`] does). The window and
/// overlap-add are [`AacFilterbank`]'s job, not this
/// function's. Returns `false` (writing nothing) unless the
/// lengths are exactly a supported pair. Non-finite spectral
/// values are treated as zero so corrupt input cannot
/// produce NaN samples.
pub fn aac_imdct(spectrum: &[f32], out: &mut [f32]) -> bool {
    let n = spectrum.len();
    let Some(kernel) = imdct_kernel(n) else {
        return false;
    };
    if out.len() != 2 * n {
        return false;
    }
    let scale = 1.0f64 / n as f64;
    for (i, slot) in out.iter_mut().enumerate() {
        let row = &kernel[i * n..(i + 1) * n];
        let mut sum = 0.0f64;
        for (k, &x) in spectrum.iter().enumerate() {
            if x.is_finite() {
                sum += f64::from(x) * f64::from(row[k]);
            }
        }
        *slot = (sum * scale) as f32;
    }
    true
}

/// Inverse quantization + scalefactor gain
/// (ISO/IEC 14496-3 §4.6.3):
/// `sign(q) * |q|^(4/3) * 2^(0.25 * (scalefactor - 100))`.
/// `q` is a Huffman-decoded quantized coefficient (spec
/// range +/-8191); `scalefactor` is the band's absolute
/// scalefactor (global gain plus accumulated deltas).
/// Out-of-domain inputs are clamped (scalefactor to
/// `0..=255`, the 8-bit global-gain domain) and the result
/// is always finite.
pub fn aac_inverse_quantize(q: i32, scalefactor: i32) -> f32 {
    if q == 0 {
        return 0.0;
    }
    let magnitude = f64::from(q.unsigned_abs()).powf(4.0 / 3.0);
    let gain = (0.25 * f64::from(scalefactor.clamp(0, 255) - 100)).exp2();
    let value = magnitude * gain;
    let signed = if q < 0 { -value } else { value };
    signed.clamp(f64::from(f32::MIN), f64::from(f32::MAX)) as f32
}

/// Stateful per-channel synthesis filterbank: IMDCT +
/// window + overlap-add. Feed one frame at a time with
/// [`AacFilterbank::process`]; each call returns the 1024
/// PCM samples for that frame. The first frame after
/// construction/reset has a zero overlap tail, matching a
/// decoder starting at a stream head (the encoder's priming
/// samples are a container/edit-list concern upstream).
pub struct AacFilterbank {
    overlap: [f32; AAC_FRAME_SAMPLES],
    prev_shape: AacWindowShape,
}

impl Default for AacFilterbank {
    fn default() -> Self {
        Self::new()
    }
}

impl AacFilterbank {
    pub fn new() -> Self {
        Self {
            overlap: [0.0; AAC_FRAME_SAMPLES],
            // The shape before the first frame is never
            // observable in a well-formed stream beyond the
            // (zero) overlap; sine is the conventional seed.
            prev_shape: AacWindowShape::Sine,
        }
    }

    pub fn reset(&mut self) {
        self.overlap = [0.0; AAC_FRAME_SAMPLES];
        self.prev_shape = AacWindowShape::Sine;
    }

    /// Window shape signalled by the previous processed
    /// frame (the shape the next frame's left slope uses).
    pub fn prev_shape(&self) -> AacWindowShape {
        self.prev_shape
    }

    /// Synthesize one frame. `spectrum` is the channel's
    /// 1024 dequantized coefficients: for long sequences the
    /// single block, for eight-short the eight 128-coefficient
    /// blocks in window order (de-grouping the bitstream's
    /// grouped layout is the spectral stage's job). `shape`
    /// is this frame's `window_shape`; the left slope uses
    /// the previous frame's shape, per spec. Returns `None`
    /// (state unchanged) unless `spectrum.len() == 1024`.
    pub fn process(
        &mut self,
        sequence: AacWindowSequence,
        shape: AacWindowShape,
        spectrum: &[f32],
    ) -> Option<[f32; AAC_FRAME_SAMPLES]> {
        if spectrum.len() != AAC_FRAME_SAMPLES {
            return None;
        }
        // Windowed 2048-sample frame before overlap-add.
        let mut frame = [0.0f32; 2 * AAC_FRAME_SAMPLES];
        if sequence.is_eight_short() {
            let prev_short = aac_window(self.prev_shape, AAC_SHORT_COEFFS)?;
            let curr_short = aac_window(shape, AAC_SHORT_COEFFS)?;
            let mut block = [0.0f32; 2 * AAC_SHORT_COEFFS];
            for w in 0..8 {
                aac_imdct(
                    &spectrum[w * AAC_SHORT_COEFFS..(w + 1) * AAC_SHORT_COEFFS],
                    &mut block,
                );
                // First short block's left slope matches the
                // previous frame's right slope (prev shape);
                // every other slope uses the current shape.
                let left = if w == 0 { prev_short } else { curr_short };
                let base = TRANSITION_FLAT + w * AAC_SHORT_COEFFS;
                for i in 0..AAC_SHORT_COEFFS {
                    frame[base + i] += block[i] * left[i];
                    frame[base + AAC_SHORT_COEFFS + i] +=
                        block[AAC_SHORT_COEFFS + i] * curr_short[AAC_SHORT_COEFFS + i];
                }
            }
        } else {
            let prev_long = aac_window(self.prev_shape, AAC_LONG_COEFFS)?;
            let curr_long = aac_window(shape, AAC_LONG_COEFFS)?;
            let prev_short = aac_window(self.prev_shape, AAC_SHORT_COEFFS)?;
            let curr_short = aac_window(shape, AAC_SHORT_COEFFS)?;
            let mut block = [0.0f32; 2 * AAC_LONG_COEFFS];
            aac_imdct(spectrum, &mut block);
            let mut window = [0.0f32; 2 * AAC_FRAME_SAMPLES];
            match sequence {
                AacWindowSequence::OnlyLong => {
                    window[..AAC_FRAME_SAMPLES].copy_from_slice(&prev_long[..AAC_FRAME_SAMPLES]);
                    window[AAC_FRAME_SAMPLES..].copy_from_slice(&curr_long[AAC_FRAME_SAMPLES..]);
                }
                AacWindowSequence::LongStart => {
                    window[..AAC_FRAME_SAMPLES].copy_from_slice(&prev_long[..AAC_FRAME_SAMPLES]);
                    let flat = AAC_FRAME_SAMPLES + TRANSITION_FLAT;
                    window[AAC_FRAME_SAMPLES..flat].fill(1.0);
                    window[flat..flat + AAC_SHORT_COEFFS]
                        .copy_from_slice(&curr_short[AAC_SHORT_COEFFS..]);
                    // Remaining TRANSITION_FLAT samples stay 0.
                }
                AacWindowSequence::LongStop => {
                    window[TRANSITION_FLAT..TRANSITION_FLAT + AAC_SHORT_COEFFS]
                        .copy_from_slice(&prev_short[..AAC_SHORT_COEFFS]);
                    let flat = TRANSITION_FLAT + AAC_SHORT_COEFFS;
                    window[flat..AAC_FRAME_SAMPLES].fill(1.0);
                    window[AAC_FRAME_SAMPLES..].copy_from_slice(&curr_long[AAC_FRAME_SAMPLES..]);
                }
                AacWindowSequence::EightShort => unreachable!("handled above"),
            }
            for i in 0..2 * AAC_FRAME_SAMPLES {
                frame[i] = block[i] * window[i];
            }
        }
        let mut out = [0.0f32; AAC_FRAME_SAMPLES];
        for i in 0..AAC_FRAME_SAMPLES {
            out[i] = (self.overlap[i] + frame[i]).clamp(-SAMPLE_CLAMP, SAMPLE_CLAMP);
            self.overlap[i] = frame[AAC_FRAME_SAMPLES + i].clamp(-SAMPLE_CLAMP, SAMPLE_CLAMP);
        }
        self.prev_shape = shape;
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(actual: f32, expected: f64, tol: f64, what: &str) {
        assert!(
            (f64::from(actual) - expected).abs() <= tol,
            "{what}: got {actual}, expected {expected}"
        );
    }

    #[test]
    fn window_known_vectors_and_princen_bradley() {
        // Independently computed from the spec formulas
        // (sine: sin(pi (i+1/2) / 2N); KBD alpha 4/6 with the
        // Bessel-I0 cumulative-sum definition).
        let cases: [(AacWindowShape, usize, [f64; 4]); 4] = [
            (
                AacWindowShape::Sine,
                1024,
                [
                    0.0007669903187427045,
                    0.7076489172556844,
                    0.9999997058628822,
                    0.0007669903187429077,
                ],
            ),
            (
                AacWindowShape::Kbd,
                1024,
                [
                    0.0002925615348376497,
                    0.7080928462716053,
                    0.9999999572038732,
                    0.0002925615348376497,
                ],
            ),
            (
                AacWindowShape::Sine,
                128,
                [
                    0.006135884649154475,
                    0.7114321957452164,
                    0.9999811752826011,
                    0.006135884649154799,
                ],
            ),
            (
                AacWindowShape::Kbd,
                128,
                [
                    4.379570409412748e-05,
                    0.7166758128747093,
                    0.9999999990409681,
                    4.379570409412748e-05,
                ],
            ),
        ];
        for (shape, n, expected) in cases {
            let w = aac_window(shape, n).unwrap();
            assert_eq!(w.len(), 2 * n);
            close(w[0], expected[0], 1e-7, "window[0]");
            close(w[n / 2], expected[1], 1e-6, "window[n/2]");
            close(w[n - 1], expected[2], 1e-6, "window[n-1]");
            close(w[2 * n - 1], expected[3], 1e-7, "window[2n-1]");
            for i in 0..n {
                // Princen-Bradley + symmetry: the conditions
                // time-domain aliasing cancellation rests on.
                let pb = f64::from(w[i]).powi(2) + f64::from(w[i + n]).powi(2);
                assert!((pb - 1.0).abs() < 1e-6, "{shape:?} {n} PB at {i}: {pb}");
                assert!(
                    (w[i] - w[2 * n - 1 - i]).abs() < 1e-7,
                    "{shape:?} {n} symmetry {i}"
                );
                assert!((0.0..=1.0).contains(&w[i]));
            }
        }
        assert!(aac_window(AacWindowShape::Sine, 960).is_none());
        assert!(aac_window(AacWindowShape::Kbd, 0).is_none());
    }

    #[test]
    fn imdct_known_vectors() {
        // Single-coefficient spectra; expected values from
        // the closed form (A/N) cos((pi/N)(i+(N+1)/2)(k+1/2)).
        let mut spectrum = vec![0.0f32; 1024];
        spectrum[0] = 1024.0;
        let mut out = vec![0.0f32; 2048];
        assert!(aac_imdct(&spectrum, &mut out));
        close(out[0], 0.7065642291447096, 1e-6, "long k0 i0");
        close(out[1], 0.7054778784198522, 1e-6, "long k0 i1");
        close(out[512], -0.0007669903187427239, 1e-6, "long k0 i512");
        close(out[1024], -0.7076489172556844, 1e-6, "long k0 i1024");
        close(out[2047], -0.7076489172556845, 1e-6, "long k0 i2047");

        spectrum = vec![0.0f32; 1024];
        spectrum[17] = 512.0;
        assert!(aac_imdct(&spectrum, &mut out));
        close(out[0], -0.3629158886113841, 1e-6, "long k17 i0");
        close(out[512], 0.013420719849550272, 1e-6, "long k17 i512");
        close(out[2047], 0.3439361245833422, 1e-6, "long k17 i2047");

        let mut short_spec = vec![0.0f32; 128];
        short_spec[3] = 128.0;
        let mut short_out = vec![0.0f32; 256];
        assert!(aac_imdct(&short_spec, &mut short_out));
        close(short_out[0], 0.7368165688773698, 1e-6, "short k3 i0");
        close(short_out[64], 0.042938256934939585, 1e-6, "short k3 i64");
        close(short_out[128], -0.676092703575315, 1e-6, "short k3 i128");
        close(short_out[255], -0.6760927035753138, 1e-6, "short k3 i255");

        // Zero, non-finite and bad lengths.
        assert!(aac_imdct(&vec![0.0; 128], &mut short_out));
        assert!(short_out.iter().all(|&x| x == 0.0));
        short_spec[3] = f32::NAN;
        short_spec[4] = f32::INFINITY;
        assert!(aac_imdct(&short_spec, &mut short_out));
        assert!(short_out.iter().all(|x| x.is_finite() && *x == 0.0));
        assert!(!aac_imdct(&vec![0.0; 512], &mut vec![0.0; 1024]));
        assert!(!aac_imdct(&vec![0.0; 128], &mut vec![0.0; 128]));
    }

    #[test]
    fn inverse_quantize_known_vectors_and_bounds() {
        close(aac_inverse_quantize(1, 100), 1.0, 1e-7, "q1 sf100");
        close(aac_inverse_quantize(-8, 104), -32.0, 1e-5, "q-8 sf104");
        close(aac_inverse_quantize(27, 96), 40.5, 1e-5, "q27 sf96");
        close(
            aac_inverse_quantize(8191, 100),
            165113.4940829452,
            0.01,
            "q8191 sf100",
        );
        close(
            aac_inverse_quantize(2, 101),
            2.996614153753363,
            1e-6,
            "q2 sf101",
        );
        assert_eq!(aac_inverse_quantize(0, 200), 0.0);
        for q in [i32::MIN, i32::MAX, -8191, 8191] {
            for sf in [-1000, 0, 100, 255, 1000] {
                assert!(aac_inverse_quantize(q, sf).is_finite(), "q {q} sf {sf}");
            }
        }
        // Scalefactor clamping is exact, not approximate.
        assert_eq!(aac_inverse_quantize(3, 999), aac_inverse_quantize(3, 255));
        assert_eq!(aac_inverse_quantize(3, -999), aac_inverse_quantize(3, 0));
    }

    /// Analysis window for one frame, constructed the way
    /// the spec pairs it with synthesis (left slope prev
    /// shape, right slope current shape; eight-short first
    /// block left slope prev shape). Returns per-transform
    /// windows with their offsets in the 2048 frame.
    fn analysis_windows(
        seq: AacWindowSequence,
        prev: AacWindowShape,
        curr: AacWindowShape,
    ) -> Vec<(usize, Vec<f32>)> {
        let long = |s| aac_window(s, AAC_LONG_COEFFS).unwrap();
        let short = |s| aac_window(s, AAC_SHORT_COEFFS).unwrap();
        match seq {
            AacWindowSequence::EightShort => (0..8)
                .map(|w| {
                    let left = if w == 0 { short(prev) } else { short(curr) };
                    let mut win = Vec::with_capacity(256);
                    win.extend_from_slice(&left[..128]);
                    win.extend_from_slice(&short(curr)[128..]);
                    (TRANSITION_FLAT + w * 128, win)
                })
                .collect(),
            _ => {
                let mut win = vec![0.0f32; 2048];
                match seq {
                    AacWindowSequence::OnlyLong => {
                        win[..1024].copy_from_slice(&long(prev)[..1024]);
                        win[1024..].copy_from_slice(&long(curr)[1024..]);
                    }
                    AacWindowSequence::LongStart => {
                        win[..1024].copy_from_slice(&long(prev)[..1024]);
                        win[1024..1024 + TRANSITION_FLAT].fill(1.0);
                        win[1024 + TRANSITION_FLAT..1024 + TRANSITION_FLAT + 128]
                            .copy_from_slice(&short(curr)[128..]);
                    }
                    AacWindowSequence::LongStop => {
                        win[TRANSITION_FLAT..TRANSITION_FLAT + 128]
                            .copy_from_slice(&short(prev)[..128]);
                        win[TRANSITION_FLAT + 128..1024].fill(1.0);
                        win[1024..].copy_from_slice(&long(curr)[1024..]);
                    }
                    AacWindowSequence::EightShort => unreachable!(),
                }
                vec![(0, win)]
            }
        }
    }

    #[test]
    fn filterbank_perfect_reconstruction_across_sequences_and_shapes() {
        use AacWindowSequence::*;
        use AacWindowShape::*;
        // Two long/short transition cycles with a shape
        // change on (almost) every frame, incl. the
        // long-stop -> long-start adjacency.
        let plan: [(AacWindowSequence, AacWindowShape); 12] = [
            (OnlyLong, Sine),
            (OnlyLong, Kbd),
            (LongStart, Sine),
            (EightShort, Kbd),
            (EightShort, Sine),
            (LongStop, Kbd),
            (LongStart, Kbd),
            (EightShort, Sine),
            (LongStop, Sine),
            (OnlyLong, Kbd),
            (OnlyLong, Sine),
            (OnlyLong, Sine),
        ];
        // Deterministic pseudo-random signal in [-0.8, 0.8].
        let total = (plan.len() + 2) * 1024;
        let mut state = 0x1234_5678u32;
        let signal: Vec<f64> = (0..total)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                f64::from(state >> 8) / f64::from(1 << 24) * 1.6 - 0.8
            })
            .collect();
        let sample = |idx: i64| -> f64 {
            if idx < 0 || idx as usize >= signal.len() {
                0.0
            } else {
                signal[idx as usize]
            }
        };

        let mut fb = AacFilterbank::new();
        let mut prev_shape = Sine; // filterbank seed
        let mut max_err = 0.0f64;
        for (frame, &(seq, shape)) in plan.iter().enumerate() {
            // Analysis MDCT: X[k] = 2 * sum_i w[i] x[i]
            // cos((pi/N)(i+(N+1)/2)(k+1/2)), the forward
            // transform paired with the spec IMDCT factor.
            let frame_start = frame as i64 * 1024;
            let mut spectrum = vec![0.0f32; 1024];
            for (t, (offset, win)) in analysis_windows(seq, prev_shape, shape).iter().enumerate() {
                let n = win.len() / 2;
                // Cosine basis from the (known-vector-tested)
                // IMDCT kernel table; the analysis itself --
                // windowing, factor 2, frame placement -- is
                // constructed independently here.
                let basis = imdct_kernel(n).unwrap();
                for k in 0..n {
                    let mut sum = 0.0f64;
                    for (i, &w) in win.iter().enumerate() {
                        sum += f64::from(w)
                            * sample(frame_start + (*offset + i) as i64)
                            * f64::from(basis[i * n + k]);
                    }
                    spectrum[t * n + k] = (2.0 * sum) as f32;
                }
            }
            let out = fb.process(seq, shape, &spectrum).unwrap();
            assert_eq!(fb.prev_shape(), shape);
            prev_shape = shape;
            // Frame 0 lacks the previous overlap tail; every
            // later frame must reconstruct the signal exactly
            // (to f32 table precision).
            if frame >= 1 {
                for i in 0..1024 {
                    let expected = signal[frame * 1024 + i];
                    max_err = max_err.max((f64::from(out[i]) - expected).abs());
                }
            }
        }
        assert!(max_err < 1e-4, "perfect-reconstruction max error {max_err}");
    }

    #[test]
    fn filterbank_rejects_bad_length_and_bounds_corrupt_spectra() {
        let mut fb = AacFilterbank::new();
        assert!(fb
            .process(
                AacWindowSequence::OnlyLong,
                AacWindowShape::Kbd,
                &[0.0; 512]
            )
            .is_none());
        assert_eq!(
            fb.prev_shape(),
            AacWindowShape::Sine,
            "state unchanged on reject"
        );

        // NaN/inf/huge coefficients: finite, clamped output,
        // and the next (clean) frame is not poisoned.
        let mut spectrum = vec![f32::NAN; 1024];
        spectrum[0] = f32::INFINITY;
        spectrum[1] = 3.0e38;
        spectrum[2] = -3.0e38;
        let out = fb
            .process(
                AacWindowSequence::EightShort,
                AacWindowShape::Kbd,
                &spectrum,
            )
            .unwrap();
        assert!(out.iter().all(|x| x.is_finite() && x.abs() <= SAMPLE_CLAMP));
        let out = fb
            .process(
                AacWindowSequence::LongStop,
                AacWindowShape::Sine,
                &[0.0; 1024],
            )
            .unwrap();
        assert!(out.iter().all(|x| x.is_finite() && x.abs() <= SAMPLE_CLAMP));

        // Reset returns to the fresh state exactly.
        fb.reset();
        assert_eq!(fb.prev_shape(), AacWindowShape::Sine);
        let mut fresh = AacFilterbank::new();
        let spec: Vec<f32> = (0..1024).map(|i| (i as f32 - 512.0) * 0.01).collect();
        assert_eq!(
            fb.process(AacWindowSequence::OnlyLong, AacWindowShape::Sine, &spec),
            fresh.process(AacWindowSequence::OnlyLong, AacWindowShape::Sine, &spec)
        );
    }

    #[test]
    fn sequence_and_shape_bit_mappings() {
        assert_eq!(
            AacWindowSequence::from_bits(0),
            Some(AacWindowSequence::OnlyLong)
        );
        assert_eq!(
            AacWindowSequence::from_bits(1),
            Some(AacWindowSequence::LongStart)
        );
        assert_eq!(
            AacWindowSequence::from_bits(2),
            Some(AacWindowSequence::EightShort)
        );
        assert_eq!(
            AacWindowSequence::from_bits(3),
            Some(AacWindowSequence::LongStop)
        );
        assert_eq!(AacWindowSequence::from_bits(4), None);
        for seq in [
            AacWindowSequence::OnlyLong,
            AacWindowSequence::LongStart,
            AacWindowSequence::EightShort,
            AacWindowSequence::LongStop,
        ] {
            assert_eq!(AacWindowSequence::from_bits(seq.bits()), Some(seq));
        }
        assert_eq!(AacWindowSequence::EightShort.window_count(), 8);
        assert_eq!(AacWindowSequence::OnlyLong.window_count(), 1);
        assert_eq!(AacWindowShape::from_bit(false), AacWindowShape::Sine);
        assert_eq!(AacWindowShape::from_bit(true), AacWindowShape::Kbd);
        assert!(!AacWindowShape::Sine.bit() && AacWindowShape::Kbd.bit());
    }
}
