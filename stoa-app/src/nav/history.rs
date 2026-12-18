#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryState<T> {
    pub back: Vec<T>,
    pub current: T,
    pub forward: Vec<T>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct History<T> {
    back: Vec<T>,
    current: T,
    forward: Vec<T>,
}

impl<T: Clone + PartialEq> History<T> {
    pub fn new(current: T) -> Self {
        Self {
            back: Vec::new(),
            current,
            forward: Vec::new(),
        }
    }

    pub fn state(&self) -> HistoryState<T> {
        HistoryState {
            back: self.back.clone(),
            current: self.current.clone(),
            forward: self.forward.clone(),
        }
    }

    pub fn restore(state: HistoryState<T>) -> Self {
        Self {
            back: state.back,
            current: state.current,
            forward: state.forward,
        }
    }

    pub fn current(&self) -> &T {
        &self.current
    }

    #[cfg(test)]
    pub fn back_len(&self) -> usize {
        self.back.len()
    }

    #[cfg(test)]
    pub fn forward_len(&self) -> usize {
        self.forward.len()
    }

    #[cfg(test)]
    pub fn back_entries(&self) -> &[T] {
        &self.back
    }

    #[cfg(test)]
    pub fn forward_entries(&self) -> &[T] {
        &self.forward
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn go(&mut self, target: T) -> bool {
        if target == self.current {
            return false;
        }
        self.back.push(std::mem::replace(&mut self.current, target));
        self.forward.clear();
        true
    }

    #[cfg(test)]
    pub fn replace(&mut self, target: T) {
        self.current = target;
    }

    pub fn back(&mut self) -> bool {
        let Some(previous) = self.back.pop() else {
            return false;
        };
        self.forward
            .push(std::mem::replace(&mut self.current, previous));
        true
    }

    pub fn forward(&mut self) -> bool {
        let Some(next) = self.forward.pop() else {
            return false;
        };
        self.back.push(std::mem::replace(&mut self.current, next));
        true
    }

    #[cfg(test)]
    pub fn clear(&mut self) {
        self.back.clear();
        self.forward.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::History;

    #[test]
    fn starts_with_current_and_no_history() {
        let history = History::new("/home".to_string());
        assert_eq!(history.current(), "/home");
        assert!(!history.can_go_back());
        assert!(!history.can_go_forward());
        assert_eq!(history.back_len(), 0);
        assert_eq!(history.forward_len(), 0);
    }

    #[test]
    fn go_records_previous_and_clears_forward() {
        let mut history = History::new("/home".to_string());
        assert!(history.go("/home/docs".into()));
        assert_eq!(history.current(), "/home/docs");
        assert_eq!(history.back_entries(), &["/home".to_string()]);
        assert!(history.back());
        assert!(history.forward());
        assert!(history.go("/home/downloads".into()));
        assert_eq!(history.current(), "/home/downloads");
        assert_eq!(history.forward_len(), 0);
        assert_eq!(
            history.back_entries(),
            &["/home".to_string(), "/home/docs".to_string()]
        );
    }

    #[test]
    fn revisiting_current_does_not_add_history() {
        let mut history = History::new("/home".to_string());
        assert!(!history.go("/home".into()));
        assert_eq!(history.back_len(), 0);
    }

    #[test]
    fn back_and_forward_walk_both_stacks() {
        let mut history = History::new("/a".to_string());
        history.go("/b".into());
        history.go("/c".into());
        assert!(history.back());
        assert_eq!(history.current(), "/b");
        assert!(history.back());
        assert_eq!(history.current(), "/a");
        assert!(!history.back());
        assert!(history.forward());
        assert_eq!(history.current(), "/b");
        assert!(history.forward());
        assert_eq!(history.current(), "/c");
        assert!(!history.forward());
        assert_eq!(history.back_len(), 2);
        assert_eq!(history.forward_len(), 0);
    }

    #[test]
    fn replace_and_clear_do_not_change_history_depth() {
        let mut history = History::new("/a".to_string());
        history.go("/b".into());
        history.replace("/c".into());
        assert_eq!(history.current(), "/c");
        assert_eq!(history.back_len(), 1);
        history.clear();
        assert_eq!(history.back_len(), 0);
        assert_eq!(history.forward_len(), 0);
    }

    #[test]
    fn back_and_forward_on_empty_history_are_noops() {
        let mut history = History::new("/a".to_string());
        assert!(!history.back());
        assert!(!history.forward());
        assert_eq!(history.current(), "/a");
        assert_eq!(history.back_len(), 0);
        assert_eq!(history.forward_len(), 0);
    }

    #[test]
    fn revisiting_current_does_not_disturb_forward_stack() {
        let mut history = History::new("/a".to_string());
        history.go("/b".into());
        history.go("/c".into());
        assert!(history.back());
        assert_eq!(history.current(), "/b");
        assert_eq!(history.forward_entries(), &["/c".to_string()]);
        assert!(!history.go("/b".into()));
        assert_eq!(history.current(), "/b");
        assert_eq!(history.back_len(), 1);
        assert_eq!(history.forward_entries(), &["/c".to_string()]);
        assert!(history.forward());
        assert_eq!(history.current(), "/c");
    }

    #[test]
    fn navigating_to_a_forward_entry_truncates_the_whole_forward_stack() {
        let mut history = History::new("/a".to_string());
        history.go("/b".into());
        history.go("/c".into());
        history.go("/d".into());
        assert!(history.back());
        assert!(history.back());
        // Forward is LIFO: /c is next, /d sits behind it.
        assert_eq!(
            history.forward_entries(),
            &["/d".to_string(), "/c".to_string()]
        );
        assert!(history.go("/c".into()));
        assert_eq!(history.current(), "/c");
        assert_eq!(
            history.back_entries(),
            &["/a".to_string(), "/b".to_string()]
        );
        assert_eq!(history.forward_len(), 0);
        assert!(!history.forward());
        assert_eq!(history.current(), "/c");
    }

    #[test]
    fn snapshot_round_trips_both_stacks_and_current() {
        let mut history = History::new("/a".to_string());
        history.go("/b".into());
        history.go("/c".into());
        assert!(history.back());
        let state = history.state();
        assert_eq!(state.current, "/b");
        assert_eq!(state.back, vec!["/a".to_string()]);
        assert_eq!(state.forward, vec!["/c".to_string()]);
        let restored = History::restore(state);
        assert_eq!(restored.current(), "/b");
        assert!(restored.can_go_back());
        assert!(restored.can_go_forward());
    }

    #[test]
    fn interleaved_back_forward_keep_stacks_balanced() {
        let mut history = History::new("/a".to_string());
        history.go("/b".into());
        history.go("/c".into());
        assert!(history.back());
        assert!(history.forward());
        assert!(history.back());
        assert!(history.back());
        assert!(!history.back());
        assert!(history.forward());
        assert!(history.forward());
        assert!(!history.forward());
        assert_eq!(history.current(), "/c");
        assert_eq!(history.back_len(), 2);
        assert_eq!(history.forward_len(), 0);
    }
}
