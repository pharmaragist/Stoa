use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;

use stoa_core::api::Entry;

/// The trimmed, lowercased query and its KMP failure table.
///
/// Keeping the folded needle once per filter pass avoids re-lowercasing the
/// query for every entry. The table lets the matcher stream a name's folded
/// bytes instead of allocating a second, potentially very large, string.
struct Needle {
    bytes: Vec<u8>,
    prefix: Vec<usize>,
}

impl Needle {
    fn new(query: &str) -> Self {
        let bytes = query.trim().to_lowercase().into_bytes();
        let mut prefix = vec![0; bytes.len()];
        let mut matched = 0usize;
        for index in 1..bytes.len() {
            while matched > 0 && bytes[index] != bytes[matched] {
                matched = prefix[matched - 1];
            }
            if bytes[index] == bytes[matched] {
                matched += 1;
            }
            prefix[index] = matched;
        }
        Self { bytes, prefix }
    }

    fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Feeds one byte of folded text; true means the needle just matched.
    fn push(&self, byte: u8, state: &mut usize) -> bool {
        if *state == self.bytes.len() {
            return true;
        }
        while *state > 0 && byte != self.bytes[*state] {
            *state = self.prefix[*state - 1];
        }
        if byte == self.bytes[*state] {
            *state += 1;
        }
        *state == self.bytes.len()
    }
}

/// Mirrors `str::to_lowercase` one character at a time, without a heap buffer.
fn push_folded_char(ch: char, needle: &Needle, state: &mut usize) -> bool {
    let mut buffer = [0u8; 4];
    for folded in ch.to_lowercase() {
        for byte in folded.encode_utf8(&mut buffer).as_bytes() {
            if needle.push(*byte, state) {
                return true;
            }
        }
    }
    false
}

/// Matches against the same stream `OsStr::to_string_lossy` would produce:
/// valid UTF-8 is lowercased as-is, each invalid sequence becomes U+FFFD.
fn contains_in_name(name: &OsStr, needle: &Needle) -> bool {
    let mut bytes = name.as_bytes();
    let mut state = 0usize;
    loop {
        match std::str::from_utf8(bytes) {
            Ok(text) => {
                return text
                    .chars()
                    .any(|ch| push_folded_char(ch, needle, &mut state));
            }
            Err(error) => {
                let valid = error.valid_up_to();
                if let Some(prefix) = bytes.get(..valid)
                    && let Ok(text) = std::str::from_utf8(prefix)
                    && text
                        .chars()
                        .any(|ch| push_folded_char(ch, needle, &mut state))
                {
                    return true;
                }
                if push_folded_char('\u{FFFD}', needle, &mut state) {
                    return true;
                }
                match error.error_len() {
                    Some(len) if len > 0 => {
                        match valid.checked_add(len).and_then(|end| bytes.get(end..)) {
                            Some(rest) => bytes = rest,
                            None => return false,
                        }
                    }
                    _ => return false,
                }
            }
        }
    }
}

#[cfg(test)]
pub fn matches(entry: &Entry, query: &str) -> bool {
    let needle = Needle::new(query);
    if needle.is_empty() {
        return true;
    }
    contains_in_name(&entry.name, &needle)
}

