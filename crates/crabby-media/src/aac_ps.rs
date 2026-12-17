//! Parametric Stereo (HE-AAC v2) DSP stages: the hybrid
//! filterbank that refines the lowest SBR QMF band, and
//! the allpass decorrelator that synthesizes the
//! diffuse component.
//!
//! Honest scope: these are the signal-processing stages
//! only. PS parameter bitstream parsing (IID/ICC/IPD/OPD
//! Huffman data in the SBR extension) and stereo mixing
//! are not wired yet, so HE-AAC v2 playback stays named
//! unsupported in [`crate::aac`] / [`crate::mp4`]; nothing
//! here fakes a second channel. Fixtures are synthetic;
//! no HE-AAC v2 encoder stream has been decoded through
//! these stages.
//!
//! Hybrid filterbank: PS works on 71 hybrid bands — the
//! 64-band SBR QMF output with the lowest QMF band split
//! into 8 sub-subbands, because one QMF band is far too
//! wide at low frequencies for IID/ICC resolution. This
//! implementation performs that split as a unitary DFT
//! across an 8-slot block of the split band (bin `k` is
//! centred `k/8` of a QMF-band width above the band's
//! lower edge, wrapping negative offsets into the upper
//! bins as usual for a DFT). That is exactly invertible
//! ([`PsHybridSynthesis`] reconstructs the QMF slots
//! bit-for-bit up to float rounding, one block of delay)
//! and energy-preserving, but it is *not* the normative
//! 13-tap hybrid prototype filterbank of ISO/IEC
//! 14496-3 §8.6: frequency selectivity and transient
//! behaviour differ, and the block form adds up to 7
//! slots of latency the normative form does not. The
//! split geometry (which bands, into how many) is
//! configurable so other PS-like layouts can be tested;
//! the default is the PS 64 -> 71 geometry.

use crate::aac_sbr::SbrQmfSample;
use crate::decoder::{DecodeError, DecodeResult};

/// QMF bands in one SBR/PS slot.
pub const PS_QMF_BANDS: usize = 64;
/// Hybrid bands in the default PS geometry (64 QMF with
/// band 0 split into 8).
pub const PS_HYBRID_BANDS: usize = 71;
/// Slots per hybrid block (the split factor of the
/// default geometry; other geometries use the largest
/// split factor as the block length).
pub const PS_HYBRID_BLOCK_SLOTS: usize = 8;

/// One hybrid band's samples for one block. Unsplit QMF
/// bands carry one sample per slot; a band split into
/// `f` sub-subbands carries `block_slots / f` samples
/// (one per sub-block DFT).
#[derive(Clone, Debug, PartialEq)]
pub struct PsHybridBand {
    /// Source QMF band (0..64).
    pub qmf_band: usize,
    /// Sub-subband index within the source band
    /// (0 for unsplit bands).
    pub sub_index: usize,
    pub samples: Vec<SbrQmfSample>,
}

/// One block of hybrid-band samples, in hybrid-band
/// order: split sub-subbands occupy the position of
/// their source QMF band.
#[derive(Clone, Debug, PartialEq)]
pub struct PsHybridFrame {
    pub bands: Vec<PsHybridBand>,
    /// QMF slots this frame represents.
    pub block_slots: usize,
}

impl PsHybridFrame {
    pub fn band_count(&self) -> usize {
        self.bands.len()
    }
    /// Total energy over all hybrid samples. With the
    /// unitary DFT split this equals the energy of the
    /// QMF slots the frame was analysed from (Parseval),
    /// up to float rounding.
    pub fn energy(&self) -> f64 {
        self.bands
            .iter()
            .flat_map(|b| b.samples.iter())
            .map(|s| f64::from(s.energy()))
            .sum()
    }
}

/// Split geometry: `(qmf_band, factor)` pairs. Factors
/// must be powers of two dividing the block length
/// (the largest factor), bands must be distinct and
/// in range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PsHybridGeometry {
    splits: Vec<(usize, usize)>,
    block_slots: usize,
    band_count: usize,
}

