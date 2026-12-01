use crate::api::{CoreError, CoreResult, INVALID_UNDO_TOKEN, Operation, UndoToken};

/// A single linear undo history. Tokens are only valid for the newest entry,
/// and popping an entry consumes it: there is no redo or out-of-order undo.
pub struct UndoStack {
    next: UndoToken,
    entries: Vec<(UndoToken, Vec<Operation>)>,
}

impl Default for UndoStack {
    fn default() -> Self {
        Self::new()
    }
}

impl UndoStack {
    pub fn new() -> Self {
        Self {
            next: 1,
            entries: Vec::new(),
        }
    }

    pub fn push(&mut self, inverses: Vec<Operation>) -> UndoToken {
        let token = self.next;
        self.next += 1;
        self.entries.push((token, inverses));
        token
    }

    /// Returns the newest entry's inverses without consuming it.
    /// Stale, replayed, and invalid tokens are rejected.
    pub fn peek(&self, token: UndoToken) -> CoreResult<Vec<Operation>> {
        if token == INVALID_UNDO_TOKEN {
            return Err(CoreError::Invalid("invalid undo token".into()));
        }
        match self.entries.last() {
            Some((last, inverses)) if *last == token => Ok(inverses.clone()),
            _ => Err(CoreError::Invalid("stale undo token".into())),
        }
    }

    /// Consumes the newest entry only when `token` is still current.
    pub fn pop(&mut self, token: UndoToken) -> CoreResult<Vec<Operation>> {
        if token == INVALID_UNDO_TOKEN {
            return Err(CoreError::Invalid("invalid undo token".into()));
        }
        let current = self.entries.last().is_some_and(|(last, _)| *last == token);
        if !current {
            return Err(CoreError::Invalid("stale undo token".into()));
        }
        Ok(self.entries.pop().expect("validated above").1)
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn next_token(&self) -> UndoToken {
        self.next
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn rename() -> Operation {
        Operation::Rename {
            from: PathBuf::from("/from"),
            to: PathBuf::from("/to"),
        }
    }

    fn create() -> Operation {
        Operation::CreateFolder {
            path: PathBuf::from("/new"),
        }
    }

    fn restore() -> Operation {
        Operation::RestoreFromTrash {
            from: PathBuf::from("/trash/item"),
            to: PathBuf::from("/restored/item"),
        }
    }

    #[test]
    fn push_allocates_fresh_tokens_in_insertion_order() {
        let mut stack = UndoStack::new();
        assert!(stack.is_empty());
        assert_eq!(stack.next_token(), 1);

        let first = stack.push(vec![rename()]);
        let second = stack.push(vec![create()]);

        assert_eq!(first, 1);
        assert_eq!(second, 2);
        assert_eq!(stack.next_token(), 3);
        assert!(!stack.is_empty());
    }

    #[test]
    fn peek_returns_latest_inverses_without_removing_them() {
        let mut stack = UndoStack::default();
        let first = stack.push(vec![rename()]);
        let second = stack.push(vec![restore()]);

        assert_eq!(stack.peek(second).unwrap(), vec![restore()]);
        assert!(!stack.is_empty());
        assert_eq!(stack.next_token(), 3);
        assert_eq!(stack.peek(second).unwrap(), vec![restore()]);
        assert_eq!(stack.pop(second).unwrap(), vec![restore()]);
        assert_eq!(stack.pop(first).unwrap(), vec![rename()]);
        assert!(stack.is_empty());
    }

    #[test]
    fn pop_returns_last_entry_in_lifo_order() {
        let mut stack = UndoStack::default();
        let first = stack.push(vec![rename()]);
        let second = stack.push(vec![create()]);

        assert_eq!(stack.pop(second).unwrap(), vec![create()]);
        assert_eq!(stack.pop(first).unwrap(), vec![rename()]);
        assert!(stack.is_empty());
        assert_eq!(stack.next_token(), 3);
    }

    #[test]
    fn stale_or_replayed_tokens_are_invalid_and_change_nothing() {
        let mut stack = UndoStack::new();
        let first = stack.push(vec![rename()]);
        let second = stack.push(vec![create()]);

        assert!(matches!(stack.peek(first), Err(CoreError::Invalid(_))));
        assert!(matches!(stack.pop(first), Err(CoreError::Invalid(_))));
        assert_eq!(stack.peek(second).unwrap(), vec![create()]);
        assert_eq!(stack.next_token(), 3);
        assert_eq!(stack.pop(second).unwrap(), vec![create()]);

        assert!(matches!(stack.peek(second), Err(CoreError::Invalid(_))));
        assert!(matches!(stack.pop(second), Err(CoreError::Invalid(_))));
        assert!(matches!(stack.peek(999), Err(CoreError::Invalid(_))));
        assert!(matches!(stack.pop(999), Err(CoreError::Invalid(_))));
        assert_eq!(stack.pop(first).unwrap(), vec![rename()]);
        assert!(stack.is_empty());
        assert_eq!(stack.next_token(), 3);

        let third = stack.push(vec![rename()]);
        assert_eq!(third, 3);
        assert_eq!(stack.peek(third).unwrap(), vec![rename()]);
        assert_eq!(stack.pop(third).unwrap(), vec![rename()]);
    }

    #[test]
    fn invalid_token_is_rejected_by_peek_and_pop() {
        let mut stack = UndoStack::new();
        let token = stack.push(vec![rename()]);

        assert!(matches!(
            stack.peek(INVALID_UNDO_TOKEN),
            Err(CoreError::Invalid(_))
        ));
        assert!(matches!(
            stack.pop(INVALID_UNDO_TOKEN),
            Err(CoreError::Invalid(_))
        ));
        assert!(!stack.is_empty());
        assert_eq!(stack.next_token(), 2);
        assert_eq!(stack.peek(token).unwrap(), vec![rename()]);
        assert_eq!(stack.pop(token).unwrap(), vec![rename()]);
    }

    #[test]
    fn peek_and_pop_on_empty_stack_are_invalid() {
        let mut stack = UndoStack::new();

        assert!(matches!(
            stack.peek(INVALID_UNDO_TOKEN),
            Err(CoreError::Invalid(_))
        ));
        assert!(matches!(
            stack.pop(INVALID_UNDO_TOKEN),
            Err(CoreError::Invalid(_))
        ));
        assert!(matches!(stack.peek(1), Err(CoreError::Invalid(_))));
        assert!(matches!(stack.pop(1), Err(CoreError::Invalid(_))));
        assert!(stack.is_empty());
        assert_eq!(stack.next_token(), 1);
    }
}
