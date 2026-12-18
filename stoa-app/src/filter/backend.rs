use std::path::Path;
use std::sync::Arc;

use stoa_core::api::{Backend, CoreError, CoreResult, Entry, ListOptions, SortKey};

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
                let filtered = filter_and_order(&window, query, options);
                if !filtered.is_empty() {
                    return Ok(filtered);
                }
                // An empty window cannot distinguish "no matches" from a
                // directory that changed under us or entries the backend
                // knows about but the window scan missed. Let the backend
                // decide before reporting an empty result.
            }
            Ok(_) => {}
            Err(CoreError::Cancelled) => return Err(CoreError::Cancelled),
            Err(_) => {}
        }
        self.full_filter(path, query, options)
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use stoa_core::FakeBackend;
    use stoa_core::api::{
        ApplyOptions, Backend, CoreError, CoreResult, Entry, EntryKind, ListOptions, Operation,
        Plan, ProgressSink, UndoToken, WatchSink,
    };
    use stoa_core::local::LocalBackend;

    use super::{BackendFilter, FilterBackend, VISIBLE_ROWS};

    fn entry(name: &str, kind: EntryKind) -> Entry {
        Entry {
            id: 0,
            name: OsString::from(name),
            path: PathBuf::from("/home").join(name),
            kind,
            link_target: None,
            size: 0,
            modified: 0,
            created: 0,
            accessed: 0,
        }
    }

    fn entry_in(root: &Path, name: &str, kind: EntryKind) -> Entry {
        Entry {
            id: 0,
            name: OsString::from(name),
            path: root.join(name),
            kind,
            link_target: None,
            size: 0,
            modified: 0,
            created: 0,
            accessed: 0,
        }
    }

    struct CancelledBackend;

    impl Backend for CancelledBackend {
        fn list(&self, _path: &Path, _options: &ListOptions) -> CoreResult<Vec<Entry>> {
            Err(CoreError::Cancelled)
        }

        fn plan(&self, _operation: &Operation) -> CoreResult<Plan> {
            Err(CoreError::Invalid("unused".into()))
        }

        fn apply(&self, _plan: &Plan, _progress: ProgressSink) -> CoreResult<UndoToken> {
            Err(CoreError::Invalid("unused".into()))
        }

        fn apply_with_options(
            &self,
            _plan: &Plan,
            _progress: ProgressSink,
            _options: ApplyOptions,
        ) -> CoreResult<UndoToken> {
            Err(CoreError::Invalid("unused".into()))
        }

        fn undo(&self, _token: UndoToken) -> CoreResult<()> {
            Err(CoreError::Invalid("unused".into()))
        }

        fn watch(&self, _path: &Path, _sink: WatchSink) -> CoreResult<()> {
            Ok(())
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

    #[test]
    fn empty_window_falls_back_to_backend_entries() {
        let root = tempfile::tempdir().unwrap();
        let backend = FakeBackend::new();
        backend.seed(vec![entry_in(root.path(), "ghost.txt", EntryKind::File)]);
        let filter = BackendFilter::new(Arc::new(backend));
        let result = filter
            .filter(root.path(), "ghost", &ListOptions::default())
            .unwrap();
        let names: Vec<_> = result
            .iter()
            .map(|item| item.name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["ghost.txt"]);
    }

    #[test]
    fn cancellation_from_backend_survives_an_empty_window() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(root.path().join("other.txt"), b"data").unwrap();
        let filter = BackendFilter::new(Arc::new(CancelledBackend));
        let error = filter
            .filter(root.path(), "notes", &ListOptions::default())
            .unwrap_err();
        assert!(matches!(error, CoreError::Cancelled));
    }

    #[test]
    fn stale_directory_reports_the_listing_error() {
        let root = tempfile::tempdir().unwrap();
        let missing = root.path().join("gone");
        let filter = BackendFilter::new(Arc::new(LocalBackend::new()));
        let error = filter
            .filter(&missing, "notes", &ListOptions::default())
            .unwrap_err();
        assert!(matches!(error, CoreError::NotFound(path) if path == missing));
    }

    #[test]
    fn full_window_still_falls_back_to_backend_entries() {
        let root = tempfile::tempdir().unwrap();
        for index in 0..VISIBLE_ROWS {
            std::fs::write(root.path().join(format!("filler-{index:02}.txt")), b"x").unwrap();
        }
        let backend = FakeBackend::new();
        backend.seed(vec![entry_in(root.path(), "needle.txt", EntryKind::File)]);
        let filter = BackendFilter::new(Arc::new(backend));
        let result = filter
            .filter(root.path(), "needle", &ListOptions::default())
            .unwrap();
        let names: Vec<_> = result
            .iter()
            .map(|item| item.name.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["needle.txt"]);
    }
}