pub fn filter_entries(entries: &[Entry], query: &str) -> Vec<Entry> {
    let needle = Needle::new(query);
    if needle.is_empty() {
        return entries.to_vec();
    }
    entries
        .iter()
        .filter(|entry| contains_in_name(&entry.name, &needle))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    use std::path::PathBuf;

    use stoa_core::api::{Entry, EntryKind};

    use super::{filter_entries, matches};

    fn entry(name: &str, id: u64) -> Entry {
        Entry {
            id,
            name: OsString::from(name),
            path: PathBuf::from(name),
            kind: EntryKind::File,
            link_target: None,
            size: 0,
            modified: 0,
            created: 0,
            accessed: 0,
        }
    }

    fn raw_entry(bytes: &[u8], id: u64) -> Entry {
        let name = OsString::from_vec(bytes.to_vec());
        Entry {
            id,
            path: PathBuf::from(name.clone()),
            name,
            kind: EntryKind::File,
            link_target: None,
            size: 0,
            modified: 0,
            created: 0,
            accessed: 0,
        }
    }

    #[test]
    fn empty_query_matches_everything() {
        let entries = vec![entry("notes.txt", 1), entry("photos", 2)];
        assert_eq!(filter_entries(&entries, ""), entries);
        assert_eq!(filter_entries(&entries, "   "), entries);
    }

    #[test]
    fn unicode_whitespace_only_query_matches_everything() {
        let entries = vec![entry("notes.txt", 1), entry("photos", 2)];
        assert_eq!(filter_entries(&entries, "\u{2003}\n\u{3000}"), entries);
        assert!(matches(&entries[0], "\u{00a0}"));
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

    #[test]
    fn lowercase_expansions_match_across_character_boundaries() {
        let dotted = entry("\u{0130}", 1); // LATIN CAPITAL LETTER I WITH DOT ABOVE
        assert!(matches(&dotted, "i"));
        assert!(matches(&dotted, "i\u{0307}"));
        assert!(matches(&entry("i\u{0307}", 2), "\u{0130}"));
        assert!(!matches(&entry("i", 3), "\u{0130}"));
    }

    #[test]
    fn greek_sigma_folding_stays_character_wise() {
        assert!(matches(&entry("\u{03a3}", 1), "\u{03c3}")); // capital sigma -> sigma
        assert!(matches(&entry("\u{03a3}", 2), "\u{03a3}"));
        assert!(!matches(&entry("\u{03c2}", 3), "\u{03c3}")); // final sigma is not normalized
    }

    #[test]
    fn invalid_bytes_match_through_lossy_replacement() {
        let raw = raw_entry(b"note\xFFs.txt", 1);
        assert!(matches(&raw, "s.txt"));
        assert!(matches(&raw, "note\u{FFFD}s"));
        assert!(matches(&raw, "\u{FFFD}"));
        assert!(!matches(&raw, "notes"));
    }

    #[test]
    fn incomplete_utf8_tail_is_one_lossy_replacement() {
        let raw = raw_entry(b"abc\xE2\x82", 1);
        assert!(matches(&raw, "abc"));
        assert!(matches(&raw, "\u{FFFD}"));
        assert!(matches(&raw, "abc\u{FFFD}"));
        assert!(!matches(&raw, "abcd"));
    }

    #[test]
    fn valid_multibyte_bytes_next_to_invalid_bytes_still_match() {
        let raw = raw_entry(b"\xC3\xA9\xFFz", 1); // "é\u{FFFD}z"
        assert!(matches(&raw, "\u{00c9}")); // É folds to é
        assert!(matches(&raw, "\u{FFFD}z"));
        assert!(matches(&raw, "\u{00e9}\u{FFFD}z"));
    }

    #[test]
    fn overlap_and_repetition_do_not_break_matching() {
        let repeated = entry("aaaaab", 1);
        assert!(matches(&repeated, "aaab"));
        assert!(!matches(&repeated, "aaaaaab"));

        let long_name = entry(&"a".repeat(20_000), 2);
        assert!(matches(&long_name, &"a".repeat(1_000)));
        assert!(!matches(&long_name, &format!("{}b", "a".repeat(1_000))));
    }

    #[test]
    fn filtering_a_long_query_with_many_entries_preserves_order() {
        let long_name = format!("{}lpha", "A".repeat(1_000));
        let entries = vec![
            entry(&long_name, 1),
            raw_entry(b"b\xFFta", 2),
            entry("gamma", 3),
        ];
        let query = format!("{}LPHA", "a".repeat(1_000));
        let filtered = filter_entries(&entries, &query);
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].id, 1);

        let replacements = filter_entries(&entries, "\u{FFFD}");
        assert_eq!(replacements, vec![entries[1].clone()]);
    }

    #[test]
    fn agrees_with_lossy_lowercase_substring_reference() {
        let cases = vec![
            (entry("Notes.TXT", 1), "TES"),
            (entry("\u{0130}", 2), "i\u{0307}"),
            (entry("\u{03a3}", 3), "\u{03c3}"),
            (entry("plain", 4), "   "),
            (raw_entry(b"note\xFFs.txt", 5), "note\u{FFFD}s"),
            (raw_entry(b"abc\xE2\x82", 6), "abc\u{FFFD}"),
            (raw_entry(b"\xFF\xFE", 7), "\u{FFFD}\u{FFFD}"),
        ];
        for (item, query) in cases {
            let needle = query.trim().to_lowercase();
            let expected = item.name.to_string_lossy().to_lowercase().contains(&needle);
            assert_eq!(matches(&item, query), expected, "query {query:?}");
        }
    }
}