impl Default for PsHybridGeometry {
    fn default() -> Self {
        Self::ps_default()
    }
}

impl PsHybridGeometry {
    /// The PS geometry: QMF band 0 split into 8,
    /// 64 -> 71 hybrid bands, 8-slot blocks.
    pub fn ps_default() -> Self {
        Self {
            splits: vec![(0, 8)],
            block_slots: PS_HYBRID_BLOCK_SLOTS,
            band_count: PS_HYBRID_BANDS,
        }
    }

    pub fn new(splits: &[(usize, usize)]) -> DecodeResult<Self> {
        let mut seen = [false; PS_QMF_BANDS];
        let mut block_slots = 1usize;
        let mut band_count = PS_QMF_BANDS;
        for &(band, factor) in splits {
            if band >= PS_QMF_BANDS {
                return Err(DecodeError::Invalid(format!(
                    "PS hybrid split band {band} outside 0..{PS_QMF_BANDS}"
                )));
            }
            if seen[band] {
                return Err(DecodeError::Invalid(format!(
                    "PS hybrid split band {band} given twice"
                )));
            }
            seen[band] = true;
            if factor < 2 || !factor.is_power_of_two() || factor > 64 {
                return Err(DecodeError::Invalid(format!(
                    "PS hybrid split factor {factor} for band {band} \
                     is not a power of two in 2..=64"
                )));
            }
            block_slots = block_slots.max(factor);
            band_count += factor - 1;
        }
        Ok(Self {
            splits: splits.to_vec(),
            block_slots,
            band_count,
        })
    }

    pub fn block_slots(&self) -> usize {
        self.block_slots
    }
    pub fn band_count(&self) -> usize {
        self.band_count
    }
    pub fn split_factor(&self, qmf_band: usize) -> usize {
        self.splits
            .iter()
            .find(|(b, _)| *b == qmf_band)
            .map(|(_, f)| *f)
            .unwrap_or(1)
    }
}

fn dft(input: &[SbrQmfSample], inverse: bool) -> Vec<SbrQmfSample> {
    let n = input.len();
    let scale = 1.0 / (n as f64).sqrt();
    let sign = if inverse { 1.0 } else { -1.0 };
    (0..n)
        .map(|k| {
            let (mut re, mut im) = (0.0f64, 0.0f64);
            for (t, x) in input.iter().enumerate() {
                let phase = sign * 2.0 * std::f64::consts::PI * (k * t) as f64 / n as f64;
                let (c, s) = (phase.cos(), phase.sin());
                re += f64::from(x.re) * c - f64::from(x.im) * s;
                im += f64::from(x.re) * s + f64::from(x.im) * c;
            }
            SbrQmfSample {
                re: (re * scale) as f32,
                im: (im * scale) as f32,
            }
        })
        .collect()
}

/// Hybrid analysis: QMF slots in, hybrid frames out
/// (one frame per `block_slots` slots; partial blocks
/// are buffered, so the first frame appears after
/// `block_slots` slots).
#[derive(Clone, Debug)]
pub struct PsHybridAnalysis {
    geometry: PsHybridGeometry,
    pending: Vec<[SbrQmfSample; PS_QMF_BANDS]>,
}

impl Default for PsHybridAnalysis {
    fn default() -> Self {
        Self::new(PsHybridGeometry::ps_default())
    }
}

impl PsHybridAnalysis {
    pub fn new(geometry: PsHybridGeometry) -> Self {
        Self {
            geometry,
            pending: Vec::new(),
        }
    }
    pub fn geometry(&self) -> &PsHybridGeometry {
        &self.geometry
    }
    pub fn reset(&mut self) {
        self.pending.clear();
    }
    /// Slots buffered toward the next frame.
    pub fn pending_slots(&self) -> usize {
        self.pending.len()
    }

