use std::borrow::Cow;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::ops::Deref;
use std::path::{Component, Path, PathBuf};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LocationBar {
    open: bool,
    text: String,
    exact: Option<OsString>,
}

impl LocationBar {
    pub fn open(&mut self, current: &Path) {
        self.open = true;
        self.text = current.to_string_lossy().into_owned();
        self.exact = Some(current.as_os_str().to_os_string());
    }

    pub fn close(&mut self) {
        self.open = false;
        self.text.clear();
        self.exact = None;
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn text(&self) -> LocationText<'_> {
        LocationText {
            text: &self.text,
            exact: self.exact.as_deref(),
        }
    }

    pub fn set_text(&mut self, text: impl Into<String>) {
        let text = text.into();
        if text != self.text {
            self.exact = None;
        }
        self.text = text;
    }

    pub fn set_text_os(&mut self, text: impl Into<OsString>) {
        let text = text.into();
        self.text = text.to_string_lossy().into_owned();
        self.exact = Some(text);
    }

    pub fn resolve(&self, base: &Path, home: Option<&Path>) -> Option<PathBuf> {
        resolve_location(self.text(), base, home)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct LocationText<'a> {
    text: &'a str,
    exact: Option<&'a OsStr>,
}

impl<'a> LocationText<'a> {
    pub fn as_str(&self) -> &'a str {
        self.text
    }
}

impl Deref for LocationText<'_> {
    type Target = str;

    fn deref(&self) -> &str {
        self.text
    }
}

impl fmt::Display for LocationText<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.text)
    }
}

impl AsRef<OsStr> for LocationText<'_> {
    fn as_ref(&self) -> &OsStr {
        self.exact.unwrap_or_else(|| OsStr::new(self.text))
    }
}

impl PartialEq<&str> for LocationText<'_> {
    fn eq(&self, other: &&str) -> bool {
        self.text == *other
    }
}

impl PartialEq<str> for LocationText<'_> {
    fn eq(&self, other: &str) -> bool {
        self.text == other
    }
}

pub fn resolve_location(
    input: impl AsRef<OsStr>,
    base: &Path,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let trimmed = trim_input(input.as_ref());
    let trimmed: &OsStr = trimmed.as_ref();
    if trimmed.is_empty() {
        return Some(base.to_path_buf());
    }

    let path = Path::new(trimmed);
    let entered = match path.strip_prefix("~") {
        Ok(rest) => home?.join(rest),
        Err(_) => path.to_path_buf(),
    };

    let joined = if entered.is_absolute() {
        entered
    } else {
        base.join(entered)
    };

    Some(normalize(&joined))
}

fn trim_input(input: &OsStr) -> Cow<'_, OsStr> {
    if let Some(text) = input.to_str() {
        return Cow::Borrowed(OsStr::new(text.trim()));
    }
    trim_non_utf8(input)
}

#[cfg(unix)]
fn trim_non_utf8(input: &OsStr) -> Cow<'_, OsStr> {
    use std::os::unix::ffi::OsStrExt;

    let bytes = input.as_bytes();
    let start = bytes
        .iter()
        .position(|byte| !byte.is_ascii_whitespace())
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|byte| !byte.is_ascii_whitespace())
        .map_or(start, |index| index + 1);
    Cow::Borrowed(OsStr::from_bytes(&bytes[start..end]))
}

#[cfg(not(unix))]
fn trim_non_utf8(input: &OsStr) -> Cow<'_, OsStr> {
    Cow::Owned(OsString::from(input.to_string_lossy().trim()))
}

fn normalize(path: &Path) -> PathBuf {
    let mut parts: Vec<Component<'_>> = Vec::new();

    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(parts.last(), Some(Component::Normal(_))) {
                    parts.pop();
                } else if !matches!(
                    parts.last(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    parts.push(component);
                }
            }
            Component::RootDir | Component::Prefix(_) | Component::Normal(_) => {
                parts.push(component);
            }
        }
    }

    if parts.is_empty() {
        return PathBuf::from(".");
    }

    let mut result = PathBuf::new();
    for part in parts {
        result.push(part.as_os_str());
    }
    result
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::{Path, PathBuf};

    #[cfg(unix)]
    use std::os::unix::ffi::OsStringExt;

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
            Some(Path::new("/home/user/downloads").to_path_buf())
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

    #[test]
    fn keeps_leading_parent_on_relative_base() {
        assert_eq!(
            resolve_location("../other", Path::new("."), None),
            Some(PathBuf::from("../other"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn resolves_raw_os_input_exactly() {
        let name = OsString::from_vec(vec![b'd', b'o', b'w', b'n', 0xff]);
        let input = OsString::from_vec(vec![b' ', b'.', b'/', b'd', b'o', b'w', b'n', 0xff, b' ']);
        assert_eq!(
            resolve_location(input.as_os_str(), Path::new("/home/user"), None),
            Some(Path::new("/home/user").join(PathBuf::from(name)))
        );

        let absolute = OsString::from_vec(vec![b'/', b't', b'm', b'p', b'/', 0xfe]);
        assert_eq!(
            resolve_location(absolute.as_os_str(), Path::new("/home"), None),
            Some(PathBuf::from(absolute))
        );
    }

    #[cfg(unix)]
    #[test]
    fn bar_resolves_unchanged_text_from_exact_current_path() {
        let raw = OsString::from_vec(vec![b'/', b'h', b'o', b'm', b'e', b'/', 0xff]);
        let current = PathBuf::from(raw);
        let mut bar = LocationBar::default();
        bar.open(&current);
        assert!(bar.text().as_str().contains('\u{fffd}'));
        bar.set_text(bar.text().as_str().to_string());
        assert_eq!(bar.resolve(Path::new("/"), None), Some(current.clone()));
        assert_eq!(
            resolve_location(bar.text(), Path::new("/"), None),
            Some(current)
        );
    }

    #[cfg(unix)]
    #[test]
    fn editing_text_replaces_exact_path_with_typed_path() {
        let current = PathBuf::from(OsString::from_vec(vec![
            b'/', b'h', b'o', b'm', b'e', b'/', 0xff,
        ]));
        let mut bar = LocationBar::default();
        bar.open(&current);
        bar.set_text("/tmp");
        assert_eq!(
            bar.resolve(Path::new("/home"), None),
            Some(PathBuf::from("/tmp"))
        );
    }

    #[cfg(unix)]
    #[test]
    fn os_text_is_lossy_only_for_display() {
        let raw = OsString::from_vec(vec![b'/', b't', b'm', b'p', b'/', 0x80]);
        let mut bar = LocationBar::default();
        bar.set_text_os(raw.clone());
        assert!(bar.text().as_str().contains('\u{fffd}'));
        assert_eq!(
            resolve_location(bar.text(), Path::new("/"), None),
            Some(PathBuf::from(raw))
        );
    }
}
