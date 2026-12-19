//! Streaming sample-rate conversion: windowed-sinc (Kaiser) FIR.
//!
//! Why this exists: the ALSA-direct sink opens the hardware at the
//! track's exact rate and honestly fails when the device cannot do
//! that rate (common for 22050 / 32000 / 96000 Hz tracks on
//! 48000 Hz-only hardware). With a resampler the engine can retry
//! the device at a standard rate and convert, instead of dropping
//! to decode-only silence. It also gives `--probe --resample` a
//! real conversion path to verify headlessly.
//!
//! Design: direct-form convolution per output frame,
//! `h(t) = scale * sinc(scale * t) * kaiser(t / half_width)`,
//! where `t` is in input samples, `scale = min(1, out/in)` sets
//! the anti-alias cutoff at the lower Nyquist, and the kernel
//! spans [`ZERO_CROSSINGS`] sinc zero crossings on each side
//! (half-width `ZERO_CROSSINGS / scale` input samples). Kaiser
//! beta 10 puts stopband ripple around -90 dB; the tests measure
//! alias/image suppression and passband error against analytic
//! sines rather than trusting the design numbers.
//!
//! Streaming contract:
//! - Output frame `n` is centered at input position
//!   `n * in_rate / out_rate` exactly (no group-delay shift), so
//!   position accounting in the engine stays sample-true.
//! - `process` emits every output frame whose full kernel is
//!   covered by input fed so far; the tail is held back
//!   (`latency_input_frames`) until more input or `finish`.
//! - `finish` flushes to `round(total_in * out / in)` frames,
//!   treating samples past the end as silence, matching the
//!   silence assumed before the first frame.
//! - Chunked feeding is bit-identical to one-shot feeding: the
//!   math depends only on absolute frame indices.
//! - Equal rates are an exact passthrough (no filtering, no
//!   latency), so the common native-rate path is untouched.
//!
//! Cost: about `2 * ZERO_CROSSINGS / scale` multiply-adds per
//! output sample per channel (64 at unity-or-up, 192 for
//! 48000 -> 16000), trivial next to decoding. No dependencies;
//! f64 kernel math, f32 samples.

use std::f64::consts::PI;

/// Sinc zero crossings kept on each side of the kernel center.
const ZERO_CROSSINGS: f64 = 32.0;
/// Kaiser window beta (~-90 dB stopband design target).
const KAISER_BETA: f64 = 10.0;
/// Rate/channel clamps: a forged header rate (1 Hz or
/// 4 GHz) or CLI `--resample` value must not turn one input
/// frame into unbounded output work. Real audio rates live
/// well inside this range; out-of-range requests clamp to
/// the nearest bound (callers that need exactness validate
/// before constructing, as the CLI does).
pub const MIN_RATE: u32 = 4_000;
pub const MAX_RATE: u32 = 768_000;
const MAX_CHANNELS: usize = 64;

pub struct Resampler {
    in_rate: u32,
    out_rate: u32,
    channels: usize,
    /// min(1, out/in): anti-alias cutoff scale.
    scale: f64,
    /// Kernel half-width in input samples.
    half_width: f64,
    /// Interleaved input history; `history[0]` is input frame
    /// `history_base`. Pruned as output advances.
    history: Vec<f32>,
    history_base: u64,
    total_in: u64,
    next_out: u64,
    finished: bool,
    /// bessel_i0(KAISER_BETA), precomputed once.
    i0_denom: f64,
    /// Per-frame kernel weights scratch (reused, no alloc/frame).
    weights: Vec<f64>,
}

impl Resampler {
    pub fn new(in_rate: u32, out_rate: u32, channels: usize) -> Self {
        let in_rate = in_rate.clamp(MIN_RATE, MAX_RATE);
        let out_rate = out_rate.clamp(MIN_RATE, MAX_RATE);
        let scale = (out_rate as f64 / in_rate as f64).min(1.0);
        Self {
            in_rate,
            out_rate,
            channels: channels.clamp(1, MAX_CHANNELS),
            scale,
            half_width: ZERO_CROSSINGS / scale,
            history: Vec::new(),
            history_base: 0,
            total_in: 0,
            next_out: 0,
            finished: false,
            i0_denom: bessel_i0(KAISER_BETA),
            weights: Vec::new(),
        }
    }

    pub fn in_rate(&self) -> u32 {
        self.in_rate
    }
    pub fn out_rate(&self) -> u32 {
        self.out_rate
    }
    pub fn is_identity(&self) -> bool {
        self.in_rate == self.out_rate
    }
    /// Input frames held back before their output can be emitted.
    pub fn latency_input_frames(&self) -> u64 {
        if self.is_identity() {
            0
        } else {
            self.half_width.ceil() as u64
        }
    }
    pub fn total_in(&self) -> u64 {
        self.total_in
    }
    pub fn total_out(&self) -> u64 {
        self.next_out
    }
    /// Output frame count `finish` will have produced in total.
    pub fn expected_total_out(&self) -> u64 {
        (self.total_in as f64 * self.out_rate as f64 / self.in_rate as f64).round() as u64
    }

