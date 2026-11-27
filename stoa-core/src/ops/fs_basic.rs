use crate::api::{ApplyOptions, CoreResult, Operation, Plan, ProgressSink};

pub fn apply(
    plan: &Plan,
    progress: ProgressSink,
    options: &ApplyOptions,
) -> CoreResult<Vec<Operation>> {
    let _ = (plan, progress, options);
    todo!()
}
