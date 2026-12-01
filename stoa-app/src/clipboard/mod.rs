use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, Read};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

use thiserror::Error;
use wl_clipboard_rs::{copy, paste};

pub const URI_LIST_MIME: &str = "text/uri-list";
pub const COPIED_FILES_MIME: &str = "x-special/gnome-copied-files";
pub const KDE_CUT_MIME: &str = "x-kde-cutselection";
pub const KDE_CUT_ALT_MIME: &str = "application/x-kde-cutselection";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operation {
    Copy,
    Cut,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Paste {
    pub operation: Operation,
    pub paths: Vec<PathBuf>,
}

#[derive(Clone, Debug, Default)]
pub struct Clipboard {
    seat: Option<String>,
}

#[derive(Debug, Error)]
pub enum Error {
    #[error("clipboard contains no file paths")]
    NoPaths,
    #[error("clipboard path must be absolute: {0}")]
    NonAbsolutePath(String),
    #[error("clipboard path cannot contain a NUL byte")]
    NulPath,
    #[error("invalid file URI: {0}")]
    InvalidUri(String),
    #[error("remote clipboard host is not supported: {0}")]
    RemoteHost(String),
    #[error("clipboard copy failed")]
    Copy(#[from] copy::Error),
    #[error("clipboard paste failed")]
    PasteFailed(#[from] paste::Error),
    #[error("clipboard read failed")]
    ReadFailed(#[from] io::Error),
}

impl Clipboard {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_seat(seat: impl Into<String>) -> Self {
        Self {
            seat: Some(seat.into()),
        }
    }

    pub fn copy<P: AsRef<OsStr>>(&self, paths: &[P]) -> Result<(), Error> {
        self.set(Operation::Copy, paths)
    }

    pub fn cut<P: AsRef<OsStr>>(&self, paths: &[P]) -> Result<(), Error> {
        self.set(Operation::Cut, paths)
    }

    pub fn paste(&self) -> Result<Paste, Error> {
        let seat = self.paste_seat();
        let (mut reader, _) = paste::get_contents(
            paste::ClipboardType::Regular,
            seat,
            paste::MimeType::Specific(URI_LIST_MIME),
        )?;
        let mut contents = Vec::new();
        reader.read_to_end(&mut contents)?;
        let paths = retain_existing_paths(
            parse_uri_list(&contents)?
                .into_iter()
                .map(PathBuf::from)
                .collect(),
        );
        if paths.is_empty() {
            return Err(Error::NoPaths);
        }
        let operation = read_operation(seat, &paths);
        Ok(Paste { operation, paths })
    }

    fn paste_seat(&self) -> paste::Seat<'_> {
        match &self.seat {
            Some(name) => paste::Seat::Specific(name.as_str()),
            None => paste::Seat::Unspecified,
        }
    }

    fn set<P: AsRef<OsStr>>(&self, operation: Operation, paths: &[P]) -> Result<(), Error> {
        let uri_list = serialize_uri_list(paths)?;
        let mut copied_files = match operation {
            Operation::Copy => b"copy\n".to_vec(),
            Operation::Cut => b"cut\n".to_vec(),
        };
        copied_files.extend_from_slice(&uri_list);
        let cut_hint = match operation {
            Operation::Copy => b"0".to_vec(),
            Operation::Cut => b"1".to_vec(),
        };
        let sources = vec![
            copy::MimeSource {
                source: copy::Source::Bytes(uri_list.into_boxed_slice()),
                mime_type: copy::MimeType::Specific(URI_LIST_MIME.to_owned()),
            },
            copy::MimeSource {
                source: copy::Source::Bytes(copied_files.into_boxed_slice()),
                mime_type: copy::MimeType::Specific(COPIED_FILES_MIME.to_owned()),
            },
            copy::MimeSource {
                source: copy::Source::Bytes(cut_hint.clone().into_boxed_slice()),
                mime_type: copy::MimeType::Specific(KDE_CUT_MIME.to_owned()),
            },
            copy::MimeSource {
                source: copy::Source::Bytes(cut_hint.into_boxed_slice()),
                mime_type: copy::MimeType::Specific(KDE_CUT_ALT_MIME.to_owned()),
            },
        ];
        let mut options = copy::Options::new();
        options.omit_additional_text_mime_types(true);
        if let Some(name) = &self.seat {
            options.seat(copy::Seat::Specific(name.clone()));
        }
        options.copy_multi(sources)?;
        Ok(())
    }
}

pub fn serialize_uri_list<P: AsRef<OsStr>>(paths: &[P]) -> Result<Vec<u8>, Error> {
    if paths.is_empty() {
        return Err(Error::NoPaths);
    }
    let mut seen = BTreeSet::new();
    let mut output = Vec::new();
    for path in paths {
        let path = path.as_ref();
        // Deduplicate on raw bytes so the exact original OsStr is preserved.
        if !seen.insert(path.as_bytes().to_vec()) {
            continue;
        }
        output.extend_from_slice(&encode_path(path)?);
        output.push(b'\n');
    }
    Ok(output)
}

pub fn parse_uri_list(contents: &[u8]) -> Result<Vec<OsString>, Error> {
    let mut paths = Vec::new();
    let mut seen = BTreeSet::new();
    for line in contents.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line.is_empty() || line[0] == b'#' {
            continue;
        }
        let path = parse_file_uri(line)?;
        let bytes = path.as_bytes();
        // A filesystem root has no file name to paste into, and repeated URIs
        // would queue duplicate operations. Keep the first exact byte string.
        let is_root = bytes.len() == 1 && bytes[0] == b'/';
        if bytes.is_empty() || is_root || !seen.insert(bytes.to_vec()) {
            continue;
        }
        paths.push(path);
    }
    if paths.is_empty() {
        Err(Error::NoPaths)
    } else {
        Ok(paths)
    }
}

fn read_mime(seat: paste::Seat<'_>, mime: &str) -> Option<Vec<u8>> {
    match paste::get_contents(
        paste::ClipboardType::Regular,
        seat,
        paste::MimeType::Specific(mime),
    ) {
        Ok((mut reader, _)) => {
            let mut data = Vec::new();
            reader.read_to_end(&mut data).ok()?;
            Some(data)
        }
        Err(_) => None,
    }
}

fn retain_existing_paths(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = BTreeSet::new();
    paths
        .into_iter()
        .filter(|path| {
            seen.insert(path.as_os_str().as_bytes().to_vec()) && fs::symlink_metadata(path).is_ok()
        })
        .collect()
}

fn first_line(data: &[u8]) -> &[u8] {
    let line = data.split(|byte| *byte == b'\n').next().unwrap_or(&[]);
    line.strip_suffix(b"\r").unwrap_or(line)
}

fn parse_action(data: &[u8]) -> Option<Operation> {
    let action = first_line(data);
    if action.eq_ignore_ascii_case(&b"cut"[..]) {
        Some(Operation::Cut)
    } else if action.eq_ignore_ascii_case(&b"copy"[..]) {
        Some(Operation::Copy)
    } else {
        None
    }
}

fn parse_cut_hint(data: &[u8]) -> Option<Operation> {
    match first_line(data) {
        [b'1'] => Some(Operation::Cut),
        [b'0'] => Some(Operation::Copy),
        _ => None,
    }
}

fn choose_operation(signals: impl IntoIterator<Item = Operation>) -> Operation {
    let mut cut = false;
    let mut copy = false;
    for signal in signals {
        match signal {
            Operation::Cut => cut = true,
            Operation::Copy => copy = true,
        }
    }
    // A conflicting or missing hint must never turn a copy into a move.
    if cut && !copy {
        Operation::Cut
    } else {
        Operation::Copy
    }
}

fn path_set<T: AsRef<OsStr>>(paths: &[T]) -> BTreeSet<Vec<u8>> {
    paths
        .iter()
        .map(|path| path.as_ref().as_bytes().to_vec())
        .collect()
}

fn retained_paths_match(data: &[u8], expected: &[PathBuf]) -> bool {
    let uris = data
        .iter()
        .position(|byte| *byte == b'\n')
        .map_or(&[][..], |index| &data[index + 1..]);
    match parse_uri_list(uris) {
        Ok(paths) => path_set(&paths) == path_set(expected),
        Err(_) => false,
    }
}

fn read_operation(seat: paste::Seat<'_>, expected_paths: &[PathBuf]) -> Operation {
    let mut signals = Vec::new();
    if let Some(data) = read_mime(seat, COPIED_FILES_MIME) {
        // The action and its URIs come from one selection: ignore an action
        // left behind by a different clipboard owner.
        if retained_paths_match(&data, expected_paths) {
            signals.extend(parse_action(&data));
        }
    }
    for mime in [KDE_CUT_MIME, KDE_CUT_ALT_MIME] {
        if let Some(data) = read_mime(seat, mime) {
            signals.extend(parse_cut_hint(&data));
        }
    }
    choose_operation(signals)
}

fn encode_path(path: &OsStr) -> Result<Vec<u8>, Error> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let bytes = path.as_bytes();
    if bytes.contains(&0) {
        return Err(Error::NulPath);
    }
    if !bytes.starts_with(b"/") {
        return Err(Error::NonAbsolutePath(display_bytes(bytes)));
    }
    let mut encoded = Vec::with_capacity(bytes.len() + 7);
    encoded.extend_from_slice(b"file://");
    for &byte in bytes {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'-' | b'.' | b'_' | b'~') {
            encoded.push(byte);
        } else {
            encoded.push(b'%');
            encoded.push(HEX[(byte >> 4) as usize]);
            encoded.push(HEX[(byte & 0x0f) as usize]);
        }
    }
    Ok(encoded)
}

