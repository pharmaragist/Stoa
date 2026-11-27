use std::path::{Component, Path, PathBuf};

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
        let mut segments = Vec::new();
        let mut accumulated = PathBuf::new();

        for component in path.components() {
            match component {
                Component::RootDir => {
                    accumulated.push(std::path::MAIN_SEPARATOR.to_string());
                    segments.push(BreadcrumbSegment {
                        label: std::path::MAIN_SEPARATOR.to_string(),
                        path: accumulated.clone(),
                    });
                }
                Component::CurDir => {
                    accumulated.push(".");
                    segments.push(BreadcrumbSegment {
                        label: ".".into(),
                        path: accumulated.clone(),
                    });
                }
                Component::ParentDir => {
                    accumulated.push("..");
                    segments.push(BreadcrumbSegment {
                        label: "..".into(),
                        path: accumulated.clone(),
                    });
                }
                Component::Normal(name) => {
                    accumulated.push(name);
                    segments.push(BreadcrumbSegment {
                        label: name.to_string_lossy().into_owned(),
                        path: accumulated.clone(),
                    });
                }
                Component::Prefix(prefix) => {
                    accumulated.push(prefix.as_os_str());
                    segments.push(BreadcrumbSegment {
                        label: prefix.as_os_str().to_string_lossy().into_owned(),
                        path: accumulated.clone(),
                    });
                }
            }
        }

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
        if self.segments.len() < 2 {
            return None;
        }
        self.segments.get(self.segments.len() - 2)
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
}
