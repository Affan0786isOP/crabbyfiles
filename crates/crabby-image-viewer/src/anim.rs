//! Animated image playback model: one format-neutral animation
//! (composited frames + per-frame delays + loop count) over the
//! render crate's GIF and WebP animation decoders, plus a pure
//! playback state machine the chrome drives with elapsed time.
//!
//! Before this module the viewer special-cased GIF in `main.rs`
//! and animated WebP files silently showed only their first
//! frame (the still `decode_image` path), even though
//! `render::webp::decode_webp_animation` already composited
//! every frame. Loop counts were also ignored: every GIF looped
//! forever regardless of its NETSCAPE2.0 count.
//!
//! Loop semantics, normalised across formats:
//! - `loop_count: None` loops forever (GIF NETSCAPE2.0 count 0,
//!   WebP ANIM count 0).
//! - `Some(1)` plays once. That includes a GIF with no looping
//!   extension at all, which per spec plays once (browsers do
//!   the same); the old viewer looped those forever.
//! - `Some(n)` plays `n` times in total, then holds the last
//!   frame (`Player::finished`).
//!
//! Honest limits: frames are fully composited in memory by the
//! render decoders (no streaming), APNG is not decoded anywhere
//! in the suite yet so animated PNGs show their default image,
//! and frame delays below 20 ms are clamped to 20 ms (the
//! viewer's long-standing floor; browsers clamp tiny GIF delays
//! harder, to 100 ms).

use render::gif::decode_gif_animation;
use render::webp::decode_webp_animation;
use render::Image;

/// Minimum displayed frame duration, milliseconds.
pub const MIN_FRAME_MS: u32 = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnimKind {
    Gif,
    WebP,
}

impl AnimKind {
    pub fn label(self) -> &'static str {
        match self {
            AnimKind::Gif => "GIF",
            AnimKind::WebP => "WebP",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AnimFrame {
    pub image: Image,
    /// Authored display duration in milliseconds.
    pub delay_ms: u32,
}

impl AnimFrame {
    /// Duration actually shown (see module docs for the floor).
    pub fn effective_delay_ms(&self) -> u32 {
        self.delay_ms.max(MIN_FRAME_MS)
    }
}

#[derive(Debug, Clone)]
pub struct Animation {
    pub kind: AnimKind,
    pub width: u32,
    pub height: u32,
    pub frames: Vec<AnimFrame>,
    /// `None` loops forever; `Some(n)` plays `n` times total.
    pub loop_count: Option<u32>,
}

impl Animation {
    /// One full pass duration using effective (clamped) delays.
    pub fn pass_duration_ms(&self) -> u64 {
        self.frames
            .iter()
            .map(|f| f.effective_delay_ms() as u64)
            .sum()
    }

    pub fn loop_label(&self) -> String {
        match self.loop_count {
            None => "loops forever".into(),
            Some(1) => "plays once".into(),
            Some(n) => format!("loops {n}\u{d7}"),
        }
    }

    /// Info-panel / chip summary, e.g. "WebP \u{b7} 12 frames \u{b7} 1.2 s \u{b7} loops forever".
    pub fn summary(&self) -> String {
        format!(
            "{} \u{b7} {} frames \u{b7} {:.1} s \u{b7} {}",
            self.kind.label(),
            self.frames.len(),
            self.pass_duration_ms() as f64 / 1000.0,
            self.loop_label()
        )
    }
}

/// Decode `data` as an animation when it is a multi-frame GIF or
/// WebP. Returns `None` for still images and for anything the
/// animation decoders reject, so the caller falls through to the
/// still path, which surfaces the real decode error.
pub fn decode_animation(data: &[u8]) -> Option<Animation> {
    if data.starts_with(b"GIF8") {
        let gif = decode_gif_animation(data).ok()?;
        if gif.frames.len() < 2 {
            return None;
        }
        return Some(Animation {
            kind: AnimKind::Gif,
            width: gif.width,
            height: gif.height,
            frames: gif
                .frames
                .into_iter()
                .map(|f| AnimFrame {
                    image: f.image,
                    delay_ms: f.delay_ms,
                })
                .collect(),
            // No NETSCAPE2.0 extension: play once. Count 0: forever.
            loop_count: match gif.loop_count {
                None => Some(1),
                Some(0) => None,
                Some(n) => Some(n as u32),
            },
        });
    }
    if data.len() >= 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        let webp = decode_webp_animation(data).ok()?;
        if webp.frames.len() < 2 {
            return None;
        }
        return Some(Animation {
            kind: AnimKind::WebP,
            width: webp.width,
            height: webp.height,
            frames: webp
                .frames
                .into_iter()
                .map(|f| AnimFrame {
                    image: f.image,
                    delay_ms: f.delay_ms,
                })
                .collect(),
            loop_count: webp.loop_count,
        });
    }
    None
}

/// Playback state machine. The chrome feeds elapsed wall time;
/// all frame/loop arithmetic lives here so it is unit-testable
/// without a window or a clock.
#[derive(Debug, Clone)]
pub struct Player {
    pub anim: Animation,
    /// Index of the frame currently shown.
    pub frame: usize,
    /// Completed full passes.
    pub passes_done: u32,
    pub playing: bool,
    /// True once a finite loop count is exhausted; the last
    /// frame stays up until `restart`.
    pub finished: bool,
    /// Milliseconds already spent on the current frame.
    carry_ms: u64,
}

impl Player {
    pub fn new(anim: Animation) -> Self {
        Self {
            anim,
            frame: 0,
            passes_done: 0,
            playing: true,
            finished: false,
            carry_ms: 0,
        }
    }

