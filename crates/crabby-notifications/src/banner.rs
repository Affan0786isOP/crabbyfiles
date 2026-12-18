//! Banner queue policy: which notifications interrupt, in
//! what order, and for how long.
//!
//! The center decided delivery (banner vs silent vs
//! suppressed) but nothing owned the visible banner stack:
//! a burst from one app could flood the screen, identical
//! repeats stacked instead of coalescing, and there was no
//! promotion rule when a banner expired. This module is that
//! policy, pure and clock-injected:
//!
//! - At most `max_visible` banners; the rest queue by urgency
//!   then arrival. Critical preempts the lowest visible
//!   non-critical banner (which returns to the queue).
//! - Same app + same title coalesces into one banner with a
//!   count, refreshing its expiry (chatty apps cannot flood).
//! - Per-app rate limit: more than `rate_limit` new banners
//!   from one app inside `rate_window_secs` queue silently
//!   behind a cooldown (critical exempt).
//! - Banners expire after `ttl_secs` by urgency; expiry
//!   promotes the next queued banner.
//!
//! Honest limit: this decides and orders; drawing banners is
//! the shell's job, and DND/focus suppression stays in
//! `Center` (feed only `Delivery::Banner` items here).

use crate::model::{Notification, Urgency};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BannerPolicy {
    pub max_visible: usize,
    pub ttl_low_secs: i64,
    pub ttl_normal_secs: i64,
    /// Critical banners do not auto-expire (0 = never).
    pub ttl_critical_secs: i64,
    pub rate_limit: usize,
    pub rate_window_secs: i64,
}

impl Default for BannerPolicy {
    fn default() -> Self {
        BannerPolicy {
            max_visible: 3,
            ttl_low_secs: 4,
            ttl_normal_secs: 8,
            ttl_critical_secs: 0,
            rate_limit: 5,
            rate_window_secs: 60,
        }
    }
}