fn parse_file_uri(uri: &[u8]) -> Result<OsString, Error> {
    let Some(rest) = strip_scheme(uri) else {
        return Err(invalid_uri(uri));
    };
    let path = if let Some(after_authority) = rest.strip_prefix(b"//") {
        let authority_end = after_authority
            .iter()
            .position(|byte| *byte == b'/')
            .unwrap_or(after_authority.len());
        let host = percent_decode(&after_authority[..authority_end])?;
        if !host.is_empty() && !host.as_slice().eq_ignore_ascii_case(&b"localhost"[..]) {
            return Err(Error::RemoteHost(display_bytes(&host)));
        }
        &after_authority[authority_end..]
    } else {
        rest
    };
    if !path.starts_with(b"/") {
        return Err(invalid_uri(uri));
    }
    let decoded = percent_decode(path)?;
    if decoded.contains(&0) {
        return Err(Error::NulPath);
    }
    Ok(OsString::from_vec(decoded))
}

fn strip_scheme(uri: &[u8]) -> Option<&[u8]> {
    const SCHEME: &[u8] = b"file:";
    if uri.len() >= SCHEME.len() && uri[..SCHEME.len()].eq_ignore_ascii_case(SCHEME) {
        Some(&uri[SCHEME.len()..])
    } else {
        None
    }
}

