use std::path::Path;
use std::sync::Arc;

use stoa_core::api::{Backend, CoreResult, Entry, ListOptions};

use super::filter_and_order;

pub trait FilterBackend: Send + Sync {
    fn filter(&self, path: &Path, query: &str, options: &ListOptions) -> CoreResult<Vec<Entry>>;
}

pub struct BackendFilter {
    backend: Arc<dyn Backend>,
}

impl BackendFilter {
    pub fn new(backend: Arc<dyn Backend>) -> Self {
        Self { backend }
    }
}

impl FilterBackend for BackendFilter {
    fn filter(&self, path: &Path, query: &str, options: &ListOptions) -> CoreResult<Vec<Entry>> {
        let entries = self.backend.list(path, options)?;
        Ok(filter_and_order(&entries, query, options))
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use stoa_core::FakeBackend;
    use stoa_core::api::{Entry, EntryKind, ListOptions};

    use super::{BackendFilter, FilterBackend};

    fn entry(name: &str, kind: EntryKind) -> Entry {
        Entry {
            id: 0,
            name: OsString::from(name),
            path: PathBuf::from("/home").join(name),
            kind,
            size: 0,
            modified: 0,
        }
    }

    #[test]
    fn fake_backend_is_filtered_through_the_narrow_seam() {
        let backend = FakeBackend::new();
        backend.seed(vec![
            entry("notes.txt", EntryKind::File),
            entry("photos", EntryKind::Directory),
            entry("old notes", EntryKind::File),
        ]);
        let filter = BackendFilter::new(Arc::new(backend));
        let result = filter
            .filter(Path::new("/home"), "notes", &ListOptions::default())
            .unwrap();
        let names: Vec<_> = result
            .iter()
            .map(|item| item.name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["notes.txt", "old notes"]);
    }
}
