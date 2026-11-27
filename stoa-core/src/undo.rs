use crate::api::{CoreResult, Operation, UndoToken};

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
        let _ = inverses;
        todo!()
    }

    pub fn peek(&self, token: UndoToken) -> CoreResult<Vec<Operation>> {
        let _ = token;
        todo!()
    }

    pub fn pop(&mut self, token: UndoToken) -> CoreResult<Vec<Operation>> {
        let _ = token;
        todo!()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn next_token(&self) -> UndoToken {
        self.next
    }
}