fn percent_decode(input: &[u8]) -> Result<Vec<u8>, Error> {
    let mut decoded = Vec::with_capacity(input.len());
    let mut index = 0;
    while index < input.len() {
        if input[index] == b'%' {
            let high = input.get(index + 1).copied().and_then(hex_value);
            let low = input.get(index + 2).copied().and_then(hex_value);
            match (high, low) {
                (Some(high), Some(low)) => {
                    decoded.push((high << 4) | low);
                    index += 3;
                }
                _ => return Err(invalid_uri(input)),
            }
        } else {
            decoded.push(input[index]);
            index += 1;
        }
    }
    Ok(decoded)
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

fn display_bytes(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn invalid_uri(bytes: &[u8]) -> Error {
    Error::InvalidUri(display_bytes(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStringExt;

    fn os(bytes: &[u8]) -> OsString {
        OsString::from_vec(bytes.to_vec())
    }

    #[test]
    fn encodes_and_decodes_non_utf8_paths() {
        let path = os(b"/tmp/\xff name#1");
        let encoded = serialize_uri_list(std::slice::from_ref(&path)).unwrap();
        assert_eq!(encoded.as_slice(), &b"file:///tmp/%FF%20name%231\n"[..]);
        assert_eq!(parse_uri_list(&encoded).unwrap(), vec![path]);
    }

    #[test]
    fn accepts_localhost_and_rejects_remote_hosts() {
        let paths = parse_uri_list(b"file://localhost/tmp/a\nfile:///tmp/b\n").unwrap();
        assert_eq!(paths, vec![os(b"/tmp/a"), os(b"/tmp/b")]);
        assert!(matches!(
            parse_uri_list(b"file://remote/tmp/a\n"),
            Err(Error::RemoteHost(_))
        ));
    }

    #[test]
    fn skips_blank_lines_and_comments() {
        let paths = parse_uri_list(b"# comment\r\n\r\nfile:///tmp/a\r\n").unwrap();
        assert_eq!(paths, vec![os(b"/tmp/a")]);
    }

    #[test]
    fn rejects_malformed_escapes() {
        assert!(matches!(
            parse_uri_list(b"file:///tmp/%zz\n"),
            Err(Error::InvalidUri(_))
        ));
    }

    #[test]
    fn rejects_empty_selection_and_empty_entries() {
        let empty: [OsString; 0] = [];
        assert!(matches!(serialize_uri_list(&empty), Err(Error::NoPaths)));
        assert!(matches!(
            serialize_uri_list(std::slice::from_ref(&os(b""))),
            Err(Error::NonAbsolutePath(_))
        ));
    }

    #[test]
    fn deduplicates_entries_by_exact_bytes() {
        let paths = [os(b"/tmp/a"), os(b"/tmp/a"), os(b"/tmp/\xff")];
        let encoded = serialize_uri_list(&paths).unwrap();
        assert_eq!(encoded.as_slice(), &b"file:///tmp/a\nfile:///tmp/%FF\n"[..]);

        let parsed =
            parse_uri_list(b"file:///tmp/a\nfile://localhost/tmp/a\nfile:///tmp/a\r\n").unwrap();
        assert_eq!(parsed, vec![os(b"/tmp/a")]);
    }

    #[test]
    fn skips_roots_and_reports_when_nothing_is_left() {
        assert!(matches!(parse_uri_list(b"file:///\n"), Err(Error::NoPaths)));
        assert_eq!(
            parse_uri_list(b"file:///\nfile:///tmp/a\n").unwrap(),
            vec![os(b"/tmp/a")]
        );
    }

    #[test]
    fn drops_stale_and_duplicate_paths_without_rewriting_them() {
        use std::time::{SystemTime, UNIX_EPOCH};

        let root = std::env::temp_dir().join(format!(
            "stoa-clipboard-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let live = root.join(os(b"live\xff.txt"));
        let gone = root.join("gone.txt");
        fs::write(&live, b"data").unwrap();
        let kept = retain_existing_paths(vec![
            PathBuf::from(&live),
            PathBuf::from(&live),
            PathBuf::from(&gone),
        ]);
        fs::remove_dir_all(&root).ok();
        assert_eq!(kept, vec![live]);
    }

    #[test]
    fn parses_only_exact_operation_hints() {
        assert_eq!(parse_action(b"CuT\r\nrest"), Some(Operation::Cut));
        assert_eq!(parse_action(b"copy\n"), Some(Operation::Copy));
        assert_eq!(parse_action(b"cut selection\n"), None);
        assert_eq!(parse_cut_hint(b"1\n"), Some(Operation::Cut));
        assert_eq!(parse_cut_hint(b"0\r\n"), Some(Operation::Copy));
        assert_eq!(parse_cut_hint(b"1junk\n"), None);
    }

    #[test]
    fn conflicting_or_stale_modes_default_to_copy() {
        let expected = vec![PathBuf::from("/tmp/a")];
        assert_eq!(
            choose_operation(std::iter::empty::<Operation>()),
            Operation::Copy
        );
        assert_eq!(choose_operation([Operation::Cut]), Operation::Cut);
        assert_eq!(
            choose_operation([Operation::Cut, Operation::Copy]),
            Operation::Copy
        );
        assert!(retained_paths_match(b"cut\nfile:///tmp/a\r\n", &expected));
        assert!(!retained_paths_match(
            b"cut\nfile:///tmp/stale\n",
            &expected
        ));
        assert!(!retained_paths_match(b"cut\n", &expected));
    }
}
