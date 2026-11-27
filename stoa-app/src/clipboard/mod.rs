use std::ffi::{OsStr, OsString};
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
        let operation = read_operation(seat);
        let paths = parse_uri_list(&contents)?
            .into_iter()
            .map(PathBuf::from)
            .collect();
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
    let mut output = Vec::new();
    for path in paths {
        output.extend_from_slice(&encode_path(path.as_ref())?);
        output.push(b'\n');
    }
    Ok(output)
}

pub fn parse_uri_list(contents: &[u8]) -> Result<Vec<OsString>, Error> {
    let mut paths = Vec::new();
    for line in contents.split(|byte| *byte == b'\n') {
        let line = line.strip_suffix(&[b'\r'][..]).unwrap_or(line);
        if line.is_empty() || line[0] == b'#' {
            continue;
        }
        paths.push(parse_file_uri(line)?);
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

fn read_operation(seat: paste::Seat<'_>) -> Operation {
    if let Some(data) = read_mime(seat, COPIED_FILES_MIME) {
        let action = data.split(|byte| *byte == b'\n').next().unwrap_or(&[]);
        let action = action.strip_suffix(&[b'\r'][..]).unwrap_or(action);
        if action.eq_ignore_ascii_case(&b"cut"[..]) {
            return Operation::Cut;
        }
        if action.eq_ignore_ascii_case(&b"copy"[..]) {
            return Operation::Copy;
        }
    }
    for mime in [KDE_CUT_MIME, KDE_CUT_ALT_MIME] {
        if read_mime(seat, mime).and_then(|data| data.first().copied()) == Some(b'1') {
            return Operation::Cut;
        }
    }
    Operation::Copy
}

fn encode_path(path: &OsStr) -> Result<Vec<u8>, Error> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let bytes = path.as_bytes();
    if bytes.contains(&0) {
        return Err(Error::NulPath);
    }
    if !bytes.starts_with(&[b'/'][..]) {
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
    if !path.starts_with(&[b'/'][..]) {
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
        let encoded = serialize_uri_list(&[path.clone()]).unwrap();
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
}