    pub fn process_slot(&mut self, slot: &[SbrQmfSample; PS_QMF_BANDS]) -> Option<PsHybridFrame> {
        self.pending.push(*slot);
        if self.pending.len() < self.geometry.block_slots {
            return None;
        }
        let block: Vec<[SbrQmfSample; PS_QMF_BANDS]> = std::mem::take(&mut self.pending);
        Some(self.analyse_block(&block))
    }

    fn analyse_block(&self, block: &[[SbrQmfSample; PS_QMF_BANDS]]) -> PsHybridFrame {
        let mut bands = Vec::with_capacity(self.geometry.band_count);
        for qmf_band in 0..PS_QMF_BANDS {
            let factor = self.geometry.split_factor(qmf_band);
            if factor == 1 {
                bands.push(PsHybridBand {
                    qmf_band,
                    sub_index: 0,
                    samples: block.iter().map(|slot| slot[qmf_band]).collect(),
                });
            } else {
                // Sub-block DFTs across time: each group
                // of `factor` consecutive slots yields one
                // sample per sub-subband.
                let mut subs: Vec<Vec<SbrQmfSample>> = vec![Vec::new(); factor];
                for chunk in block.chunks_exact(factor) {
                    let input: Vec<SbrQmfSample> =
                        chunk.iter().map(|slot| slot[qmf_band]).collect();
                    for (k, sample) in dft(&input, false).into_iter().enumerate() {
                        subs[k].push(sample);
                    }
                }
                for (sub_index, samples) in subs.into_iter().enumerate() {
                    bands.push(PsHybridBand {
                        qmf_band,
                        sub_index,
                        samples,
                    });
                }
            }
        }
        PsHybridFrame {
            bands,
            block_slots: block.len(),
        }
    }
}

/// Hybrid synthesis: hybrid frames back to QMF slots.
/// Exact inverse of [`PsHybridAnalysis`] for the same
/// geometry (up to float rounding).
#[derive(Clone, Debug)]
pub struct PsHybridSynthesis {
    geometry: PsHybridGeometry,
}

impl Default for PsHybridSynthesis {
    fn default() -> Self {
        Self::new(PsHybridGeometry::ps_default())
    }
}

impl PsHybridSynthesis {
    pub fn new(geometry: PsHybridGeometry) -> Self {
        Self { geometry }
    }
    pub fn geometry(&self) -> &PsHybridGeometry {
        &self.geometry
    }

    pub fn process_frame(
        &self,
        frame: &PsHybridFrame,
    ) -> DecodeResult<Vec<[SbrQmfSample; PS_QMF_BANDS]>> {
        if frame.block_slots != self.geometry.block_slots
            || frame.bands.len() != self.geometry.band_count
        {
            return Err(DecodeError::Invalid(format!(
                "PS hybrid frame has {} bands / {} slots, geometry \
                 expects {} bands / {} slots",
                frame.bands.len(),
                frame.block_slots,
                self.geometry.band_count,
                self.geometry.block_slots
            )));
        }
        let mut slots = vec![[SbrQmfSample::default(); PS_QMF_BANDS]; frame.block_slots];
        let mut index = 0usize;
        for qmf_band in 0..PS_QMF_BANDS {
            let factor = self.geometry.split_factor(qmf_band);
            if factor == 1 {
                let band = &frame.bands[index];
                index += 1;
                if band.qmf_band != qmf_band || band.samples.len() != frame.block_slots {
                    return Err(DecodeError::Invalid(format!(
                        "PS hybrid band for QMF {qmf_band} is malformed"
                    )));
                }
                for (slot, sample) in slots.iter_mut().zip(&band.samples) {
                    slot[qmf_band] = *sample;
                }
            } else {
                let subs = &frame.bands[index..index + factor];
                index += factor;
                let per_sub = frame.block_slots / factor;
                for (k, band) in subs.iter().enumerate() {
                    if band.qmf_band != qmf_band
                        || band.sub_index != k
                        || band.samples.len() != per_sub
                    {
                        return Err(DecodeError::Invalid(format!(
                            "PS hybrid sub-band {k} of QMF {qmf_band} \
                             is malformed"
                        )));
                    }
                }
                for chunk in 0..per_sub {
                    let bins: Vec<SbrQmfSample> = subs.iter().map(|b| b.samples[chunk]).collect();
                    for (t, sample) in dft(&bins, true).into_iter().enumerate() {
                        slots[chunk * factor + t][qmf_band] = sample;
                    }
                }
            }
        }
        Ok(slots)
    }
}