    /// Drop all state (seek / track switch). Rates are kept.
    pub fn reset(&mut self) {
        self.history.clear();
        self.history_base = 0;
        self.total_in = 0;
        self.next_out = 0;
        self.finished = false;
    }

    /// Feed interleaved input; appends resampled frames to `out`.
    /// Returns output frames appended. Feeding after `finish`
    /// without `reset` appends nothing (the stream is closed).
    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) -> usize {
        if self.finished {
            return 0;
        }
        let frames = input.len() / self.channels;
        // A forged/corrupt decoder frame must not poison the
        // output (or the FIR history) with NaN/inf: non-finite
        // input samples are silence.
        let clean = |s: &f32| if s.is_finite() { *s } else { 0.0 };
        if self.is_identity() {
            out.extend(input[..frames * self.channels].iter().map(clean));
            self.total_in += frames as u64;
            self.next_out += frames as u64;
            return frames;
        }
        self.history
            .extend(input[..frames * self.channels].iter().map(clean));
        self.total_in += frames as u64;
        self.emit(out, false)
    }

    /// Flush the held-back tail (silence past the end). Returns
    /// output frames appended. Idempotent.
    pub fn finish(&mut self, out: &mut Vec<f32>) -> usize {
        if self.finished || self.is_identity() {
            self.finished = true;
            return 0;
        }
        self.finished = true;
        self.emit(out, true)
    }

    fn emit(&mut self, out: &mut Vec<f32>, flushing: bool) -> usize {
        let ratio = self.in_rate as f64 / self.out_rate as f64;
        let target = if flushing {
            self.expected_total_out()
        } else {
            // Last output whose kernel right edge is covered.
            // center + half_width <= total_in
            // n <= (total_in - half_width) / ratio
            let covered = (self.total_in as f64 - self.half_width) / ratio;
            if covered < 0.0 {
                self.next_out
            } else {
                (covered.floor() as u64 + 1).max(self.next_out)
            }
        };
        let start = out.len();
        while self.next_out < target {
            let center = self.next_out as f64 * ratio;
            self.render_frame(center, out);
            self.next_out += 1;
        }
        self.prune();
        (out.len() - start) / self.channels
    }

    fn render_frame(&mut self, center: f64, out: &mut Vec<f32>) {
        let lo = (center - self.half_width).ceil() as i64;
        let hi = (center + self.half_width).floor() as i64;
        // Kernel weights once per frame, shared by all channels.
        self.weights.clear();
        for i in lo..=hi {
            self.weights.push(self.kernel(center - i as f64));
        }
        for ch in 0..self.channels {
            let mut acc = 0.0f64;
            for (k, i) in (lo..=hi).enumerate() {
                if i < 0 || i as u64 >= self.total_in {
                    continue; // silence outside the stream
                }
                let rel = i as u64 - self.history_base;
                let sample = self.history[rel as usize * self.channels + ch] as f64;
                acc += sample * self.weights[k];
            }
            out.push(if acc.is_finite() {
                acc as f32
            } else if acc > 0.0 {
                f32::MAX
            } else if acc < 0.0 {
                f32::MIN
            } else {
                0.0
            });
        }
    }

    fn kernel(&self, t: f64) -> f64 {
        let x = t / self.half_width;
        if x.abs() >= 1.0 {
            return 0.0;
        }
        let window = bessel_i0(KAISER_BETA * (1.0 - x * x).sqrt()) / self.i0_denom;
        let s = self.scale * t;
        let sinc = if s.abs() < 1e-12 {
            1.0
        } else {
            (PI * s).sin() / (PI * s)
        };
        self.scale * sinc * window
    }

    fn prune(&mut self) {
        // Keep only history future kernels can still touch.
        let ratio = self.in_rate as f64 / self.out_rate as f64;
        let next_center = self.next_out as f64 * ratio;
        let keep_from = (next_center - self.half_width).floor();
        if keep_from > self.history_base as f64 {
            let drop_frames = ((keep_from as u64).min(self.total_in) - self.history_base) as usize;
            self.history.drain(..drop_frames * self.channels);
            self.history_base += drop_frames as u64;
        }
    }
}

