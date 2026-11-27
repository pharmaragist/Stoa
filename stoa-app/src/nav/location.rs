use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocationBar {
    open: bool,
    text: String,
}

impl LocationBar {
    pub fn open(&mut self, current: &Path) {
        self.open = true;
        self.text = current.to_string_lossy().into_owned();
    }

    pub fn close(&mut self) {
        self.open = false;
        self.text.clear();
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        self.text = text.into();
    }
}

pub fn resolve_location(input: &str, base: &Path, home: Option<&Path>) -> Option<PathBuf> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Some(base.to_path_buf());
    }

    let entered = if trimmed == "~" {
        home?.to_path_buf()
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        home?.join(rest)
    } else {
        PathBuf::from(trimmed)
    };

    let joined = if entered.is_absolute() {
        entered
    } else {
        base.join(entered)
    };

    Some(normalize(&joined))
}

fn normalize(path: &Path) -> PathBuf {
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir => result.push(std::path::MAIN_SEPARATOR.to_string()),
            Component::CurDir => {}
            Component::ParentDir => {
                result.pop();
            }
            Component::Normal(name) => result.push(name),
            Component::Prefix(prefix) => result.push(prefix.as_os_str()),
        }
    }
    if result.as_os_str().is_empty() {
        result.push(".");
    }
    result
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::{LocationBar, resolve_location};

    #[test]
    fn bar_tracks_open_state_and_text() {
        let mut bar = LocationBar::default();
        assert!(!bar.is_open());
        bar.open(Path::new("/home/user"));
        assert!(bar.is_open());
        assert_eq!(bar.text(), "/home/user");
        bar.set_text("/tmp");
        assert_eq!(bar.text(), "/tmp");
        bar.close();
        assert!(!bar.is_open());
        assert_eq!(bar.text(), "");
    }

    #[test]
    fn resolves_absolute_and_relative_locations() {
        let base = Path::new("/home/user/docs");
        assert_eq!(
            resolve_location("/var/tmp", base, None),
            Some(Path::new("/var/tmp").to_path_buf())
        );
        assert_eq!(
            resolve_location("photos", base, None),
            Some(Path::new("/home/user/docs/photos").to_path_buf())
        );
        assert_eq!(
            resolve_location("  ../downloads  ", base, None),
            Some(Path::new("/home/user/docs/downloads").to_path_buf())
        );
    }

    #[test]
    fn resolves_home_and_empty_input() {
        let base = Path::new("/home/user/docs");
        let home = Path::new("/home/user");
        assert_eq!(
            resolve_location("~", base, Some(home)),
            Some(home.to_path_buf())
        );
        assert_eq!(
            resolve_location("~/Music", base, Some(home)),
            Some(Path::new("/home/user/Music").to_path_buf())
        );
        assert_eq!(
            resolve_location("", base, Some(home)),
            Some(base.to_path_buf())
        );
        assert_eq!(resolve_location("~", base, None), None);
        assert_eq!(resolve_location("~/Music", base, None), None);
    }

    #[test]
    fn normalizes_dot_segments_and_root_parent() {
        let base = Path::new("/home/user/docs");
        assert_eq!(
            resolve_location("./a/./b", base, None),
            Some(Path::new("/home/user/docs/a/b").to_path_buf())
        );
        assert_eq!(
            resolve_location("../../../../..", base, None),
            Some(Path::new("/").to_path_buf())
        );
    }
}