    pub fn current_image(&self) -> &Image {
        &self.anim.frames[self.frame].image
    }

    pub fn toggle_play(&mut self) {
        if self.finished {
            self.restart();
        } else {
            self.playing = !self.playing;
        }
    }

    pub fn restart(&mut self) {
        self.frame = 0;
        self.passes_done = 0;
        self.carry_ms = 0;
        self.finished = false;
        self.playing = true;
    }

    /// Advance by `elapsed_ms`. Returns true when the shown frame
    /// changed (or playback finished), so the chrome redraws.
    /// Large elapsed values skip whole passes arithmetically
    /// instead of iterating frame by frame.
    pub fn advance(&mut self, elapsed_ms: u64) -> bool {
        if !self.playing || self.finished || self.anim.frames.len() < 2 {
            return false;
        }
        let before = (self.frame, self.finished, self.passes_done);
        let pass_ms = self.anim.pass_duration_ms().max(1);
        let mut budget = self.carry_ms + elapsed_ms;
        // Skip whole passes when looping forever or when enough
        // passes remain; never skip past a finite end.
        if budget >= pass_ms {
            let whole = budget / pass_ms;
            let skip = match self.anim.loop_count {
                None => whole,
                Some(total) => {
                    let remaining = total.saturating_sub(self.passes_done) as u64;
                    // Keep the final pass to walk frame by frame so
                    // we land on (and hold) the last frame.
                    whole.min(remaining.saturating_sub(1))
                }
            };
            if skip > 0 {
                self.passes_done = self.passes_done.saturating_add(skip as u32);
                budget -= skip * pass_ms;
            }
        }
        loop {
            let delay = self.anim.frames[self.frame].effective_delay_ms() as u64;
            if budget < delay {
                break;
            }
            budget -= delay;
            if self.frame + 1 < self.anim.frames.len() {
                self.frame += 1;
            } else {
                // End of a pass.
                self.passes_done += 1;
                if let Some(total) = self.anim.loop_count {
                    if self.passes_done >= total {
                        self.finished = true;
                        self.playing = false;
                        budget = 0;
                        break;
                    }
                }
                self.frame = 0;
            }
        }
        self.carry_ms = budget;
        (self.frame, self.finished, self.passes_done) != before
    }

