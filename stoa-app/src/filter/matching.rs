use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use stoa_core::api::Entry;

fn contains_folded(text: &str, needle: &str) -> bool {
    text.to_lowercase().contains(needle)
}

fn contains_in_name(name: &OsStr, needle: &str) -> bool {
    if contains_folded(&name.to_string_lossy(), needle) {
        return true;
    }
    let mut bytes = name.as_bytes();
    loop {
        match std::str::from_utf8(bytes) {
            Ok(text) => return contains_folded(text, needle),
            Err(error) => {
                let valid = error.valid_up_to();
                if valid > 0 {
                    let text = std::str::from_utf8(&bytes[..valid]).expect("valid utf-8 prefix");
                    if contains_folded(text, needle) {
                        return true;
                    }
                }
                match error.error_len() {
                    Some(len) => bytes = &bytes[valid + len..],
                    None => return false,
                }
            }
        }
    }
}

pub fn matches(entry: &Entry, query: &str) -> bool {
    let needle = query.trim().to_lowercase();
    if needle.is_empty() {
        return true;
    }
    contains_in_name(&entry.name, &needle)
}

pub fn filter_entries(entries: &[Entry], query: &str) -> Vec<Entry> {
    entries
        .iter()
        .filter(|entry| matches(entry, query))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::path::PathBuf;

    use stoa_core::api::{Entry, EntryKind};

    use super::{filter_entries, matches};

    fn entry(name: &str, id: u64) -> Entry {
        Entry {
            id,
            name: OsString::from(name),
            path: PathBuf::from(name),
            kind: EntryKind::File,
            size: 0,
            modified: 0,
        }
    }

    #[test]
    fn empty_query_matches_everything() {
        let entries = vec![entry("notes.txt", 1), entry("photos", 2)];
        assert_eq!(filter_entries(&entries, ""), entries);
        assert_eq!(filter_entries(&entries, "   "), entries);
    }

    #[test]
    fn matching_is_case_insensitive_substring() {
        let notes = entry("Notes.TXT", 1);
        assert!(matches(&notes, "notes"));
        assert!(matches(&notes, "TES"));
        assert!(!matches(&notes, "pdf"));
        let filtered = filter_entries(&[notes.clone(), entry("report.pdf", 2)], "notes");
        assert_eq!(filtered, [notes]);
    }
}
