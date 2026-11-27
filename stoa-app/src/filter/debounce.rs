use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Debounce<T> {
    interval: Duration,
    pending: Option<T>,
    deadline: Option<Instant>,
    generation: u64,
}

impl<T: Clone> Debounce<T> {
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            pending: None,
            deadline: None,
            generation: 0,
        }
    }

    pub fn interval(&self) -> Duration {
        self.interval
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.deadline
    }

    pub fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    pub fn schedule(&mut self, value: T, now: Instant) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.pending = Some(value);
        self.deadline = Some(now + self.interval);
        self.generation
    }

    pub fn poll(&mut self, now: Instant) -> Option<(u64, T)> {
        if !self.is_pending() || self.deadline.is_none_or(|deadline| now < deadline) {
            return None;
        }
        self.deadline = None;
        Some((self.generation, self.pending.take()?))
    }

    pub fn cancel(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
        self.deadline = None;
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
    }

    #[test]
    fn zero_interval_fires_immediately() {
        let start = Instant::now();
        let mut debounce = Debounce::new(Duration::ZERO);
        debounce.schedule("a".to_string(), start);
        assert_eq!(debounce.poll(start), Some((1, "a".to_string())));
    }
}
