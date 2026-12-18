// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! Game folders as text. The list of games set up is JSON, so a folder is kept there as a string; one whose name is not
//! UTF-8 (a game unpacked from an archive with old file names) keeps its bytes as private characters: byte 0x80..0xFF
//! is U+F780..U+F7FF. A name that really has such a character has its bytes written the same way, so every path comes
//! back as it was. A UTF-8 path is its own text, as in the lists 1.x wrote.

use std::path::{Path, PathBuf};

const BASE: u32 = 0xF700;

fn hidden(c: char) -> bool {
    ('\u{F780}'..='\u{F7FF}').contains(&c)
}

fn byte(b: u8) -> char {
    char::from_u32(BASE + u32::from(b)).expect("a private character")
}

/// The text of bytes that may hold a path.
pub fn decode(data: &[u8]) -> String {
    let mut text = String::with_capacity(data.len());
    for chunk in data.utf8_chunks() {
        for c in chunk.valid().chars() {
            match hidden(c) {
                true => text.extend(c.encode_utf8(&mut [0; 4]).bytes().map(byte)),
                false => text.push(c),
            }
        }
        text.extend(chunk.invalid().iter().copied().map(byte));
    }
    text
}

/// `path` as text.
pub fn text(path: &Path) -> String {
    decode(path.as_os_str().as_encoded_bytes())
}

/// The path a text from `decode` or `text` stands for.
pub fn path(text: &str) -> PathBuf {
    #[cfg(unix)]
    if text.chars().any(hidden) {
        use std::os::unix::ffi::OsStringExt;
        let mut bytes = Vec::with_capacity(text.len());
        for c in text.chars() {
            match hidden(c) {
                true => bytes.push((u32::from(c) - BASE) as u8),
                false => bytes.extend(c.encode_utf8(&mut [0; 4]).bytes()),
            }
        }
        return std::ffi::OsString::from_vec(bytes).into();
    }
    PathBuf::from(text)
}

/// A name for the panel: what has no readable character shows as U+FFFD.
pub fn shown(text: &str) -> String {
    text.replace(hidden, "\u{FFFD}")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use proptest::{collection::vec, prelude::*};
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn every_path_comes_back_as_it_was() {
        for bytes in [
            &b"/games/Alpha"[..],
            "/gry/Zażółć 日本".as_bytes(),
            b"/games/Caf\xe9/bin",
            b"/\xff\x80\xc5",
            "/odd \u{F7E9} name".as_bytes(),
            b"/both \xef\x9f\xa9 \xe9",
        ] {
            let original = Path::new(std::ffi::OsStr::from_bytes(bytes));
            assert_eq!(path(&text(original)), original);
        }
        assert_eq!(text(Path::new("/gry/Zażółć")), "/gry/Zażółć");
        assert_eq!(shown(&decode(b"Caf\xe9")), "Caf\u{FFFD}");
    }

    proptest! {
        #[test]
        fn any_bytes_come_back_and_utf8_is_its_own_text(
            parts in vec(prop_oneof![
                vec(any::<u8>(), 0..8),
                any::<String>().prop_map(String::into_bytes),
                prop::char::range('\u{F700}', '\u{F8FF}').prop_map(|c| c.to_string().into_bytes()),
            ], 0..6),
        ) {
            let bytes = parts.concat();
            let original = Path::new(std::ffi::OsStr::from_bytes(&bytes));
            let kept = text(original);
            prop_assert_eq!(path(&kept), original);
            prop_assert!(!shown(&kept).contains(hidden));
            if let Ok(utf8) = std::str::from_utf8(&bytes) && !utf8.contains(hidden) {
                prop_assert_eq!(kept, utf8);
            }
        }
    }
}
