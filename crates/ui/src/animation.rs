//! Animation primitives: easing, tweens, springs. Tick-based, host-driven.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Easing {
    Linear,
    EaseIn,
    EaseOut,
    EaseInOut,
    EaseOutCubic,
    EaseOutBack,
}

impl Easing {
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Easing::Linear => t,
            Easing::EaseIn => t * t,
            Easing::EaseOut => 1.0 - (1.0 - t) * (1.0 - t),
            Easing::EaseInOut => {
                if t < 0.5 {
                    2.0 * t * t
                } else {
                    1.0 - (-2.0 * t + 2.0).powi(2) / 2.0
                }
            }
            Easing::EaseOutCubic => 1.0 - (1.0 - t).powi(3),
            Easing::EaseOutBack => {
                let c = 1.70158f32;
                1.0 + (c + 1.0) * (t - 1.0).powi(3) + c * (t - 1.0).powi(2)
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Tween {
    pub from: f32,
    pub to: f32,
    pub duration: f32, // seconds
    pub elapsed: f32,
    pub easing: Easing,
}

impl Tween {
    pub fn new(from: f32, to: f32, duration: f32, easing: Easing) -> Self {
        Self {
            from,
            to,
            duration: duration.max(0.0),
            elapsed: 0.0,
            easing,
        }
    }
    pub fn value(&self) -> f32 {
        if self.duration <= 0.0 {
            return self.to;
        }
        let t = (self.elapsed / self.duration).clamp(0.0, 1.0);
        self.from + (self.to - self.from) * self.easing.apply(t)
    }
    pub fn done(&self) -> bool {
        self.elapsed >= self.duration
    }
    /// Advance by dt seconds; returns current value.
    pub fn tick(&mut self, dt: f32) -> f32 {
        self.elapsed = (self.elapsed + dt.max(0.0)).min(self.duration.max(0.0));
        if self.duration <= 0.0 {
            self.elapsed = 0.0;
        }
        self.value()
    }
    pub fn retarget(&mut self, to: f32) {
        self.from = self.value();
        self.to = to;
        self.elapsed = 0.0;
    }
}

/// Damped spring toward a target (semi-implicit Euler, substepped).
#[derive(Clone, Copy, Debug)]
pub struct Spring {
    pub value: f32,
    pub velocity: f32,
    pub target: f32,
    pub stiffness: f32,
    pub damping: f32,
}

impl Spring {
    pub fn new(value: f32, target: f32) -> Self {
        Self {
            value,
            velocity: 0.0,
            target,
            stiffness: 170.0,
            damping: 26.0,
        }
    }
    pub fn with_params(mut self, stiffness: f32, damping: f32) -> Self {
        self.stiffness = stiffness;
        self.damping = damping;
        self
    }
    pub fn settled(&self) -> bool {
        (self.value - self.target).abs() < 0.001 && self.velocity.abs() < 0.001
    }
    pub fn tick(&mut self, dt: f32) -> f32 {
        let mut remaining = dt.clamp(0.0, 0.1);
        while remaining > 0.0 {
            let h = remaining.min(1.0 / 240.0);
            let accel = -self.stiffness * (self.value - self.target) - self.damping * self.velocity;
            self.velocity += accel * h;
            self.value += self.velocity * h;
            remaining -= h;
        }
        if self.settled() {
            self.value = self.target;
            self.velocity = 0.0;
        }
        self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn easing_endpoints_and_monotonic() {
        for e in [
            Easing::Linear,
            Easing::EaseIn,
            Easing::EaseOut,
            Easing::EaseInOut,
            Easing::EaseOutCubic,
        ] {
            assert!((e.apply(0.0)).abs() < 1e-6);
            assert!((e.apply(1.0) - 1.0).abs() < 1e-6);
            assert!(e.apply(0.25) < e.apply(0.75));
        }
        assert!(Easing::EaseOutBack.apply(0.8) > 1.0); // overshoot
    }

    #[test]
    fn tween_ticks_and_retargets() {
        let mut t = Tween::new(0.0, 100.0, 1.0, Easing::Linear);
        assert_eq!(t.tick(0.5), 50.0);
        assert!(!t.done());
        assert_eq!(t.tick(0.6), 100.0);
        assert!(t.done());
        t.retarget(0.0);
        assert_eq!(t.tick(0.25), 75.0);
        let mut instant = Tween::new(1.0, 2.0, 0.0, Easing::Linear);
        assert_eq!(instant.tick(0.016), 2.0);
    }

    #[test]
    fn spring_settles_on_target() {
        let mut s = Spring::new(0.0, 100.0);
        for _ in 0..600 {
            s.tick(1.0 / 60.0);
            if s.settled() {
                break;
            }
        }
        assert!(s.settled());
        assert_eq!(s.value, 100.0);
        s.target = 0.0;
        for _ in 0..600 {
            s.tick(1.0 / 60.0);
            if s.settled() {
                break;
            }
        }
        assert_eq!(s.value, 0.0);
    }
}
