use crate::api::{CoreResult, Operation, Plan, ProgressSink};

use super::CancelFlag;

pub fn copy(plan: &Plan, progress: ProgressSink, cancel: CancelFlag) -> CoreResult<Vec<Operation>> {
    let _ = (plan, progress, cancel);
    todo!()
}

pub fn move_(
    plan: &Plan,
    progress: ProgressSink,
    cancel: CancelFlag,
) -> CoreResult<Vec<Operation>> {
    let _ = (plan, progress, cancel);
    todo!()
}