    /// Chip text, e.g. "WebP animation \u{b7} frame 2/12 \u{b7} loops forever \u{b7} P to pause".
    pub fn chip_label(&self) -> String {
        let state = if self.finished {
            " \u{b7} finished \u{b7} P to replay"
        } else if self.playing {
            " \u{b7} P to pause"
        } else {
            " \u{b7} paused \u{b7} P to play"
        };
        format!(
            "{} animation \u{b7} frame {}/{} \u{b7} {}{}",
            self.anim.kind.label(),
            self.frame + 1,
            self.anim.frames.len(),
            self.anim.loop_label(),
            state
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unhex(s: &str) -> Vec<u8> {
        (0..s.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
            .collect()
    }

    // Same animated fixtures the render crate tests against
    // (webp_fixture_anim.hex / gif_fixture_anim3.hex there):
    // 64x48 WebP, 3 frames, loop forever; 12x10 GIF, 3 frames,
    // delays totalling 350 ms, NETSCAPE loop count 3.
    const WEBP_ANIM: &str = "524946462c02000057454250565038580a000000020000003f00002f0000414e494d06000000000000000000414e4d46060100000000000000003f00002f00006400000256503820ee000000f008009d012a400030003e6d309447242322212aa800800d89401947420fc03f2035c2c403f8061007f6bfecdbe81c001e53bec53fb45fa93ece44c801f9fc025b86c2c0f3e00e9eb2615b42d437040000fef90ad5d169c9a3909308df712fa9ffd2b1f1affe0d528c73e38244dd38826255dab7c0fe79bd51ff2e14d5de5eb8bf63963eede411c4306540cc78b3d4f39fdb7139f9beef0868f8f4be66bc223e3565325bf44cfd88eb49b1372dbfbce7bd7b9ba3ebcfad2fb8aa309dab7c5aa0318ca0aa4847f24bf9e6477ade004e968d47de738448ba4f7f882f48209a21fd185e9b5d8478c22f369140000000414e4d4668000000020000050000230000130000c80000005650382050000000f403009d012a240014003e6d2c91458300800000d894018d5500fc40fc00e402e0000497c970960000fef5b87fffb2b0223c93007f41eb02af218d5f0518b0e79d08a5ee0b5041e220654976f7800000414e4d46820000000a00000500002200001300002c010000565038206a0000001405009d012a230014003e6d2e934582aac00000d896200ce67b17907e12fe006f80fc007600648000ef2fe782faf2694000fef90f9d52769daa54efffd94cd3dbd24ee0d0cee2f06593b837ff9ea517f28ec1404caf87a45bb792f00fc555356bf84dc631f06c000000";
    const GIF_ANIM: &str = "4749463839610c000a00810000ff000014141400000000000021ff0b4e45545343415045322e30030103000021f904040a0000002c000000000c000a0000081e0003081c48b0a0c18200122a34a87021c2860018423c48b1a2c58b0703020021f9040d140002002c02000200080006008100ff0014141400000000000008190003081c2840c0408206030058c850204386051f2e8c2831200021f90405050002002c0400040008000600810000ff14141400000000000008190003081c2840c0408206030058c850204386051f2e8c283120003b";

    fn synthetic(loop_count: Option<u32>, delays: &[u32]) -> Animation {
        Animation {
            kind: AnimKind::WebP,
            width: 2,
            height: 2,
            frames: delays
                .iter()
                .enumerate()
                .map(|(i, &d)| AnimFrame {
                    image: Image::new(2, 2, vec![0xff00_0000 | i as u32; 4]),
                    delay_ms: d,
                })
                .collect(),
            loop_count,
        }
    }

    #[test]
    fn animated_webp_decodes_all_frames() {
        let anim = decode_animation(&unhex(WEBP_ANIM)).expect("animated webp");
        assert_eq!(anim.kind, AnimKind::WebP);
        assert_eq!((anim.width, anim.height), (64, 48));
        assert_eq!(anim.frames.len(), 3);
        assert_eq!(anim.loop_count, None, "ANIM count 0 loops forever");
        assert!(anim.summary().contains("loops forever"));
    }

    #[test]
    fn animated_gif_keeps_netscape_loop_count() {
        let anim = decode_animation(&unhex(GIF_ANIM)).expect("animated gif");
        assert_eq!(anim.kind, AnimKind::Gif);
        assert_eq!(anim.frames.len(), 3);
        assert_eq!(anim.loop_count, Some(3));
        assert_eq!(anim.pass_duration_ms(), 350);
    }

    #[test]
    fn still_and_garbage_inputs_are_not_animations() {
        assert!(decode_animation(b"not an image").is_none());
        assert!(decode_animation(&[]).is_none());
        // Truncated animated WebP falls through to the still path.
        let data = unhex(WEBP_ANIM);
        assert!(decode_animation(&data[..data.len() / 2]).is_none());
    }

    #[test]
    fn player_advances_and_wraps_forever() {
        let mut p = Player::new(synthetic(None, &[100, 100, 100]));
        assert!(!p.advance(50));
        assert_eq!(p.frame, 0);
        assert!(p.advance(60));
        assert_eq!(p.frame, 1);
        assert!(p.advance(200));
        assert_eq!(p.frame, 0, "wrapped to first frame");
        assert!(!p.finished);
        // Huge elapsed skips passes arithmetically, still lands right.
        assert!(p.advance(300 * 1000 + 100));
        assert_eq!(p.frame, 1);
    }

    #[test]
    fn player_honours_finite_loop_count_and_holds_last_frame() {
        let mut p = Player::new(synthetic(Some(2), &[100, 100]));
        assert!(p.advance(200)); // pass 1 done, back to frame 0
        assert_eq!((p.frame, p.passes_done, p.finished), (0, 1, false));
        assert!(p.advance(100));
        assert_eq!(p.frame, 1);
        assert!(p.advance(100)); // final pass ends on last frame
        assert!(p.finished);
        assert_eq!(p.frame, 1, "holds last frame");
        assert!(!p.advance(10_000), "finished player does not move");
        p.toggle_play(); // replay
        assert_eq!((p.frame, p.finished, p.playing), (0, false, true));
    }

    #[test]
    fn player_plays_once_and_pauses() {
        let mut p = Player::new(synthetic(Some(1), &[50, 50, 50]));
        p.toggle_play();
        assert!(!p.advance(500), "paused");
        p.toggle_play();
        assert!(p.advance(500));
        assert!(p.finished);
        assert_eq!(p.frame, 2);
        assert!(p.chip_label().contains("finished"));
    }

    #[test]
    fn tiny_delays_are_clamped_to_the_floor() {
        let anim = synthetic(None, &[0, 1, 10]);
        assert_eq!(anim.pass_duration_ms(), 3 * MIN_FRAME_MS as u64);
    }
}
