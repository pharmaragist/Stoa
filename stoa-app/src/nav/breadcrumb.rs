use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BreadcrumbSegment {
    pub label: String,
    pub path: PathBuf,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BreadcrumbPath {
    pub segments: Vec<BreadcrumbSegment>,
}

impl BreadcrumbPath {
    pub fn parse(path: &Path) -> Self {
        let mut segments = Vec::with_capacity(path.components().count());
        let mut accumulated = PathBuf::with_capacity(path.as_os_str().as_encoded_bytes().len());

        for component in path.components() {
            let raw = component.as_os_str();

            // `components` already drops empty names, repeated separators and
            // trailing separators. Guard again so a malformed `OsStr` cannot
            // create a blank crumb or desynchronise `accumulated` from labels.
            if raw.is_empty() {
                continue;
            }
            let label = raw.to_string_lossy().into_owned();
            if label.is_empty() {
                continue;
            }

            // Keep the exact bytes for navigation; only the label is lossy.
            accumulated.push(raw);
            segments.push(BreadcrumbSegment {
                label,
                path: accumulated.clone(),
            });
        }

        // Empty input (or a path whose components all collapsed away) is shown
        // as the current directory so rendering always has at least one crumb.
        if segments.is_empty() {
            segments.push(BreadcrumbSegment {
                label: ".".into(),
                path: PathBuf::from("."),
            });
        }

        Self { segments }
    }

    pub fn len(&self) -> usize {
        self.segments.len()
    }

    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    pub fn last(&self) -> Option<&BreadcrumbSegment> {
        self.segments.last()
    }

    pub fn parent(&self) -> Option<&BreadcrumbSegment> {
        let index = self.segments.len().checked_sub(2)?;
        self.segments.get(index)
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::Path;

    #[cfg(unix)]
    use std::os::unix::ffi::OsStringExt;

    use super::BreadcrumbPath;

    #[test]
    fn parses_root() {
        let parsed = BreadcrumbPath::parse(Path::new("/"));
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed.segments[0].label, "/");
        assert_eq!(parsed.segments[0].path, Path::new("/"));
        assert!(parsed.parent().is_none());
    }

    #[test]
    fn parses_nested_absolute_path() {
        let parsed = BreadcrumbPath::parse(Path::new("/home/user/Documents"));
        let labels: Vec<&str> = parsed
            .segments
            .iter()
            .map(|item| item.label.as_str())
            .collect();
        assert_eq!(labels, ["/", "home", "user", "Documents"]);
        let paths: Vec<_> = parsed
            .segments
            .iter()
            .map(|item| item.path.clone())
            .collect();
        assert_eq!(
            paths,
            [
                Path::new("/").to_path_buf(),
                Path::new("/home").to_path_buf(),
                Path::new("/home/user").to_path_buf(),
                Path::new("/home/user/Documents").to_path_buf(),
            ]
        );
        assert_eq!(parsed.last().unwrap().label, "Documents");
        assert_eq!(parsed.parent().unwrap().label, "user");
    }

    #[test]
    fn collapses_repeated_separators_and_trailing_slash() {
        let parsed = BreadcrumbPath::parse(Path::new("//home//user///"));
        let labels: Vec<&str> = parsed
            .segments
            .iter()
            .map(|item| item.label.as_str())
            .collect();
        assert_eq!(labels, ["/", "home", "user"]);
    }

    #[test]
    fn keeps_relative_and_parent_segments() {
        let parsed = BreadcrumbPath::parse(Path::new("./docs/../photos"));
        let labels: Vec<&str> = parsed
            .segments
            .iter()
            .map(|item| item.label.as_str())
            .collect();
        assert_eq!(labels, [".", "docs", "..", "photos"]);
        assert_eq!(parsed.last().unwrap().path, Path::new("./docs/../photos"));
    }

    #[test]
    fn empty_path_becomes_current_directory() {
        let parsed = BreadcrumbPath::parse(Path::new(""));
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed.last().unwrap().label, ".");
        assert_eq!(parsed.last().unwrap().path, Path::new("."));
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_name_is_lossy_in_label_but_exact_in_path() {
        let raw = OsString::from_vec(vec![0xff, 0xfe, b'.', b't', b'x', b't']);
        let path = Path::new("/home").join(raw.clone());
        let parsed = BreadcrumbPath::parse(&path);
        let last = parsed.last().unwrap();
        assert!(last.label.contains('\u{fffd}'));
        assert_eq!(last.path.file_name(), Some(raw.as_os_str()));
    }

    #[cfg(unix)]
    #[test]
    fn every_segment_keeps_exact_bytes_for_navigation() {
        let first = OsString::from_vec(vec![0xff, b'a']);
        let second = OsString::from_vec(vec![b'b', 0xfe]);
        let path = Path::new("/").join(first.clone()).join(second.clone());
        let parsed = BreadcrumbPath::parse(&path);

        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed.segments[1].path, Path::new("/").join(first.clone()));
        assert_eq!(parsed.segments[2].path, path);
        assert_eq!(parsed.segments[1].path.file_name(), Some(first.as_os_str()));
        assert_eq!(parsed.parent().unwrap().path, Path::new("/").join(first));
        assert!(
            parsed
                .segments
                .iter()
                .any(|segment| segment.label.contains('\u{fffd}'))
        );
    }

    #[test]
    fn root_and_dot_only_paths_have_one_safe_crumb() {
        for input in ["/", "///", "", "."] {
            let parsed = BreadcrumbPath::parse(Path::new(input));
            assert_eq!(parsed.len(), 1, "input: {input}");
            assert!(parsed.parent().is_none(), "input: {input}");
            assert!(parsed.segments.iter().all(|segment| {
                !segment.label.is_empty() && !segment.path.as_os_str().is_empty()
            }));
        }

        let root = BreadcrumbPath::parse(Path::new("/"));
        assert_eq!(root.last().unwrap().label, "/");
        assert_eq!(root.last().unwrap().path, Path::new("/"));

        let current = BreadcrumbPath::parse(Path::new(""));
        assert_eq!(current.last().unwrap().label, ".");
        assert_eq!(current.last().unwrap().path, Path::new("."));
    }

    #[test]
    fn repeated_and_trailing_separators_keep_exact_normalised_paths() {
        let parsed = BreadcrumbPath::parse(Path::new("/home//user///docs/"));
        let labels: Vec<&str> = parsed
            .segments
            .iter()
            .map(|item| item.label.as_str())
            .collect();
        assert_eq!(labels, ["/", "home", "user", "docs"]);
        assert!(labels.iter().all(|label| !label.is_empty()));

        let paths: Vec<_> = parsed
            .segments
            .iter()
            .map(|item| item.path.clone())
            .collect();
        assert_eq!(
            paths,
            [
                Path::new("/").to_path_buf(),
                Path::new("/home").to_path_buf(),
                Path::new("/home/user").to_path_buf(),
                Path::new("/home/user/docs").to_path_buf(),
            ]
        );
        assert_eq!(parsed.last().unwrap().path, Path::new("/home/user/docs"));
        assert_eq!(parsed.parent().unwrap().path, Path::new("/home/user"));
    }

    #[test]
    fn relative_repeated_separators_do_not_introduce_empty_crumbs() {
        let parsed = BreadcrumbPath::parse(Path::new("a//b///c/"));
        let labels: Vec<&str> = parsed
            .segments
            .iter()
            .map(|item| item.label.as_str())
            .collect();
        assert_eq!(labels, ["a", "b", "c"]);

        let paths: Vec<_> = parsed
            .segments
            .iter()
            .map(|item| item.path.clone())
            .collect();
        assert_eq!(
            paths,
            [
                Path::new("a").to_path_buf(),
                Path::new("a/b").to_path_buf(),
                Path::new("a/b/c").to_path_buf(),
            ]
        );
    }

    #[test]
    fn parent_is_none_for_empty_and_single_crumb_paths() {
        assert!(BreadcrumbPath::default().parent().is_none());
        assert!(BreadcrumbPath::parse(Path::new("/")).parent().is_none());
        assert!(BreadcrumbPath::parse(Path::new("docs")).parent().is_none());
        let parsed = BreadcrumbPath::parse(Path::new("/docs"));
        assert_eq!(parsed.parent().unwrap().path, Path::new("/"));
    }

    #[cfg(unix)]
    #[test]
    fn non_utf8_with_trailing_separators_stays_exact_in_paths() {
        let raw = OsString::from_vec(vec![b'/', 0xff, b'/', b'/']);
        let parsed = BreadcrumbPath::parse(Path::new(&raw));

        let labels: Vec<&str> = parsed
            .segments
            .iter()
            .map(|item| item.label.as_str())
            .collect();
        assert_eq!(labels, ["/", "\u{fffd}"]);

        let expected = Path::new("/").join(OsString::from_vec(vec![0xff]));
        assert_eq!(parsed.last().unwrap().path, expected);
        assert_eq!(parsed.segments[1].path.as_os_str(), expected.as_os_str());
        assert_eq!(parsed.parent().unwrap().path, Path::new("/"));
    }
}
