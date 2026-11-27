use crate::api::{ApplyOptions, CoreResult, Operation, Plan, ProgressSink};

pub fn copy(
    plan: &Plan,
    progress: ProgressSink,
    options: &ApplyOptions,
) -> CoreResult<Vec<Operation>> {
    let _ = (plan, progress, options);
    todo!()
}

pub fn move_(
    plan: &Plan,
    progress: ProgressSink,
    options: &ApplyOptions,
) -> CoreResult<Vec<Operation>> {
    let _ = (plan, progress, options);
    todo!()
}
