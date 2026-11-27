use std::path::Path;
use std::sync::Arc;

use stoa_core::api::{Backend, CoreResult, Entry, ListOptions, SortKey};

use super::filter_and_order;

const VISIBLE_ROWS: usize = 50;

pub trait FilterBackend: Send + Sync {
    fn filter(&self, path: &Path, query: &str, options: &ListOptions) -> CoreResult<Vec<Entry>>;
}

pub struct BackendFilter {
    backend: Arc<dyn Backend>,
    window: bool,
}

impl BackendFilter {
    pub fn new(backend: Arc<dyn Backend>) -> Self {
        Self {
            backend,
            window: true,
        }
    }

    #[cfg(test)]
    fn without_window(backend: Arc<dyn Backend>) -> Self {
        Self {
            backend,
            window: false,
        }
    }

    fn full_filter(
        &self,
        path: &Path,
        query: &str,
        options: &ListOptions,
    ) -> CoreResult<Vec<Entry>> {
        let entries = self.backend.list(path, options)?;
        Ok(filter_and_order(&entries, query, options))
    }
}

impl FilterBackend for BackendFilter {
    fn filter(&self, path: &Path, query: &str, options: &ListOptions) -> CoreResult<Vec<Entry>> {
        if !self.window || options.sort_key != SortKey::Name {
            return self.full_filter(path, query, options);
        }
        match stoa_core::listing::list_window(path, options, 0, VISIBLE_ROWS) {
            Ok(window) if window.len() < VISIBLE_ROWS => {
                Ok(filter_and_order(&window, query, options))
            }
            _ => self.full_filter(path, query, options),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use stoa_core::FakeBackend;
    use stoa_core::api::{Entry, EntryKind, ListOptions};
    use stoa_core::local::LocalBackend;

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
        let filter = BackendFilter::without_window(Arc::new(backend));
        let result = filter
            .filter(Path::new("/home"), "notes", &ListOptions::default())
            .unwrap();
        let names: Vec<_> = result
            .iter()
            .map(|item| item.name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["notes.txt", "old notes"]);
    }

    #[test]
    fn small_directory_is_filtered_from_the_window_with_exact_paths() {
        let root = tempfile::tempdir().unwrap();
        let raw = OsString::from_vec(vec![b'n', b'o', b't', b'e', 0xff, b'.', b't', b'x', b't']);
        let path = root.path().join(&raw);
        std::fs::write(&path, b"data").unwrap();
        let filter = BackendFilter::new(Arc::new(LocalBackend::new()));
        let result = filter
            .filter(root.path(), "\u{fffd}", &ListOptions::default())
            .unwrap();
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].name, raw);
        assert_eq!(result[0].path, path);
    }
}
