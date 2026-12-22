// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! Game folders as text. The list of games set up is JSON, so a folder is kept there as a string. A UTF-8 path is its own
//! text, whatever characters it has, as in the lists 1.x wrote. In one that is not UTF-8 (a game unpacked from an archive
//! with old file names) each byte that cannot be read is two characters: NUL, which no path can have, and U+F700 + the
//! byte. So every path comes back as it was, and no list needs a look at the disk to be read.

use std::path::{Path, PathBuf};

const MARK: char = '\0';
const BASE: u32 = 0xF700;

fn hide(byte: u8, text: &mut String) {
    text.push(MARK);
    text.push(char::from_u32(BASE + u32::from(byte)).expect("a private character"));
}

/// The text of bytes that may hold a path.
pub fn decode(data: &[u8]) -> String {
    let mut text = String::with_capacity(data.len());
    for chunk in data.utf8_chunks() {
        for c in chunk.valid().chars() {
            match c {
                MARK => hide(0, &mut text),
                c => text.push(c),
            }
        }
        for byte in chunk.invalid() {
            hide(*byte, &mut text);
        }
    }
    text
}

/// `path` as text.
pub fn text(path: &Path) -> String {
    decode(path.as_os_str().as_encoded_bytes())
}

/// The bytes a text from `decode` was made of.
fn bytes(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        let hidden = (c == MARK).then(|| chars.next()).flatten();
        match hidden.and_then(|h| u32::from(h).checked_sub(BASE)) {
            Some(byte) => bytes.push(byte as u8),
            None => bytes.extend(c.encode_utf8(&mut [0; 4]).bytes()),
        }
    }
    bytes
}

/// The path a text from `decode` or `text` stands for.
pub fn path(text: &str) -> PathBuf {
    #[cfg(unix)]
    if text.contains(MARK) {
        use std::os::unix::ffi::OsStringExt;
        return std::ffi::OsString::from_vec(bytes(text)).into();
    }
    PathBuf::from(text)
}

/// A name for the panel: bytes that are not UTF-8 show as U+FFFD.
pub fn shown(text: &str) -> String {
    String::from_utf8_lossy(&bytes(text)).into_owned()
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
            "/nul \0\u{F7E9}\0".as_bytes(),
        ] {
            let original = Path::new(std::ffi::OsStr::from_bytes(bytes));
            assert_eq!(path(&text(original)), original);
        }
        // the lists 1.x wrote have such a folder as it is
        for utf8 in ["/gry/Zażółć", "/odd \u{F7E9}\u{F780} name"] {
            assert_eq!(text(Path::new(utf8)), utf8);
            assert_eq!(path(utf8), Path::new(utf8));
        }
        assert_eq!(shown(&decode(b"Caf\xe9")), "Caf\u{FFFD}");
        assert_eq!(shown(&decode("\u{F780}".as_bytes())), "\u{F780}");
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
            prop_assert_eq!(shown(&kept), String::from_utf8_lossy(&bytes));
            if let Ok(utf8) = std::str::from_utf8(&bytes) && !utf8.contains(MARK) {
                prop_assert_eq!(kept, utf8);
            }
        }
    }
}