/// One first-order allpass section with an integer slot
/// delay: `H(z) = (z^-d - a) / (1 - a z^-d)`, magnitude
/// 1 at every frequency for real `a` with `|a| < 1`.
#[derive(Clone, Debug)]
struct PsAllpassSection {
    coeff: f32,
    x_hist: Vec<SbrQmfSample>,
    y_hist: Vec<SbrQmfSample>,
    pos: usize,
}

impl PsAllpassSection {
    fn new(coeff: f32, delay: usize) -> Self {
        Self {
            coeff,
            x_hist: vec![SbrQmfSample::default(); delay],
            y_hist: vec![SbrQmfSample::default(); delay],
            pos: 0,
        }
    }
    fn process(&mut self, x: SbrQmfSample) -> SbrQmfSample {
        let x_d = self.x_hist[self.pos];
        let y_d = self.y_hist[self.pos];
        let y = SbrQmfSample {
            re: x_d.re - self.coeff * x.re + self.coeff * y_d.re,
            im: x_d.im - self.coeff * x.im + self.coeff * y_d.im,
        };
        self.x_hist[self.pos] = x;
        self.y_hist[self.pos] = y;
        self.pos = (self.pos + 1) % self.x_hist.len();
        y
    }
    fn reset(&mut self) {
        self.x_hist.fill(SbrQmfSample::default());
        self.y_hist.fill(SbrQmfSample::default());
        self.pos = 0;
    }
}

/// PS allpass decorrelator: one chain of allpass
/// sections per hybrid band, producing the diffuse
/// (decorrelated) component PS mixing blends against
/// the direct signal to synthesize stereo width /
/// coherence (ICC). Lower bands get longer delays
/// (their slots span more time per cycle), higher
/// bands shorter ones.
///
/// Honest scope: coefficients/delays here are a
/// documented synthetic design in the shape of the
/// normative PS decorrelator (ISO/IEC 14496-3 §8.6,
/// three allpass sections per band with band-dependent
/// delays), not the normative table — the exact
/// fractional-delay allpass coefficients of the spec
/// are not reproduced, so decorrelation quality against
/// a reference HE-AAC v2 stream is unproven. What is
/// proven by tests: magnitude/energy preservation
/// (allpass property), low input/output correlation on
/// synthetic noise, and exact silence/reset behaviour.
/// State advances once per sample presented; in a
/// hybrid frame the split sub-subbands therefore
/// advance fewer steps per block than unsplit bands,
/// matching their lower sample rate.
#[derive(Clone, Debug)]
pub struct PsAllpassDecorrelator {
    bands: Vec<Vec<PsAllpassSection>>,
}

/// Default section coefficients (synthetic, see above).
pub const PS_DECORRELATOR_COEFFS: [f32; 3] = [0.72, -0.55, 0.40];

impl PsAllpassDecorrelator {
    /// Decorrelator for `band_count` hybrid bands
    /// (71 for the default PS geometry).
    pub fn new(band_count: usize) -> DecodeResult<Self> {
        Self::with_coeffs(band_count, &PS_DECORRELATOR_COEFFS)
    }

