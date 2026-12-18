//! Percent-encoded paths for TOML string fields.
//!
//! Config files must round-trip exact `PathBuf`s, including non-UTF-8 names, so
//! paths are stored as printable ASCII instead of going through
//! `to_string_lossy`. One implementation is shared by pinned folders and
//! per-folder sort preferences.

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

pub fn encode(path: &Path) -> String {
    path.as_os_str()
        .as_bytes()
        .iter()
        .map(|&byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'_' | b'-' | b'~') {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

/// A `file://` URI for a local path, percent-encoded with the same rules as
/// stored paths. Non-UTF-8 bytes survive as uppercase escapes.
pub fn file_uri(path: &Path) -> String {
    format!("file://{}", encode(path))
}

pub fn decode(encoded: &str) -> Option<PathBuf> {
    let bytes = encoded.as_bytes();
    let mut path = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = std::str::from_utf8(bytes.get(index + 1..index + 3)?).ok()?;
            path.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            path.push(bytes[index]);
            index += 1;
        }
    }
    Some(PathBuf::from(OsString::from_vec(path)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_round_trip_exactly() {
        let path = PathBuf::from(OsString::from_vec(vec![
            b'/', b't', b'm', b'p', b'/', b'n', b'o', b't', b'e', 0xff, b'.', b't', b'x', b't',
        ]));
        assert_eq!(decode(&encode(&path)), Some(path));
    }

    #[test]
    fn encoded_paths_stay_ascii() {
        let encoded = encode(Path::new("/tmp/100% real\ntext"));
        assert!(encoded.is_ascii());
        assert_eq!(
            decode(&encoded),
            Some(PathBuf::from("/tmp/100% real\ntext"))
        );
    }
}
