use std::path::Path;

use crate::api::{CoreResult, Entry, ListOptions};

pub fn list(path: &Path, options: &ListOptions) -> CoreResult<Vec<Entry>> {
    let _ = (path, options);
    todo!()
}
