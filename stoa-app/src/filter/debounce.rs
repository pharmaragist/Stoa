use std::time::{Duration, Instant};

/// A single-slot debouncer driven by caller-supplied `Instant`s.
///
/// Timing is stored as the instant a value was armed, not as a precomputed
/// deadline. This avoids `Instant + Duration` overflow panics: an interval
/// whose deadline would be unrepresentable simply never becomes due, and
/// [`Debounce::deadline`] reports `None` for it.
///
/// `generation` is a wrapping epoch token. Schedule and cancel advance it;
/// poll does not. Consumers should treat only the most recently observed
/// generation as live.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Debounce<T> {
    interval: Duration,
    pending: Option<T>,
    armed_at: Option<Instant>,
    generation: u64,
}

impl<T> Debounce<T> {
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            pending: None,
            armed_at: None,
            generation: 0,
        }
    }

    pub fn interval(&self) -> Duration {
        self.interval
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Returns the absolute deadline when representable, otherwise `None`.
    /// `None` here does not mean "ready" — see [`Debounce::poll`].
    #[cfg(test)]
    pub fn deadline(&self) -> Option<Instant> {
        self.armed_at?.checked_add(self.interval)
    }

    #[cfg(test)]
    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// Arms `value`, replacing any pending value. Returns the new generation.
    ///
    /// A zero interval means the value is due at `now` itself. Very large
    /// intervals that cannot be represented as an `Instant` deadline are
    /// still armed, but will never be due for any representable `now`.
    pub fn schedule(&mut self, value: T, now: Instant) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.pending = Some(value);
        self.armed_at = Some(now);
        self.generation
    }

    /// Fires at most once per scheduled value. A value is only released when
    /// `now` is at least `interval` after the instant it was armed; a `now`
    /// earlier than that instant never fires it.
    #[cfg(test)]
    pub fn poll(&mut self, now: Instant) -> Option<(u64, T)> {
        let armed_at = self.armed_at?;
        if now
            .checked_duration_since(armed_at)
            .is_none_or(|elapsed| elapsed < self.interval)
        {
            return None;
        }
        // Clear the arming state before handing the value out so a second
        // poll (or a reentrant schedule) can never emit the same value twice.
        self.armed_at = None;
        let value = self.pending.take()?;
        Some((self.generation, value))
    }

    /// Drops any pending value and invalidates its generation.
    pub fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
        self.armed_at = None;
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::Debounce;

    #[test]
    fn hold_value_until_deadline() {
        let start = Instant::now();
        let interval = Duration::from_millis(120);
        let mut debounce = Debounce::new(interval);
        assert_eq!(debounce.schedule("a".to_string(), start), 1);
        assert!(debounce.is_pending());
        assert_eq!(debounce.deadline(), Some(start + interval));
        assert_eq!(
            debounce.poll(start + interval - Duration::from_nanos(1)),
            None
        );
        assert_eq!(debounce.poll(start + interval), Some((1, "a".to_string())));
        assert!(!debounce.is_pending());
    }

    #[test]
    fn latest_value_wins_and_generation_advances() {
        let start = Instant::now();
        let interval = Duration::from_millis(80);
        let mut debounce = Debounce::new(interval);
        assert_eq!(debounce.schedule("a".to_string(), start), 1);
        assert_eq!(
            debounce.schedule("ab".to_string(), start + Duration::from_millis(40)),
            2
        );
        assert_eq!(debounce.poll(start + interval), None);
        assert_eq!(
            debounce.poll(start + Duration::from_millis(40) + interval),
            Some((2, "ab".to_string()))
        );
    }

    #[test]
    fn cancel_invalidates_pending_value() {
        let start = Instant::now();
        let interval = Duration::from_millis(50);
        let mut debounce = Debounce::new(interval);
        debounce.schedule("a".to_string(), start);
        debounce.cancel();
        assert!(!debounce.is_pending());
        assert_eq!(debounce.deadline(), None);
        assert_eq!(debounce.generation(), 2);
        assert_eq!(debounce.poll(start + interval), None);
        assert_eq!(debounce.poll(start + interval * 2), None);
    }

    #[test]
    fn zero_interval_fires_immediately() {
        let start = Instant::now();
        let mut debounce = Debounce::new(Duration::ZERO);
        debounce.schedule("a".to_string(), start);
        assert_eq!(debounce.deadline(), Some(start));
        assert_eq!(debounce.poll(start), Some((1, "a".to_string())));
    }

    #[test]
    fn zero_interval_does_not_fire_before_armed_instant() {
        let start = Instant::now();
        let earlier = start - Duration::from_nanos(1);
        let mut debounce = Debounce::new(Duration::ZERO);
        debounce.schedule("a".to_string(), start);
        assert_eq!(debounce.poll(earlier), None);
        assert!(debounce.is_pending());
        assert_eq!(debounce.poll(start), Some((1, "a".to_string())));
    }

    #[test]
    fn poll_fires_only_once_per_schedule() {
        let start = Instant::now();
        let interval = Duration::from_millis(10);
        let mut debounce = Debounce::new(interval);
        debounce.schedule("a".to_string(), start);
        assert_eq!(debounce.poll(start + interval), Some((1, "a".to_string())));
        assert_eq!(debounce.poll(start + interval * 2), None);
        assert_eq!(debounce.poll(start + interval * 3), None);
        assert_eq!(debounce.generation(), 1);
    }

    #[test]
    fn reschedule_after_fire_creates_a_fresh_callback() {
        let start = Instant::now();
        let interval = Duration::from_millis(10);
        let mut debounce = Debounce::new(interval);
        debounce.schedule("a".to_string(), start);
        assert_eq!(debounce.poll(start + interval), Some((1, "a".to_string())));
        assert_eq!(debounce.poll(start + interval), None);

        assert_eq!(debounce.schedule("b".to_string(), start + interval), 2);
        assert_eq!(debounce.deadline(), Some(start + interval * 2));
        assert_eq!(
            debounce.poll(start + interval * 2),
            Some((2, "b".to_string()))
        );
        assert_eq!(debounce.poll(start + interval * 3), None);
    }

    #[test]
    fn non_monotonic_now_does_not_drop_or_double_fire() {
        let start = Instant::now();
        let interval = Duration::from_millis(25);
        let mut debounce = Debounce::new(interval);
        debounce.schedule("a".to_string(), start);
        assert_eq!(debounce.poll(start - Duration::from_millis(1)), None);
        assert!(debounce.is_pending());
        assert_eq!(debounce.poll(start + Duration::from_millis(24)), None);
        assert_eq!(debounce.poll(start + interval), Some((1, "a".to_string())));
    }

    #[test]
    fn unrepresentable_deadline_is_pending_but_never_due() {
        let start = Instant::now();
        let mut debounce = Debounce::new(Duration::MAX);
        assert_eq!(debounce.schedule("a".to_string(), start), 1);
        // `start + Duration::MAX` would panic; the checked accessor must not.
        assert_eq!(debounce.deadline(), None);
        assert!(debounce.is_pending());
        assert_eq!(debounce.poll(start), None);
        assert_eq!(
            debounce.poll(start + Duration::from_secs(60 * 60 * 24 * 365)),
            None
        );
        assert!(debounce.is_pending());
    }

    #[test]
    fn cancel_then_schedule_reuses_slot_with_new_generation() {
        let start = Instant::now();
        let interval = Duration::from_millis(5);
        let mut debounce = Debounce::new(interval);
        debounce.schedule("stale".to_string(), start);
        debounce.cancel();
        assert_eq!(debounce.schedule("fresh".to_string(), start), 3);
        assert_eq!(
            debounce.poll(start + interval),
            Some((3, "fresh".to_string()))
        );
        assert_eq!(debounce.poll(start + interval * 2), None);
    }
}