    pub fn with_coeffs(band_count: usize, coeffs: &[f32]) -> DecodeResult<Self> {
        if band_count == 0 || band_count > 256 {
            return Err(DecodeError::Invalid(format!(
                "PS decorrelator band count {band_count} outside 1..=256"
            )));
        }
        if coeffs.is_empty() || coeffs.len() > 8 {
            return Err(DecodeError::Invalid(format!(
                "PS decorrelator needs 1..=8 allpass sections, got {}",
                coeffs.len()
            )));
        }
        for &a in coeffs {
            if !a.is_finite() || a.abs() >= 1.0 {
                return Err(DecodeError::Invalid(format!(
                    "PS decorrelator allpass coefficient {a} is not                      finite with |a| < 1 (unstable)"
                )));
            }
        }
        let bands = (0..band_count)
            .map(|band| {
                let base = Self::base_delay(band);
                coeffs
                    .iter()
                    .enumerate()
                    .map(|(i, &a)| {
                        let delay = match i {
                            0 => base,
                            1 => base / 2 + 1,
                            _ => 3,
                        };
                        PsAllpassSection::new(a, delay)
                    })
                    .collect()
            })
            .collect();
        Ok(Self { bands })
    }

    /// Longest section delay (slots) for a hybrid band:
    /// low bands decorrelate over longer spans.
    pub fn base_delay(band: usize) -> usize {
        match band {
            0..=8 => 14,
            9..=20 => 10,
            21..=40 => 7,
            _ => 4,
        }
    }

    pub fn band_count(&self) -> usize {
        self.bands.len()
    }

    pub fn reset(&mut self) {
        for band in &mut self.bands {
            for section in band {
                section.reset();
            }
        }
    }

    /// Decorrelate one sample of one band.
    pub fn process_band(
        &mut self,
        band: usize,
        sample: SbrQmfSample,
    ) -> DecodeResult<SbrQmfSample> {
        let band_count = self.bands.len();
        let sections = self.bands.get_mut(band).ok_or_else(|| {
            DecodeError::Invalid(format!(
                "PS decorrelator band {band} outside 0..{band_count}"
            ))
        })?;
        let mut out = sample;
        for section in sections {
            out = section.process(out);
        }
        Ok(out)
    }

    /// Decorrelate one sample per band (length must
    /// match the band count exactly).
    pub fn process_slice(&mut self, input: &[SbrQmfSample]) -> DecodeResult<Vec<SbrQmfSample>> {
        if input.len() != self.bands.len() {
            return Err(DecodeError::Invalid(format!(
                "PS decorrelator slice has {} samples for {} bands",
                input.len(),
                self.bands.len()
            )));
        }
        input
            .iter()
            .enumerate()
            .map(|(band, &sample)| self.process_band(band, sample))
            .collect()
    }