impl BannerPolicy {
    pub fn ttl(&self, urgency: Urgency) -> i64 {
        match urgency {
            Urgency::Low => self.ttl_low_secs,
            Urgency::Normal => self.ttl_normal_secs,
            Urgency::Critical => self.ttl_critical_secs,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Banner {
    pub notification_id: u64,
    pub app_id: String,
    pub title: String,
    pub urgency: Urgency,
    /// Coalesced repeats folded into this banner (>= 1).
    pub count: u32,
    pub shown_at: i64,
    /// None = never auto-expires.
    pub expires_at: Option<i64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BannerOutcome {
    /// Visible now.
    Shown,
    /// Folded into an existing visible/queued banner.
    Coalesced,
    /// Waiting for a slot.
    Queued,
    /// Held by the per-app rate limit cooldown.
    RateLimited,
}

#[derive(Clone, Debug)]
struct Queued {
    banner: Banner,
    ready_at: i64,
}

#[derive(Clone, Debug)]
pub struct BannerQueue {
    policy: BannerPolicy,
    visible: Vec<Banner>,
    queue: Vec<Queued>,
    /// (app_id, shown_at) for rate limiting.
    recent_shows: Vec<(String, i64)>,
}

impl Default for BannerQueue {
    fn default() -> Self {
        Self::new(BannerPolicy::default())
    }
}

impl BannerQueue {
    pub fn new(policy: BannerPolicy) -> Self {
        BannerQueue {
            policy: BannerPolicy {
                max_visible: policy.max_visible.max(1),
                ..policy
            },
            visible: Vec::new(),
            queue: Vec::new(),
            recent_shows: Vec::new(),
        }
    }

    pub fn visible(&self) -> &[Banner] {
        &self.visible
    }
    pub fn queued_count(&self) -> usize {
        self.queue.len()
    }
    pub fn policy(&self) -> BannerPolicy {
        self.policy
    }

    fn expiry(&self, urgency: Urgency, now: i64) -> Option<i64> {
        let ttl = self.policy.ttl(urgency);
        if ttl <= 0 {
            None
        } else {
            Some(now + ttl)
        }
    }

    fn rate_limited(&self, app_id: &str, now: i64) -> bool {
        let since = now - self.policy.rate_window_secs;
        self.recent_shows
            .iter()
            .filter(|(app, at)| app == app_id && *at > since)
            .count()
            >= self.policy.rate_limit
    }

    /// Offer a banner-delivery notification. Returns what
    /// happened; the notification itself always lives in the
    /// center regardless of banner outcome.
    pub fn offer(&mut self, n: &Notification, now: i64) -> BannerOutcome {
        // Coalesce same app+title anywhere in the stack.
        let policy = self.policy;
        for banner in self.visible.iter_mut() {
            if banner.app_id == n.app_id && banner.title == n.title {
                banner.count += 1;
                banner.notification_id = n.id;
                if n.urgency > banner.urgency {
                    banner.urgency = n.urgency;
                }
                let ttl = policy.ttl(banner.urgency);
                banner.expires_at = if ttl <= 0 { None } else { Some(now + ttl) };
                return BannerOutcome::Coalesced;
            }
        }
        for queued in self.queue.iter_mut() {
            if queued.banner.app_id == n.app_id && queued.banner.title == n.title {
                queued.banner.count += 1;
                queued.banner.notification_id = n.id;
                return BannerOutcome::Coalesced;
            }
        }
        let banner = Banner {
            notification_id: n.id,
            app_id: n.app_id.clone(),
            title: n.title.clone(),
            urgency: n.urgency,
            count: 1,
            shown_at: now,
            expires_at: self.expiry(n.urgency, now),
        };
        let limited = n.urgency != Urgency::Critical && self.rate_limited(&n.app_id, now);
        if limited {
            self.queue.push(Queued {
                banner,
                ready_at: now + self.policy.rate_window_secs,
            });
            self.sort_queue();
            return BannerOutcome::RateLimited;
        }
        if self.visible.len() < self.policy.max_visible {
            self.show(banner, now);
            return BannerOutcome::Shown;
        }
        if n.urgency == Urgency::Critical {
            // Preempt the lowest-urgency visible banner.
            if let Some(pos) = self
                .visible
                .iter()
                .enumerate()
                .filter(|(_, b)| b.urgency != Urgency::Critical)
                .min_by_key(|(_, b)| b.urgency)
                .map(|(i, _)| i)
            {
                let demoted = self.visible.remove(pos);
                self.queue.push(Queued {
                    banner: demoted,
                    ready_at: now,
                });
                self.sort_queue();
                self.show(banner, now);
                return BannerOutcome::Shown;
            }
        }
        self.queue.push(Queued {
            banner,
            ready_at: now,
        });
        self.sort_queue();
        BannerOutcome::Queued
    }

    fn show(&mut self, mut banner: Banner, now: i64) {
        banner.shown_at = now;
        banner.expires_at = self.expiry(banner.urgency, now);
        self.recent_shows.push((banner.app_id.clone(), now));
        self.visible.push(banner);
    }

    fn sort_queue(&mut self) {
        // Critical first, then earliest ready, then arrival.
        self.queue.sort_by(|a, b| {
            b.banner
                .urgency
                .cmp(&a.banner.urgency)
                .then(a.ready_at.cmp(&b.ready_at))
                .then(a.banner.shown_at.cmp(&b.banner.shown_at))
        });
    }

    /// Advance time: expire due banners, promote queued ones
    /// whose cooldown passed. Returns ids that left the screen
    /// (expired) so the shell can animate them out.
    pub fn tick(&mut self, now: i64) -> Vec<u64> {
        let mut expired = Vec::new();
        self.visible.retain(|b| match b.expires_at {
            Some(t) if t <= now => {
                expired.push(b.notification_id);
                false
            }
            _ => true,
        });
        self.recent_shows
            .retain(|(_, at)| *at > now - self.policy.rate_window_secs);
        while self.visible.len() < self.policy.max_visible {
            let Some(pos) = self.queue.iter().position(|q| q.ready_at <= now) else {
                break;
            };
            let queued = self.queue.remove(pos);
            self.show(queued.banner, now);
        }
        expired
    }

    /// User dismissed a banner (click/X): remove and promote.
    pub fn dismiss(&mut self, notification_id: u64, now: i64) -> bool {
        let before = self.visible.len() + self.queue.len();
        self.visible
            .retain(|b| b.notification_id != notification_id);
        self.queue
            .retain(|q| q.banner.notification_id != notification_id);
        let removed = self.visible.len() + self.queue.len() != before;
        if removed {
            self.tick(now);
        }
        removed
    }

    pub fn clear(&mut self) {
        self.visible.clear();
        self.queue.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{NewNotification, Source};

    fn notif(id: u64, app: &str, title: &str, urgency: Urgency) -> Notification {
        Notification {
            id,
            app_id: app.into(),
            app_name: app.into(),
            title: title.into(),
            body: String::new(),
            urgency,
            category: None,
            group_key: None,
            actions: Vec::new(),
            created_unix: 0,
            expires_unix: None,
            read: false,
            snoozed_until_unix: None,
            source: Source::Local,
        }
    }

    #[test]
    fn urgency_ordering_is_low_normal_critical() {
        assert!(Urgency::Low < Urgency::Normal);
        assert!(Urgency::Normal < Urgency::Critical);
        let _ = NewNotification::new("a", "A", "t", "b");
    }

    #[test]
    fn stack_caps_queues_and_promotes_on_expiry() {
        let mut q = BannerQueue::new(BannerPolicy {
            max_visible: 2,
            ..BannerPolicy::default()
        });
        assert_eq!(
            q.offer(&notif(1, "mail", "One", Urgency::Normal), 100),
            BannerOutcome::Shown
        );
        assert_eq!(
            q.offer(&notif(2, "mail", "Two", Urgency::Normal), 100),
            BannerOutcome::Shown
        );
        assert_eq!(
            q.offer(&notif(3, "chat", "Three", Urgency::Normal), 100),
            BannerOutcome::Queued
        );
        assert_eq!(q.visible().len(), 2);
        // Normal TTL 8s: both expire, queued promotes.
        let expired = q.tick(108);
        assert_eq!(expired.len(), 2);
        assert_eq!(q.visible().len(), 1);
        assert_eq!(q.visible()[0].notification_id, 3);
    }

    #[test]
    fn coalescing_folds_repeats_with_count() {
        let mut q = BannerQueue::default();
        q.offer(&notif(1, "chat", "New message", Urgency::Normal), 100);
        assert_eq!(
            q.offer(&notif(2, "chat", "New message", Urgency::Normal), 102),
            BannerOutcome::Coalesced
        );
        assert_eq!(q.visible().len(), 1);
        assert_eq!(q.visible()[0].count, 2);
        assert_eq!(q.visible()[0].notification_id, 2);
        // Different title does not coalesce.
        assert_eq!(
            q.offer(&notif(3, "chat", "Other", Urgency::Normal), 102),
            BannerOutcome::Shown
        );
    }

    #[test]
    fn critical_preempts_and_never_expires() {
        let mut q = BannerQueue::new(BannerPolicy {
            max_visible: 1,
            ..BannerPolicy::default()
        });
        q.offer(&notif(1, "mail", "Low", Urgency::Low), 100);
        assert_eq!(
            q.offer(&notif(2, "sys", "Disk failing", Urgency::Critical), 101),
            BannerOutcome::Shown
        );
        assert_eq!(q.visible()[0].notification_id, 2);
        assert_eq!(q.queued_count(), 1);
        assert!(q.tick(100_000).is_empty(), "critical never auto-expires");
        assert!(q.dismiss(2, 100_001));
        assert_eq!(q.visible()[0].notification_id, 1);
    }

    #[test]
    fn per_app_rate_limit_holds_burst() {
        let mut q = BannerQueue::new(BannerPolicy {
            max_visible: 10,
            rate_limit: 3,
            rate_window_secs: 60,
            ..BannerPolicy::default()
        });
        for i in 1..=3 {
            assert_eq!(
                q.offer(&notif(i, "spam", &format!("Msg {i}"), Urgency::Normal), 100),
                BannerOutcome::Shown
            );
        }
        assert_eq!(
            q.offer(&notif(4, "spam", "Msg 4", Urgency::Normal), 100),
            BannerOutcome::RateLimited
        );
        // Other apps and critical are exempt.
        assert_eq!(
            q.offer(&notif(5, "mail", "Hello", Urgency::Normal), 100),
            BannerOutcome::Shown
        );
        assert_eq!(
            q.offer(&notif(6, "spam", "Urgent", Urgency::Critical), 100),
            BannerOutcome::Shown
        );
        // After the window, the held banner promotes.
        q.tick(100 + 61);
        assert!(q.visible().iter().any(|b| b.notification_id == 4));
    }
}
