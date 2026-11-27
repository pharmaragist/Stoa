use crate::api::{CoreError, CoreResult, Operation, UndoToken};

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

    pub fn peek(&self, token: UndoToken) -> CoreResult<Vec<Operation>> {
        let _ = token;
        todo!()
    }

    pub fn pop(&mut self, token: UndoToken) -> CoreResult<Vec<Operation>> {
        if self.entries.last().map(|(last, _)| *last) != Some(token) {
            return Err(CoreError::Invalid("stale undo token".into()));
        }
        let (_, inverses) = self
            .entries
            .pop()
            .ok_or_else(|| CoreError::Invalid("stale undo token".into()))?;
        Ok(inverses)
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
    fn pop_stale_or_replayed_token_is_invalid_and_changes_nothing() {
        let mut stack = UndoStack::new();
        let first = stack.push(vec![rename()]);
        let second = stack.push(vec![create()]);

        assert!(matches!(stack.pop(first), Err(CoreError::Invalid(_))));
        assert_eq!(stack.next_token(), 3);
        assert_eq!(stack.pop(second).unwrap(), vec![create()]);

        assert!(matches!(stack.pop(second), Err(CoreError::Invalid(_))));
        assert!(matches!(stack.pop(999), Err(CoreError::Invalid(_))));
        assert_eq!(stack.pop(first).unwrap(), vec![rename()]);
        assert!(stack.is_empty());
        assert_eq!(stack.next_token(), 3);

        let third = stack.push(vec![rename()]);
        assert_eq!(third, 3);
        assert_eq!(stack.pop(third).unwrap(), vec![rename()]);
    }

    #[test]
    fn pop_on_empty_stack_is_invalid() {
        let mut stack = UndoStack::new();

        assert!(matches!(stack.pop(0), Err(CoreError::Invalid(_))));
        assert!(matches!(stack.pop(1), Err(CoreError::Invalid(_))));
        assert!(stack.is_empty());
        assert_eq!(stack.next_token(), 1);
    }
}
