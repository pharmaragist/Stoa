use std::path::Path;

use crate::api::{CoreResult, WatchSink};

pub struct WatchGuard;

pub fn watch(path: &Path, sink: WatchSink) -> CoreResult<WatchGuard> {
    let _ = (path, sink);
    todo!()
}
