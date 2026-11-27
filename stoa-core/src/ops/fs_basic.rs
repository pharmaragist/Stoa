use crate::api::{CoreResult, Operation, Plan, ProgressSink};

use super::CancelFlag;

pub fn apply(
    plan: &Plan,
    progress: ProgressSink,
    cancel: CancelFlag,
) -> CoreResult<Vec<Operation>> {
    let _ = (plan, progress, cancel);
    todo!()
}