/// Modified Bessel function I0 via its power series; converges
/// quickly for the arguments used here (|x| <= 10).
fn bessel_i0(x: f64) -> f64 {
    let mut sum = 1.0f64;
    let mut term = 1.0f64;
    let quarter_x_sq = x * x / 4.0;
    for k in 1..64 {
        term *= quarter_x_sq / (k as f64 * k as f64);
        sum += term;
        if term < sum * 1e-15 {
            break;
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(rate: u32, freq: f64, amp: f64, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|i| (amp * (2.0 * PI * freq * i as f64 / rate as f64).sin()) as f32)
            .collect()
    }

    fn convert(input: &[f32], in_rate: u32, out_rate: u32, channels: usize) -> Vec<f32> {
        let mut r = Resampler::new(in_rate, out_rate, channels);
        let mut out = Vec::new();
        r.process(input, &mut out);
        r.finish(&mut out);
        out
    }

    /// Amplitude of `freq` in a mono signal via Goertzel/DFT bin,
    /// over the interior (edges excluded: stream-boundary silence
    /// legitimately rings there).
    fn amplitude_at(samples: &[f32], rate: u32, freq: f64, skip: usize) -> f64 {
        let seg = &samples[skip..samples.len().saturating_sub(skip)];
        let (mut re, mut im) = (0.0f64, 0.0f64);
        for (i, &s) in seg.iter().enumerate() {
            let phase = 2.0 * PI * freq * (i + skip) as f64 / rate as f64;
            re += s as f64 * phase.cos();
            im -= s as f64 * phase.sin();
        }
        2.0 * (re * re + im * im).sqrt() / seg.len() as f64
    }

    #[test]
    fn identity_is_bit_exact_passthrough() {
        let input = sine(44100, 440.0, 0.7, 4410);
        let mut r = Resampler::new(44100, 44100, 1);
        let mut out = Vec::new();
        assert_eq!(r.process(&input, &mut out), 4410);
        assert_eq!(r.finish(&mut out), 0);
        assert_eq!(out, input);
        assert_eq!(r.latency_input_frames(), 0);
    }

    #[test]
    fn exact_output_counts() {
        for (in_rate, out_rate, frames) in [
            (44100, 48000, 44100usize),
            (48000, 44100, 48000),
            (22050, 48000, 22050),
            (96000, 44100, 96000),
            (8000, 48000, 8000),
            (48000, 16000, 48000),
            (44100, 48000, 1000), // non-round length
            (32000, 44100, 12345),
        ] {
            let input = vec![0.25f32; frames];
            let out = convert(&input, in_rate, out_rate, 1);
            let expected = (frames as f64 * out_rate as f64 / in_rate as f64).round() as usize;
            assert_eq!(out.len(), expected, "{in_rate}->{out_rate} x{frames}");
        }
    }

    #[test]
    fn dc_gain_is_unity_in_interior() {
        let out = convert(&vec![0.5f32; 44100], 44100, 48000, 1);
        for &s in &out[1000..out.len() - 1000] {
            assert!((s - 0.5).abs() < 1e-4, "dc sample {s}");
        }
        // Downsampling DC too (cutoff scaling must keep gain 1).
        let out = convert(&vec![-0.25f32; 48000], 48000, 16000, 1);
        for &s in &out[1000..out.len() - 1000] {
            assert!((s + 0.25).abs() < 1e-4, "dc sample {s}");
        }
    }

    #[test]
    fn upsampled_sine_matches_analytic() {
        // 1 kHz, 44100 -> 48000: compare sample-by-sample with the
        // ideal sine at the output rate (centers are unshifted, so
        // phase must line up exactly).
        let input = sine(44100, 1000.0, 0.8, 44100);
        let out = convert(&input, 44100, 48000, 1);
        assert_eq!(out.len(), 48000);
        let mut max_err = 0.0f64;
        let mut sum_sq = 0.0f64;
        for i in 1000..out.len() - 1000 {
            let ideal = 0.8 * (2.0 * PI * 1000.0 * i as f64 / 48000.0).sin();
            let err = out[i] as f64 - ideal;
            max_err = max_err.max(err.abs());
            sum_sq += err * err;
        }
        let rms = (sum_sq / (out.len() - 2000) as f64).sqrt();
        assert!(max_err < 2e-3, "max err {max_err}");
        assert!(rms < 5e-4, "rms err {rms}");
        let amp = amplitude_at(&out, 48000, 1000.0, 1000);
        assert!((amp - 0.8).abs() < 1e-3, "amp {amp}");
    }

    #[test]
    fn downsample_preserves_passband_and_kills_alias() {
        // 48000 -> 16000 (Nyquist 8000): 3 kHz must survive,
        // 12 kHz would alias to 4 kHz without the anti-alias
        // filter and must be suppressed > 60 dB.
        let pass = convert(&sine(48000, 3000.0, 0.8, 48000), 48000, 16000, 1);
        let amp = amplitude_at(&pass, 16000, 3000.0, 500);
        assert!((amp - 0.8).abs() < 2e-3, "passband amp {amp}");

        let stop = convert(&sine(48000, 12000.0, 0.8, 48000), 48000, 16000, 1);
        let alias = amplitude_at(&stop, 16000, 4000.0, 500);
        assert!(alias < 0.8 * 1e-3, "alias amp {alias} (want >60dB down)");
    }

    #[test]
    fn upsample_kills_images() {
        // 22050 -> 44100, 5 kHz tone: image at 22050-5000=17050
        // must be suppressed > 60 dB.
        let out = convert(&sine(22050, 5000.0, 0.8, 22050), 22050, 44100, 1);
        let tone = amplitude_at(&out, 44100, 5000.0, 1000);
        let image = amplitude_at(&out, 44100, 17050.0, 1000);
        assert!((tone - 0.8).abs() < 2e-3, "tone amp {tone}");
        assert!(image < 0.8 * 1e-3, "image amp {image} (want >60dB down)");
    }

    #[test]
    fn chunked_feeding_is_bit_identical() {
        let input = sine(32000, 1234.0, 0.6, 32000);
        let one_shot = convert(&input, 32000, 44100, 1);
        let mut r = Resampler::new(32000, 44100, 1);
        let mut out = Vec::new();
        // Awkward chunk sizes, incl. 1-frame and prime lengths.
        let mut pos = 0;
        for chunk in [1usize, 7, 2048, 3, 8191, 100, 16000] {
            let end = (pos + chunk).min(input.len());
            r.process(&input[pos..end], &mut out);
            pos = end;
        }
        r.process(&input[pos..], &mut out);
        r.finish(&mut out);
        assert_eq!(out, one_shot);
    }

    #[test]
    fn stereo_channels_stay_independent() {
        // Left 440 Hz, right silence: right must stay silent and
        // left must keep its amplitude (no channel bleed).
        let left = sine(22050, 440.0, 0.5, 22050);
        let mut input = Vec::new();
        for &s in &left {
            input.push(s);
            input.push(0.0);
        }
        let out = convert(&input, 22050, 48000, 2);
        assert_eq!(out.len(), 48000 * 2);
        let l: Vec<f32> = out.iter().step_by(2).copied().collect();
        assert!(out.iter().skip(1).step_by(2).all(|&s| s == 0.0));
        let amp = amplitude_at(&l, 48000, 440.0, 1000);
        assert!((amp - 0.5).abs() < 2e-3, "left amp {amp}");
    }

    #[test]
    fn silence_and_reset_and_finish_idempotent() {
        let out = convert(&vec![0.0f32; 4410], 44100, 48000, 1);
        assert!(out.iter().all(|&s| s == 0.0));

        let mut r = Resampler::new(44100, 48000, 1);
        let mut out = Vec::new();
        r.process(&sine(44100, 440.0, 0.5, 4410), &mut out);
        r.finish(&mut out);
        let len = out.len();
        assert_eq!(r.finish(&mut out), 0);
        assert_eq!(r.process(&[1.0; 100], &mut out), 0); // closed
        assert_eq!(out.len(), len);
        r.reset();
        let mut out2 = Vec::new();
        r.process(&sine(44100, 440.0, 0.5, 4410), &mut out2);
        r.finish(&mut out2);
        assert_eq!(out2, out); // reset reproduces exactly
    }

    #[test]
    fn impulse_peak_lands_on_center() {
        // Impulse at input frame 1000, 44100 -> 48000: peak output
        // frame must be round(1000 * 48000/44100) = 1088, proving
        // no group-delay shift in position accounting.
        let mut input = vec![0.0f32; 4410];
        input[1000] = 1.0;
        let out = convert(&input, 44100, 48000, 1);
        let peak = out
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.abs().partial_cmp(&b.1.abs()).unwrap())
            .unwrap()
            .0;
        assert_eq!(peak, 1088);
    }
}

#[cfg(test)]
mod proof5_tests {
    use super::*;

    #[test]
    fn proof5_nonfinite_input_never_reaches_output() {
        for (in_rate, out_rate) in [(48000, 48000), (44100, 48000), (48000, 16000)] {
            let mut r = Resampler::new(in_rate, out_rate, 2);
            let mut input = vec![0.25f32; 8192];
            input[100] = f32::NAN;
            input[101] = f32::INFINITY;
            input[4000] = f32::NEG_INFINITY;
            let mut out = Vec::new();
            r.process(&input, &mut out);
            r.finish(&mut out);
            assert!(!out.is_empty());
            assert!(
                out.iter().all(|s| s.is_finite()),
                "non-finite sample in {in_rate}->{out_rate} output"
            );
        }
    }
}
