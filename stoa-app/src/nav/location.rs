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

    let path = strip_file_scheme(trimmed);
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

fn strip_file_scheme(input: &OsStr) -> &Path {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        if let Some(rest) = input.as_bytes().strip_prefix(b"file://") {
            let trimmed = rest.strip_prefix(b"localhost").unwrap_or(rest);
            if trimmed.starts_with(b"/") {
                return Path::new(OsStr::from_bytes(trimmed));
            }
        }
    }
    #[cfg(not(unix))]
    if let Some(s) = input.to_str()
        && let Some(rest) = s.strip_prefix("file://")
    {
        let trimmed = rest.strip_prefix("localhost").unwrap_or(rest);
        if trimmed.starts_with('/') {
            return Path::new(trimmed);
        }
    }
    Path::new(input)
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