    /// Decorrelate a whole hybrid frame, band by band,
    /// preserving its geometry and sample counts.
    pub fn process_frame(&mut self, frame: &PsHybridFrame) -> DecodeResult<PsHybridFrame> {
        if frame.bands.len() != self.bands.len() {
            return Err(DecodeError::Invalid(format!(
                "PS decorrelator frame has {} bands, decorrelator                  has {}",
                frame.bands.len(),
                self.bands.len()
            )));
        }
        let mut bands = Vec::with_capacity(frame.bands.len());
        for (index, band) in frame.bands.iter().enumerate() {
            let mut samples = Vec::with_capacity(band.samples.len());
            for &sample in &band.samples {
                samples.push(self.process_band(index, sample)?);
            }
            bands.push(PsHybridBand {
                qmf_band: band.qmf_band,
                sub_index: band.sub_index,
                samples,
            });
        }
        Ok(PsHybridFrame {
            bands,
            block_slots: frame.block_slots,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slot(seed: u32) -> [SbrQmfSample; PS_QMF_BANDS] {
        // Deterministic pseudo-random slot (LCG).
        let mut state = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
        let mut out = [SbrQmfSample::default(); PS_QMF_BANDS];
        for sample in &mut out {
            let mut next = || {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((state >> 9) as f32 / (1 << 23) as f32) - 1.0
            };
            *sample = SbrQmfSample {
                re: next(),
                im: next(),
            };
        }
        out
    }

    #[test]
    fn hybrid_default_geometry_is_71_bands_and_round_trips() {
        let geometry = PsHybridGeometry::ps_default();
        assert_eq!(geometry.band_count(), 71);
        assert_eq!(geometry.block_slots(), 8);
        assert_eq!(geometry.split_factor(0), 8);
        assert_eq!(geometry.split_factor(1), 1);

        let mut analysis = PsHybridAnalysis::default();
        let slots: Vec<_> = (0..16).map(slot).collect();
        let mut frames = Vec::new();
        for (i, s) in slots.iter().enumerate() {
            let frame = analysis.process_slot(s);
            if i % 8 == 7 {
                frames.push(frame.expect("frame every 8 slots"));
            } else {
                assert!(frame.is_none(), "slot {i} buffered");
            }
        }
        assert_eq!(frames.len(), 2);
        let frame = &frames[0];
        assert_eq!(frame.band_count(), 71);
        // Split band: 8 sub-subbands, 1 sample each;
        // unsplit bands carry all 8 slots.
        for k in 0..8 {
            assert_eq!(frame.bands[k].qmf_band, 0);
            assert_eq!(frame.bands[k].sub_index, k);
            assert_eq!(frame.bands[k].samples.len(), 1);
        }
        assert_eq!(frame.bands[8].qmf_band, 1);
        assert_eq!(frame.bands[8].samples.len(), 8);
        assert_eq!(frame.bands[70].qmf_band, 63);

        // Parseval: hybrid energy equals QMF energy.
        let qmf_energy: f64 = slots[..8]
            .iter()
            .flat_map(|s| s.iter())
            .map(|s| f64::from(s.energy()))
            .sum();
        assert!(
            (frame.energy() - qmf_energy).abs() < 1e-3 * qmf_energy,
            "hybrid {} vs qmf {qmf_energy}",
            frame.energy()
        );

        // Exact reconstruction.
        let synthesis = PsHybridSynthesis::default();
        for (f, frame) in frames.iter().enumerate() {
            let back = synthesis.process_frame(frame).unwrap();
            assert_eq!(back.len(), 8);
            for t in 0..8 {
                for band in 0..PS_QMF_BANDS {
                    let want = slots[f * 8 + t][band];
                    let got = back[t][band];
                    assert!(
                        (got.re - want.re).abs() < 1e-5 && (got.im - want.im).abs() < 1e-5,
                        "frame {f} slot {t} band {band}: {got:?} vs {want:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn hybrid_split_band_tone_lands_in_expected_subband() {
        // Band 0 rotating by 2*pi*3/8 per slot is DFT bin
        // 3 of the 8-point split: all its energy must land
        // in sub-subband 3, none in the others.
        let mut analysis = PsHybridAnalysis::default();
        let mut frame = None;
        for t in 0..8 {
            let mut s = [SbrQmfSample::default(); PS_QMF_BANDS];
            let phase = 2.0 * std::f64::consts::PI * 3.0 * t as f64 / 8.0;
            s[0] = SbrQmfSample {
                re: phase.cos() as f32,
                im: phase.sin() as f32,
            };
            frame = analysis.process_slot(&s).or(frame);
        }
        let frame = frame.unwrap();
        for k in 0..8 {
            let e = frame.bands[k].samples[0].energy();
            if k == 3 {
                assert!((e - 8.0).abs() < 1e-4, "bin 3 energy {e}");
            } else {
                assert!(e < 1e-10, "bin {k} leaked energy {e}");
            }
        }
        // Silence in, silence out; reset drops a partial
        // block.
        let mut analysis = PsHybridAnalysis::default();
        for _ in 0..7 {
            assert!(analysis
                .process_slot(&[SbrQmfSample::default(); PS_QMF_BANDS])
                .is_none());
        }
        assert_eq!(analysis.pending_slots(), 7);
        analysis.reset();
        assert_eq!(analysis.pending_slots(), 0);
        let mut frame = None;
        for _ in 0..8 {
            frame = analysis
                .process_slot(&[SbrQmfSample::default(); PS_QMF_BANDS])
                .or(frame);
        }
        assert_eq!(frame.unwrap().energy(), 0.0);
    }

    #[test]
    fn hybrid_custom_geometry_and_rejections() {
        // Two split bands: 64 - 2 + 4 + 2 = 68 bands,
        // block = largest factor = 4 slots.
        let geometry = PsHybridGeometry::new(&[(0, 4), (1, 2)]).unwrap();
        assert_eq!(geometry.band_count(), 68);
        assert_eq!(geometry.block_slots(), 4);
        let mut analysis = PsHybridAnalysis::new(geometry.clone());
        let slots: Vec<_> = (0..4).map(|i| slot(100 + i)).collect();
        let mut frame = None;
        for s in &slots {
            frame = analysis.process_slot(s).or(frame);
        }
        let frame = frame.unwrap();
        assert_eq!(frame.bands[0].samples.len(), 1);
        assert_eq!(frame.bands[4].qmf_band, 1);
        assert_eq!(frame.bands[4].samples.len(), 2);
        let back = PsHybridSynthesis::new(geometry)
            .process_frame(&frame)
            .unwrap();
        for t in 0..4 {
            for band in 0..PS_QMF_BANDS {
                assert!((back[t][band].re - slots[t][band].re).abs() < 1e-5);
                assert!((back[t][band].im - slots[t][band].im).abs() < 1e-5);
            }
        }
        // Bad geometries and mismatched frames are named
        // errors, never panics or silent truncation.
        for bad in [
            &[(64, 8)][..],
            &[(0, 8), (0, 4)][..],
            &[(0, 3)][..],
            &[(0, 1)][..],
            &[(0, 128)][..],
        ] {
            assert!(PsHybridGeometry::new(bad).is_err(), "{bad:?}");
        }
        let synthesis = PsHybridSynthesis::default();
        assert!(synthesis.process_frame(&frame).is_err());
        let mut broken = PsHybridFrame {
            bands: vec![
                PsHybridBand {
                    qmf_band: 0,
                    sub_index: 0,
                    samples: vec![SbrQmfSample::default()],
                };
                71
            ],
            block_slots: 8,
        };
        assert!(synthesis.process_frame(&broken).is_err());
        broken.bands.truncate(70);
        assert!(synthesis.process_frame(&broken).is_err());
    }

    #[test]
    fn decorrelator_preserves_magnitude_and_decorrelates_noise() {
        // Rotating phasor (steady tone in one band):
        // allpass magnitude is 1, so after warm-up the
        // output amplitude equals the input amplitude.
        let mut decorr = PsAllpassDecorrelator::new(PS_HYBRID_BANDS).unwrap();
        assert_eq!(decorr.band_count(), 71);
        let mut last_amp = 0.0f32;
        for t in 0..400 {
            let phase = 0.7 * t as f64;
            let x = SbrQmfSample {
                re: (0.8 * phase.cos()) as f32,
                im: (0.8 * phase.sin()) as f32,
            };
            let y = decorr.process_band(30, x).unwrap();
            last_amp = y.energy().sqrt();
        }
        assert!((last_amp - 0.8).abs() < 0.01, "tone amp {last_amp}");

        // Synthetic white noise in a low and a high band:
        // output energy tracks input energy (allpass)
        // while lag-0 correlation collapses.
        for band in [2usize, 60] {
            let mut decorr = PsAllpassDecorrelator::new(PS_HYBRID_BANDS).unwrap();
            // Splitmix64 noise: an LCG's lag autocorrelation
            // would masquerade as decorrelator correlation.
            let mut state = 0x1234_5678_9abc_def0u64 ^ band as u64;
            let mut next = || {
                state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
                let mut z = state;
                z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
                z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
                z ^= z >> 31;
                ((z >> 40) as f32 / (1 << 23) as f32) - 1.0
            };
            let (mut e_in, mut e_out, mut cross) = (0.0f64, 0.0f64, 0.0f64);
            for t in 0..4000 {
                let x = SbrQmfSample {
                    re: next(),
                    im: next(),
                };
                let y = decorr.process_band(band, x).unwrap();
                if t >= 500 {
                    e_in += f64::from(x.energy());
                    e_out += f64::from(y.energy());
                    cross += f64::from(x.re * y.re + x.im * y.im);
                }
            }
            let ratio = e_out / e_in;
            assert!(
                (0.9..1.1).contains(&ratio),
                "band {band} energy ratio {ratio}"
            );
            let corr = cross / (e_in * e_out).sqrt();
            assert!(corr.abs() < 0.35, "band {band} correlation {corr}");
        }
    }

    #[test]
    fn decorrelator_frame_slice_reset_and_rejections() {
        // Frame path preserves geometry; silence stays
        // silence; reset restores the initial response.
        let mut analysis = PsHybridAnalysis::default();
        let mut frame = None;
        for i in 0..8 {
            frame = analysis.process_slot(&slot(i)).or(frame);
        }
        let frame = frame.unwrap();
        let mut decorr = PsAllpassDecorrelator::new(PS_HYBRID_BANDS).unwrap();
        let out = decorr.process_frame(&frame).unwrap();
        assert_eq!(out.band_count(), 71);
        assert_eq!(out.block_slots, 8);
        for (a, b) in frame.bands.iter().zip(&out.bands) {
            assert_eq!(a.qmf_band, b.qmf_band);
            assert_eq!(a.samples.len(), b.samples.len());
            assert!(b
                .samples
                .iter()
                .all(|s| s.re.is_finite() && s.im.is_finite()));
        }
        let silent = PsHybridFrame {
            bands: frame
                .bands
                .iter()
                .map(|b| PsHybridBand {
                    qmf_band: b.qmf_band,
                    sub_index: b.sub_index,
                    samples: vec![SbrQmfSample::default(); b.samples.len()],
                })
                .collect(),
            block_slots: 8,
        };
        let mut decorr = PsAllpassDecorrelator::new(PS_HYBRID_BANDS).unwrap();
        assert_eq!(decorr.process_frame(&silent).unwrap().energy(), 0.0);

        let impulse = SbrQmfSample { re: 1.0, im: 0.0 };
        let first = decorr.process_band(0, impulse).unwrap();
        decorr.reset();
        assert_eq!(decorr.process_band(0, impulse).unwrap(), first);
        // Immediate response is the product of section
        // feed-forward terms: (-0.72)(0.55)(-0.40).
        assert!((first.re - 0.1584).abs() < 1e-6, "{first:?}");
        assert_eq!(first.im, 0.0);

        // Slice path and named rejections.
        let mut decorr = PsAllpassDecorrelator::new(4).unwrap();
        assert_eq!(
            decorr
                .process_slice(&[SbrQmfSample::default(); 4])
                .unwrap()
                .len(),
            4
        );
        assert!(decorr.process_slice(&[SbrQmfSample::default(); 3]).is_err());
        assert!(decorr.process_band(4, impulse).is_err());
        assert!(PsAllpassDecorrelator::new(0).is_err());
        assert!(PsAllpassDecorrelator::new(257).is_err());
        assert!(PsAllpassDecorrelator::with_coeffs(71, &[]).is_err());
        assert!(PsAllpassDecorrelator::with_coeffs(71, &[1.0]).is_err());
        assert!(PsAllpassDecorrelator::with_coeffs(71, &[f32::NAN]).is_err());
        assert_eq!(PsAllpassDecorrelator::base_delay(0), 14);
        assert_eq!(PsAllpassDecorrelator::base_delay(70), 4);
    }
}
