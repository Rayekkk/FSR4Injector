// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! Putting our two DLLs next to a game and taking them away again (fsr4_install.py).
//!
//! Rules that make rollback safe:
//! - we only ever add files; a file of the same name that is not ours stops the install,
//! - the manifest records every file we wrote with its sha256, and we delete only files whose hash still matches; a
//!   file already there with our bytes is the user's (used, never recorded) or, in a folder shared by two games set
//!   up, recorded by both and deleted only with the last of them,
//! - launch options before %command% that run other commands (`cd dir && %command%`) get ours right before %command%,
//! - launch options: our amdxc64=n,b goes into WINEDLLOVERRIDES next to whatever is already there (the user's own
//!   overrides or another tool's; a game can have only one such variable). On removal we restore the original string
//!   when nobody edited the options since, otherwise we take out only our own entry.
//!
//! Values come as the panel sent them (JSON), and are read as the plugin always read them (see values.rs).

use std::path::{Path, PathBuf};

use dk::Error;
use dk::fs::{Content, WriteOptions};
use serde_json::{Map, Value, json};

use crate::{dll, paths, values};

pub const SHIM: &str = "amdxc64.dll";
pub const FFX: &str = "amdxcffx64.dll";
pub const GPU: &str = "fsr4injector.gpu"; // the GPU's real family/revision for the shim
pub const STATUS: &str = "fsr4injector.status.json";
// The game's own FidelityFX path (FSR 3.1+). deliberate: written but not read, the 1.x form of manifest.json stays.
const MODE_NATIVE: &str = "native";
/// Required: without it Wine loads its builtin amdxc64 from system32 and ignores ours (checked on Proton 11).
pub const TOKEN: &str = "WINEDLLOVERRIDES=amdxc64=n,b";
const ENTRY: &str = "amdxc64=n,b"; // our entry inside WINEDLLOVERRIDES
const WATERMARK: &str = "FSR_WATERMARK=1"; // the shim turns it into AMD's own on-screen FSR 4 watermark
const PREFIX: &str = "WINEDLLOVERRIDES=";

/// An `InstallError`: the reason shown in the panel.
pub fn install_error(message: impl Into<String>) -> Error {
    Error::new("InstallError", message)
}

/// What goes in front of %command%; also what the panel's copy buttons copy.
pub fn launch_prefix(watermark: bool) -> String {
    match watermark {
        true => format!("{TOKEN} {WATERMARK}"),
        false => TOKEN.into(),
    }
}

/// dk::fs's validate hook: app id -> an entry with the fields everything here relies on.
fn check_manifest(data: &Value) -> Result<(), String> {
    dk::json::require_object(data)?;
    for (appid, e) in data.as_object().expect("checked") {
        let text_or = |key: &str, falsy_ok: bool| match e.get(key) {
            None => true,
            Some(Value::String(_)) => true,
            Some(v) => falsy_ok && !values::truthy(v),
        };
        let good = !appid.is_empty()
            && appid.bytes().all(|b| b.is_ascii_digit())
            && e.get("target_dir").is_some_and(Value::is_string)
            && e.get("files")
                .and_then(Value::as_object)
                .is_some_and(|f| f.values().all(Value::is_string))
            && text_or("launch_original", false)
            && text_or("launch_applied", true);
        if !good {
            return Err(format!(
                "entry {} is not a game set up by this plugin",
                values::quoted(appid)
            ));
        }
    }
    Ok(())
}

/// The digits of an app id as Python's `str(int(...))`.
fn canonical(digits: &str) -> String {
    match digits.trim_start_matches('0') {
        "" => "0".into(),
        rest => rest.into(),
    }
}

/// appid -> {target_dir, files: {name: sha256}, launch_original, launch_applied, enabled_at, verified, missed,
/// failed (remembered_failure), pending (is_on)}
///
/// It is the only record of what the plugin put into game folders. A damaged file comes back from its last-good copy;
/// when that is impossible (or the file cannot be read) `problem` says why and nothing is saved over it, so the record
/// is never lost to a later change.
#[derive(Clone)]
pub struct Manifest {
    path: PathBuf,
    /// Keyed by the app id's digits; in the order Python's dict keeps.
    pub entries: Map<String, Value>,
    pub problem: String,
    pub recovered: String,
}

impl Manifest {
    pub fn open(path: PathBuf) -> Self {
        let mut manifest = Self {
            path,
            entries: Map::new(),
            problem: String::new(),
            recovered: String::new(),
        };
        let options = dk::fs::Json {
            validate: Some(&check_manifest),
            ..Default::default()
        };
        let loaded = match dk::fs::load_json(&manifest.path, json!({}), &options) {
            Ok(loaded) => loaded,
            Err(e) => {
                manifest.problem = format!(
                    "The list of games set up could not be read ({}).",
                    e.shown()
                );
                return manifest;
            }
        };
        use dk::fs::Status;
        if loaded.status == Status::Lost {
            manifest.problem =
                "The list of games set up is damaged, so no game can be changed. It is kept as \
                                it is; the Decky log has the details."
                    .into();
        }
        if matches!(loaded.status, Status::Lost | Status::Recovered) {
            manifest.recovered = loaded.detail;
        }
        if let Value::Object(map) = loaded.value {
            for (k, v) in map {
                manifest.entries.insert(canonical(&k), v);
            }
        }
        manifest
    }

    pub fn save(&self) -> Result<(), Error> {
        if !self.problem.is_empty() {
            return Err(install_error(self.problem.clone()));
        }
        dk::fs::write_json(
            &self.path,
            &Value::Object(self.entries.clone()),
            &Default::default(),
        )?;
        Ok(())
    }

    /// `entries.get(appid)` for a value the panel sent (`TypeError` for a list or dict).
    pub fn key(&self, appid: &Value) -> Result<Option<String>, Error> {
        Ok(values::key(appid)?.filter(|k| self.entries.contains_key(k)))
    }
}

/// Shown when the launch options cannot be changed safely: an unclosed quote, or a WINEDLLOVERRIDES value that mixes
/// quotes or escapes.
pub const UNSAFE_OPTIONS: &str = "The game's launch options have quotes the plugin cannot change safely, so it leaves \
    them alone. Fix them, or turn off Add launch option automatically and add WINEDLLOVERRIDES=amdxc64=n,b by hand.";

fn unsafe_options() -> Error {
    install_error(UNSAFE_OPTIONS)
}

/// Launch option words as the shell splits them (at spaces and tabs), each as typed (its quotes and escapes kept); an
/// error for an unclosed quote or a trailing backslash, which the shell refuses too, and for a newline, another
/// control character or a non-ASCII space outside quotes (a newline ends the shell command, so rejoining the words
/// with a space would change what runs).
fn words(options: &str) -> Result<Vec<&str>, Error> {
    let options = values::strip(options);
    let (mut out, mut start, mut quote, mut escaped) = (vec![], None, None, false);
    for (i, c) in options.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            Some('\'') if c == '\'' => quote = None,
            Some('\'') => {}
            Some(_) if c == '"' => quote = None,
            Some(_) => escaped = c == '\\',
            None if c == ' ' || c == '\t' => {
                if let Some(s) = start.take() {
                    out.push(&options[s..i]);
                }
            }
            None if c.is_control() || values::space(c) => return Err(unsafe_options()),
            None => {
                start.get_or_insert(i);
                match c {
                    '\\' => escaped = true,
                    '\'' | '"' => quote = Some(c),
                    _ => {}
                }
            }
        }
    }
    if escaped || quote.is_some() {
        return Err(unsafe_options());
    }
    out.extend(start.map(|s| &options[s..]));
    Ok(out)
}

/// The words and where %command% is among them; an error when %command% is also part of another word (`sh -c '...
/// %command%'`, `eval "%command%"`) or there twice, where adding one would start the game twice.
fn parse(options: &str) -> Result<(Vec<&str>, Option<usize>), Error> {
    let words = words(options)?;
    let mut at = words
        .iter()
        .enumerate()
        .filter(|(_, w)| w.contains("%command%"));
    let command = match (at.next(), at.next()) {
        (None, _) => None,
        (Some((i, w)), None) if *w == "%command%" => Some(i),
        _ => return Err(unsafe_options()),
    };
    Ok((words, command))
}

/// The byte offset just past the last shell control operator (`;`, `&`, `|`, or `(` not opening `$(`) outside quotes
/// in a word, None without one. `)` is left out: it closes `$(...)` too, whose words are then refused as commands.
fn after_operator(word: &str) -> Option<usize> {
    let (mut quote, mut escaped, mut after, mut prev) = (None, false, None, ' ');
    for (i, c) in word.char_indices() {
        let p = std::mem::replace(&mut prev, c);
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            Some(q) if c == q => quote = None,
            Some('"') => escaped = c == '\\',
            Some(_) => {}
            None => match c {
                '\\' => escaped = true,
                '\'' | '"' => quote = Some(c),
                ';' | '&' | '|' => after = Some(i + 1),
                '(' if p != '$' => after = Some(i + 1),
                _ => {}
            },
        }
    }
    after
}

/// Whether a word is a variable assignment (`NAME=...`).
fn assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    })
}

/// Where the command that runs %command% starts: 0 without a control operator before it (`;`, `&&`, `||`, `|`, `&`,
/// a subshell), else just after the last one. A variable set in front of the line would reach only the first command
/// then, so ours goes there instead, in front of the command as at the start of a line, also of a wrapper there
/// (`cd x && gamemoderun %command%`) when its words are plain ones; otherwise an error: the operator inside a word
/// that goes on with more than an assignment (`cd x;cd y %command%`), a shell keyword (`if a; then %command%; fi`),
/// quotes or brackets (`X=$(a; b) %command%`).
fn command_start(before: &[&str]) -> Result<usize, Error> {
    let last = before
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, w)| after_operator(w).map(|at| (i, at)));
    let Some((i, at)) = last else {
        return Ok(0);
    };
    let rest = &before[i][at..]; // `cd x;A=1 %command%`
    const KEYWORDS: [&str; 12] = [
        "then", "else", "elif", "do", "if", "while", "until", "for", "case", "select", "time",
        "coproc",
    ];
    let mut command = before[i + 1..].iter().filter(|w| !assignment(w));
    let plain = |w: &&&str| {
        w.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./=:,+@%".contains(c))
    };
    let simple = (rest.is_empty() || assignment(rest) && !rest.contains("WINEDLLOVERRIDES"))
        && command.clone().all(|w| plain(&w))
        && command.next().is_none_or(|w| !KEYWORDS.contains(w));
    match simple {
        true => Ok(i + 1),
        false => Err(unsafe_options()),
    }
}

/// Where the game's command starts (command_start) and the WINEDLLOVERRIDES assignment it gets: the last one there
/// (the shell keeps the last), None without one or without %command% (then every word is the game's argument); an
/// error when another word before %command% names the variable (`env -u WINEDLLOVERRIDES`, `unset`, a quoted
/// assignment) or an overrides word cannot be rewritten (Overrides::of).
fn effective(words: &[&str], command: Option<usize>) -> Result<(usize, Option<usize>), Error> {
    let before = &words[..command.unwrap_or(0)];
    for word in before {
        if word.contains("WINEDLLOVERRIDES") && !word.starts_with(PREFIX) {
            return Err(unsafe_options());
        }
        Overrides::of(word)?;
    }
    let start = command_start(before)?;
    let at = before[start..].iter().rposition(|w| w.starts_with(PREFIX));
    Ok((start, at.map(|i| i + start)))
}

/// A `WINEDLLOVERRIDES=...` word: its entries and the quote the user put around them.
struct Overrides {
    quote: Option<char>,
    entries: Vec<String>,
}

impl Overrides {
    /// Ok(None) for any other word; an error for a value that mixes quotes or escapes, or has a shell operator or
    /// redirection outside quotes (`WINEDLLOVERRIDES=a;b` ends the assignment at `;`): not rewritten.
    fn of(word: &str) -> Result<Option<Self>, Error> {
        let Some(rest) = word.strip_prefix(PREFIX) else {
            return Ok(None);
        };
        let (quote, value) = match rest.chars().next() {
            Some(q @ ('"' | '\'')) if rest.len() >= 2 && rest.ends_with(q) => {
                (Some(q), &rest[1..rest.len() - 1])
            }
            _ => (None, rest),
        };
        let special: &[char] = match quote {
            Some('\'') => &['\''],
            Some(_) => &['"', '\\'],
            None => &['"', '\'', '\\', ';', '&', '|', '(', ')', '<', '>'],
        };
        if value.contains(special) {
            return Err(unsafe_options());
        }
        let entries = value.split(';').filter(|e| !e.is_empty());
        Ok(Some(Self {
            quote,
            entries: entries.map(str::to_owned).collect(),
        }))
    }

    /// The word again: unquoted when the value needs no quotes, else in the user's quotes (`"` when there were none).
    fn word(&self) -> String {
        let value = self.entries.join(";");
        let plain = value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ",=._-+/:@*".contains(c));
        match plain {
            true => format!("{PREFIX}{value}"),
            false => {
                let q = self.quote.unwrap_or('"');
                format!("{PREFIX}{q}{value}{q}")
            }
        }
    }
}

/// Entries with amdxc64 taken out (spaces around a name allowed); in a list sharing one mode ('dxgi,amdxc64=n,b') the others keep it.
fn without_amdxc64(entries: &[String]) -> Vec<String> {
    let mut kept = vec![];
    for entry in entries {
        let (dlls, sep, mode) = match entry.split_once('=') {
            Some((d, m)) => (d, "=", m),
            None => (entry.as_str(), "", ""),
        };
        let rest: Vec<&str> = dlls
            .split(',')
            .filter(|d| !d.is_empty() && d.trim().to_lowercase() != "amdxc64")
            .collect();
        if !rest.is_empty() {
            kept.push(format!("{}{sep}{mode}", rest.join(",")));
        }
    }
    kept
}

/// Launch option words with our amdxc64 entry taken out of the WINEDLLOVERRIDES word with_token put it in (dropped
/// once it is empty; every word when there is no %command%), and the watermark before %command% too when asked. That
/// word is the one the game gets (effective()), or the first one with ours where 1.x put it. Other words stay as
/// typed (the user's own amdxc64 entries in them too); words after %command% are the game's arguments and stay too.
/// `restore`: the overrides word the game got before ours (with_token replaced its amdxc64 entries and filled it when
/// empty); its amdxc64 entries come back in the word ours is taken from when that is the one the game gets, which then
/// stays even when empty.
fn without_ours(
    words: &[&str],
    command: Option<usize>,
    watermark: bool,
    mut restore: Option<Overrides>,
) -> Result<Vec<String>, Error> {
    let end = command.unwrap_or(words.len());
    let ours = |i: &usize| holds_ours(words[*i]);
    let at = match command {
        Some(_) => effective(words, command)?.1.filter(ours).or_else(|| {
            restore = None; // 1.x's layout: 1.x never restored
            (0..end).find(ours)
        }),
        None => None,
    };
    let mut out = vec![];
    for (i, word) in words.iter().enumerate() {
        let overrides = match i < end && (command.is_none() || Some(i) == at) {
            true => Overrides::of(word)?,
            false => None,
        };
        match overrides {
            Some(mut overrides) => {
                let mut kept = without_amdxc64(&overrides.entries);
                let restored = match kept != overrides.entries {
                    true => restore.take(),
                    false => None,
                };
                if kept == overrides.entries {
                    out.push((*word).to_owned());
                } else if let Some(original) = restored {
                    let users = original.entries.iter().filter(|e| {
                        without_amdxc64(std::slice::from_ref(*e)) != std::slice::from_ref(*e)
                    });
                    kept.extend(users.cloned());
                    overrides.entries = kept;
                    out.push(overrides.word());
                } else if !kept.is_empty() {
                    overrides.entries = kept;
                    out.push(overrides.word());
                }
            }
            None if i < end && watermark && *word == WATERMARK => {}
            None => out.push((*word).to_owned()),
        }
    }
    Ok(out)
}

/// Whether the launch options load our amdxc64: amdxc64=n,b in the WINEDLLOVERRIDES the game gets (effective()),
/// alone or in a DLL list.
pub fn has_token(options: &str) -> bool {
    let Ok((words, command)) = parse(options) else {
        return false;
    };
    let Ok((_, Some(at))) = effective(&words, command) else {
        return false;
    };
    holds_ours(words[at])
}

/// Whether a word is a WINEDLLOVERRIDES assignment with amdxc64=n,b, alone or in a DLL list.
fn holds_ours(word: &str) -> bool {
    let overrides = Overrides::of(word).ok().flatten();
    overrides.is_some_and(|o| {
        o.entries.iter().any(|entry| {
            let (dlls, mode) = entry.split_once('=').unwrap_or((entry, ""));
            mode.trim() == "n,b"
                && dlls
                    .split(',')
                    .any(|d| d.trim().to_lowercase() == "amdxc64")
        })
    })
}

/// Launch options with amdxc64=n,b merged into the WINEDLLOVERRIDES the game gets (and the watermark next to it);
/// UNSAFE_OPTIONS when they cannot be changed safely.
///
/// Without such overrides this is our token in front, as it always was. Options without %command% are the game's
/// arguments (Steam appends them), so they go after `<our token> %command%` as they are. Other words stay as the user
/// typed them.
pub fn with_token(options: &str, watermark: bool) -> Result<String, Error> {
    let (words, command) = parse(options)?;
    let (start, at) = effective(&words, command)?;
    let prefix = launch_prefix(watermark);
    let prefix: Vec<String> = values::split(&prefix)
        .into_iter()
        .map(str::to_owned)
        .collect();
    let Some(command) = command else {
        let mut out = prefix;
        out.push("%command%".into());
        out.extend(words.iter().map(|w| (*w).to_owned()));
        return Ok(out.join(" "));
    };
    let mut out = vec![];
    for (i, word) in words.iter().enumerate() {
        if i == start && at.is_none() {
            out.extend(prefix.iter().cloned());
        }
        if Some(i) == at {
            let mut overrides = Overrides::of(word)?.expect("an overrides word");
            overrides.entries = without_amdxc64(&overrides.entries);
            overrides.entries.push(ENTRY.into());
            out.push(overrides.word());
            if watermark {
                out.push(WATERMARK.into());
            }
        } else if !((start..command).contains(&i) && watermark && *word == WATERMARK) {
            out.push((*word).to_owned());
        }
    }
    Ok(out.join(" "))
}

/// The user's launch options to keep while a game is on: as typed, or with our entry taken out when an earlier
/// install left it (it is never part of the user's original).
fn original_options(options: &str) -> String {
    let stripped = parse(options).and_then(|(words, command)| {
        let end = command.unwrap_or(words.len());
        match words[..end].iter().any(|w| holds_ours(w)) {
            true => Ok(Some(without_ours(&words, command, false, None)?.join(" "))),
            false => Ok(None),
        }
    });
    match stripped {
        Ok(Some(kept)) => kept,
        _ => values::strip(options).to_owned(), // as typed; options that cannot be changed are never ours to restore
    }
}

/// Whether options we recorded as applied hold words that are neither the original's nor ours: another tool's, which
/// Steam kept with our write (Decky Launch Options' wrapper), or an edit 1.x's Repair took for its own.
fn holds_more(applied: &str, original: &str) -> bool {
    let (Ok(applied), Ok(original)) = (words(applied), words(original)) else {
        return false; // not ours to take apart: the original, as typed
    };
    let ours = |w: &str| w == "%command%" || w == WATERMARK || holds_ours(w);
    applied.iter().any(|w| !ours(w) && !original.contains(w))
}

/// Undo with_token: the original when untouched since, else just our entry and watermark taken out (other overrides
/// and a watermark the user already had stay); options that cannot be changed safely stay as they are.
fn without_token(current: &str, original: &Value, applied: &Value) -> Result<Value, Error> {
    let current = values::strip(current);
    let original_text = values::text(original, "split")?;
    if applied == &json!(current) && !holds_more(current, &original_text) {
        return Ok(original.clone());
    }
    let users_watermark = values::split(&original_text).contains(&WATERMARK);
    let restore = parse(&original_text).ok().and_then(|(words, command)| {
        let (_, at) = effective(&words, command).ok()?;
        Overrides::of(words[at?]).ok().flatten()
    });
    let words = parse(current).and_then(|(w, c)| without_ours(&w, c, !users_watermark, restore));
    let Value::String(original_str) = original else {
        return Err(Error::new(
            "TypeError",
            "argument of type is not a container or iterable",
        ));
    };
    let Ok(words) = words else {
        return Ok(json!(current));
    };
    if words == ["%command%"] && !original_str.contains("%command%") {
        return Ok(original.clone());
    }
    Ok(json!(words.join(" ")))
}

/// The launch options to give back when a game is turned off: none of ours left in them, or the panel's own when
/// the user manages them.
pub fn restored_options(
    entry: &Map<String, Value>,
    launch_options: &Value,
) -> Result<Value, Error> {
    let current = values::text(launch_options, "strip")?;
    match entry.get("launch_applied") {
        Some(applied) if !applied.is_null() => {
            let empty = json!("");
            let original = entry.get("launch_original").unwrap_or(&empty);
            without_token(&current, original, applied)
        }
        // the user manages this game's launch options
        _ => Ok(json!(current)),
    }
}

/// Writes into game folders: never through a symlink (dk::fs's no_links), and a failed copy (a full SD card) leaves
/// neither half a DLL nor its temp file. The game folder itself may be a link (a game moved to another drive), so it
/// is resolved first; no_links alone would refuse it.
fn real(dst: &Path) -> PathBuf {
    let folder = dst.parent().unwrap_or(Path::new("/"));
    let folder = std::path::absolute(folder).unwrap_or_else(|_| folder.to_owned());
    dk::fs::realpath(&folder).join(dst.file_name().unwrap_or_default())
}

const NO_LINKS: WriteOptions = WriteOptions {
    mode: None,
    no_links: Some(true),
    strict_sync: false,
    folder_mode: None,
    owner: None,
    commit: None,
};

fn copy(src: &Path, dst: &Path) -> Result<(), Error> {
    let mut file = std::fs::File::open(src)?;
    dk::fs::write_atomic(&real(dst), Content::Reader(&mut file), &NO_LINKS)?;
    Ok(())
}

/// A hard link to src where the file system allows it, so every game shares one 82 MB copy of AMD's library; a copy
/// on another drive (an SD card), on FAT/exFAT or where links are refused. The link gets a fresh temp name and is
/// renamed into place (a rename replaces a symlink itself, never its target).
fn link_or_copy(src: &Path, dst: &Path) -> Result<(), Error> {
    let mut tmp = dst.as_os_str().to_owned();
    tmp.push(format!(".{}.fsr4i-tmp", dk::fs::token(6)));
    let tmp = PathBuf::from(tmp);
    // Python's os.link follows a linked source
    let source = dk::fs::realpath(&std::path::absolute(src).unwrap_or_else(|_| src.to_owned()));
    if std::fs::hard_link(&source, &tmp).is_err() {
        return copy(src, dst);
    }
    if let Err(e) = std::fs::rename(&tmp, dst) {
        remove_tmp(&tmp)?;
        return Err(e.into());
    }
    // POSIX rename between two links to the same file does nothing, so a re-install over our own link keeps tmp
    remove_tmp(&tmp)
}

/// Removes link_or_copy's temp name; already gone is fine (the startup cleanup of older versions' leftovers).
fn remove_tmp(tmp: &Path) -> Result<(), Error> {
    match std::fs::remove_file(tmp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Whether a file name is a temp name this plugin ever wrote into a game folder: `<file>.fsr4i-tmp` (1.0.0, for
/// amdxc64.dll, amdxcffx64.dll and fsr4injector.gpu) or `amdxcffx64.dll.<12 hex digits>.fsr4i-tmp` (link_or_copy,
/// 1.1.0 and later). An interrupted copy or link left them behind, and 1.x never removed them.
pub fn is_leftover(name: &std::ffi::OsStr) -> bool {
    let Some(rest) = name.to_str().and_then(|n| n.strip_suffix(".fsr4i-tmp")) else {
        return false;
    };
    [SHIM, FFX, GPU].contains(&rest)
        || rest
            .strip_prefix(FFX)
            .and_then(|r| r.strip_prefix('.'))
            .is_some_and(|hex| {
                hex.len() == 12 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            })
}

/// Removes our leftover temp files (is_leftover, and those of dk::fs a kill left, up to 85 MB) from the given game
/// folders: regular files only, never a link or a folder (the entry's own type, not what it points to); returns how
/// many went. Blocking: call it off the panel's thread, and never while a file is being written there.
pub fn remove_leftovers<'a>(folders: impl IntoIterator<Item = &'a Path>) -> usize {
    let mut removed = 0;
    for folder in folders {
        removed += dk::fs::sweep_temp(folder).map_or(0, |names| names.len());
        let Ok(entries) = std::fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            if is_leftover(&entry.file_name())
                && entry.file_type().is_ok_and(|t| t.is_file())
                && std::fs::remove_file(entry.path()).is_ok()
            {
                removed += 1;
            }
        }
    }
    removed
}

fn write(dst: &Path, data: &[u8]) -> Result<(), Error> {
    dk::fs::write_atomic(&real(dst), Content::Bytes(data), &NO_LINKS)?;
    Ok(())
}

pub fn gpu_file_content(gpu: &Value) -> Vec<u8> {
    format!("{} {} {}\n", gpu["device"], gpu["family"], gpu["rev"]).into_bytes()
}

/// The game the panel turns on: its app id and the folder our files go into.
pub struct Target<'a> {
    pub appid: String,
    pub target_dir: &'a str,
}

/// Install into the game's target folder; returns the launch options to apply.
///
/// gpu: gpu::detect()'s answer, written next to the shim so it passes the real family/revision to AMD's DLL.
/// launch: false leaves the launch options to the user (returned unchanged, and never touched on disable).
#[allow(
    clippy::too_many_arguments,
    reason = "the 1.x signature, argument for argument"
)]
pub fn enable(
    manifest: &mut Manifest,
    game: &Target,
    shim_path: &Path,
    ffx_path: &Path,
    launch_options: &Value,
    gpu: &Value,
    launch: bool,
    watermark: bool,
) -> Result<Value, Error> {
    let (key, target) = (game.appid.clone(), game.target_dir);
    let mut want: Vec<(&str, String)> = vec![
        (SHIM, dk::fs::sha256_file(shim_path)?),
        (FFX, dll::digest(ffx_path)?),
    ];
    if values::truthy(gpu) {
        want.push((GPU, dk::fs::sha256(&gpu_file_content(gpu))));
    }
    // this game's own record of the folder (none when the game moved; another spelling of it is the same folder)
    let known = manifest
        .entries
        .get(&key)
        .filter(|e| {
            e["target_dir"]
                .as_str()
                .is_some_and(|d| same_folder(d, target))
        })
        .and_then(|e| e.get("files"))
        .cloned()
        .unwrap_or_else(|| json!({}));
    let others = others_in(manifest, &key, target).unwrap_or_default();
    // the same bytes already there and not this game's: another game's in a shared folder is recorded as shared (it
    // goes when the last game using the folder is turned off), the user's own is used as it is and never recorded
    let (mut shared_files, mut theirs) = (vec![], vec![]);
    for (name, digest) in &want {
        let path = paths::path(target).join(name);
        if path.exists() {
            let found = dll::digest(&path).map_err(|e| {
                install_error(format!(
                    "could not read {name} in the game folder ({})",
                    e.shown()
                ))
            })?;
            if &found == digest && known.get(*name).is_none() {
                match others.iter().any(|n| n == name) {
                    true => shared_files.push((*name, digest.clone())),
                    false => theirs.push(*name),
                }
            } else if &found != digest && known.get(*name) != Some(&json!(found)) {
                return Err(install_error(format!(
                    "{name} already exists in the game folder and is not ours; leaving it alone"
                )));
            }
        }
    }
    want.retain(|(name, _)| !theirs.contains(name) && !shared_files.iter().any(|(n, _)| n == name));
    let options = values::text(launch_options, "split")?;
    let original = original_options(&options);
    // refused before anything changes
    let new_options = match launch {
        true => Some(with_token(&options, watermark)?),
        false => None,
    };
    let before = manifest.entries.get(&key).cloned();
    // an entry that exists is shared with the manifest: every change shows there at once, as in Python
    let mut shared = manifest.entries.contains_key(&key);
    let mut entry = match manifest.entries.get(&key) {
        Some(Value::Object(e)) if !e.is_empty() => e.clone(),
        _ => {
            shared = false;
            json!({"target_dir": target, "files": {}, "launch_original": original, "pending": true})
                .as_object()
                .cloned()
                .expect("an object")
        }
    };
    let sync = |manifest: &mut Manifest, entry: &Map<String, Value>, shared: bool| {
        if shared {
            manifest
                .entries
                .insert(key.clone(), Value::Object(entry.clone()));
        }
    };
    if entry.get("pending").is_some_and(values::truthy) {
        // off since its last turn-off could not delete a file: the options as they are now are the user's
        entry.insert("launch_original".into(), json!(original));
    } else if new_options.is_some() {
        // on already (Repair): what was edited since is the user's, and launch_applied is about to cover it
        let kept = restored_options(&entry, &json!(options))?;
        let kept = original_options(kept.as_str().unwrap_or_default());
        entry.insert("launch_original".into(), json!(kept));
    }
    let old = entry["target_dir"].as_str().unwrap_or_default().to_owned();
    if !same_folder(&old, target) {
        // a game update moved its FidelityFX DLL: leave nothing behind in the old folder
        remove_files(&entry, others_in(manifest, &key, &old).as_deref());
        entry.insert("files".into(), json!({}));
        entry.insert("pending".into(), json!(true)); // on again once the files are in the new folder
    }
    entry.insert("target_dir".into(), json!(target)); // the scan's spelling, also of the same folder
    let files = entry["files"].as_object_mut().expect("files is an object");
    for (name, digest) in shared_files {
        files.insert(name.into(), json!(digest));
    }
    if !entry.contains_key("mode") {
        entry.insert("mode".into(), json!(MODE_NATIVE));
    }
    // the files about to be written are recorded first: a crash during a write leaves a file that turning off
    // removes (one recorded but never written is skipped there), never one counted as the user's later
    let files = entry["files"].as_object_mut().expect("files is an object");
    let mut planned = false;
    for (name, digest) in &want {
        if !files.contains_key(*name) {
            files.insert((*name).into(), json!(digest));
            planned = true;
        }
    }
    let saved = match planned {
        true => {
            shared = true;
            sync(manifest, &entry, shared);
            manifest.save().map_err(not_saved)
        }
        false => {
            sync(manifest, &entry, shared);
            Ok(())
        }
    };
    let (mut written, mut created) = (Map::new(), vec![]);
    let install = || -> Result<(), Error> {
        saved?;
        for (name, digest) in &want {
            let dst = paths::path(target).join(name);
            let existed = std::fs::symlink_metadata(&dst).is_ok();
            match *name {
                GPU => write(&dst, &gpu_file_content(gpu))?,
                FFX => link_or_copy(ffx_path, &dst)?,
                _ => copy(shim_path, &dst)?,
            }
            if !existed {
                created.push((*name).to_owned());
            }
            entry["files"]
                .as_object_mut()
                .expect("files is an object")
                .insert((*name).into(), json!(digest));
            written.insert((*name).into(), json!(digest));
            shared = true;
            sync(manifest, &entry, shared);
            manifest.save().map_err(not_saved)?;
        }
        if let Some(new) = &new_options {
            entry.insert("launch_applied".into(), json!(new));
        }
        entry.insert("enabled_at".into(), json!(dk::time::now_iso()));
        // new in this folder: the next session tells. Repair keeps the failure, the game has not run since
        if entry.shift_remove("pending").is_some() {
            entry.shift_remove("failed");
        }
        shared = true; // even when every file was already there
        sync(manifest, &entry, shared);
        manifest.save().map_err(not_saved)
    };
    let result = install();
    #[cfg(test)] // a killed process undoes nothing
    if let Err(e) = &result
        && e.name() == dk::fs::fault::KILLED
    {
        return Err(e.clone());
    }
    if result.is_err() {
        roll_back(manifest, &key, target, before, written, &created);
    }
    match result {
        Ok(()) => {}
        Err(e) if e.name() == dk::fs::UNSAFE_PATH => {
            return Err(install_error(
                "a file the plugin writes is a link in the game folder; leaving it alone",
            ));
        }
        Err(e) if e.is_os() => {
            return Err(install_error(format!(
                "could not write to the game folder ({})",
                e.shown()
            )));
        }
        Err(e) => return Err(e),
    }
    Ok(match new_options {
        Some(new) => json!(new),
        None => json!(options),
    })
}

/// A failed save of the list of games set up, named as such (not as the game folder).
fn not_saved(e: Error) -> Error {
    #[cfg(test)] // enable knows a killed process by it
    if e.name() == dk::fs::fault::KILLED {
        return e;
    }
    match e.name() {
        "InstallError" => e,
        _ => install_error(format!(
            "could not save the plugin's list of games set up ({})",
            e.shown()
        )),
    }
}

/// Undo a failed enable, so the game is not shown as on with half its files. Only files this call created are ever
/// removed: one that was there before (the user's own copy of AMD's library, another game's in a shared folder) is
/// not ours to take, even with the same bytes. A game that was on in this folder keeps its entry (with the files
/// written now that are its own); otherwise the files created now go and the entry is what it was before, or none
/// when its old folder was already emptied (the game moved), so the list matches the disk; files that could not be
/// taken back stay recorded (keep_stuck).
fn roll_back(
    manifest: &mut Manifest,
    key: &str,
    target: &str,
    before: Option<Value>,
    written: Map<String, Value>,
    created: &[String],
) {
    let same = |e: &Value| {
        e["target_dir"]
            .as_str()
            .is_some_and(|d| same_folder(d, target))
    };
    match before {
        Some(mut entry) if entry["files"].is_object() && same(&entry) => {
            let files = entry["files"].as_object_mut().expect("checked");
            for (name, digest) in written {
                if created.contains(&name) || files.contains_key(&name) {
                    files.insert(name, digest);
                }
            }
            manifest.entries.insert(key.into(), entry);
        }
        before => {
            let others = others_in(manifest, key, target).unwrap_or_default();
            let ours: Map<String, Value> = written
                .into_iter()
                .filter(|(name, _)| created.contains(name) && !others.contains(name))
                .collect();
            let (_, stuck) = remove_ours(&paths::path(target), &ours);
            let moved = before
                .as_ref()
                .is_some_and(|e| values::truthy(e) && !same(e));
            match before {
                Some(entry) if !moved => {
                    manifest.entries.insert(key.into(), entry);
                }
                _ => {
                    let now = manifest.entries.get(key).and_then(Value::as_object);
                    let now = now.cloned().unwrap_or_default();
                    keep_stuck(manifest, key, now, &stuck);
                }
            }
        }
    }
    // the cause (a full disk) often fails this save too: once more, then say what the file on disk still claims
    if let Err(e) = manifest.save().or_else(|_| manifest.save()) {
        dk::plugin::error!(
            "enable {key}: the list of games set up was not saved after undoing ({e}); until the next save it may \
            still name files that were removed"
        );
    }
}

/// Add or take out FSR_WATERMARK=1 in a game whose launch options we manage; None when we do not; UNSAFE_OPTIONS
/// when they cannot be changed safely.
pub fn set_watermark(
    manifest: &mut Manifest,
    appid: &Value,
    current: &Value,
    on: bool,
) -> Result<Option<String>, Error> {
    let Some(key) = manifest.key(appid)? else {
        return Ok(None);
    };
    let entry = &manifest.entries[&key];
    // None: the user manages them ("" is ours, emptied)
    if !values::truthy(entry) || entry.get("launch_applied").is_none_or(Value::is_null) {
        return Ok(None);
    }
    let new = match on {
        true => with_token(&values::text(current, "split")?, true)?,
        false => {
            let original = entry.get("launch_original").cloned().unwrap_or(json!(""));
            let users_watermark =
                values::split(&values::text(&original, "split")?).contains(&WATERMARK);
            let current = values::text(current, "split")?;
            let words: Vec<&str> = words(&current)?
                .into_iter()
                .filter(|w| *w != WATERMARK || users_watermark)
                .collect();
            words.join(" ")
        }
    };
    // what was edited since the turn-on is the user's: launch_applied is about to cover it
    let kept = restored_options(entry.as_object().expect("an entry"), current)?;
    let before = manifest.entries[&key].clone();
    manifest.entries[&key]["launch_original"] = kept;
    manifest.entries[&key]["launch_applied"] = json!(new);
    if let Err(e) = manifest.save() {
        manifest.entries[&key] = before; // Steam keeps the options it has
        return Err(not_saved(e));
    }
    Ok(Some(new))
}

/// After a plugin update, bring games' amdxc64.dll up to the bundled build; returns how many were updated.
///
/// Only files that still match what we installed are replaced, so nothing the user put there is touched.
pub fn refresh_shim(manifest: &mut Manifest, shim_path: &Path) -> Result<usize, Error> {
    let Ok(want) = dk::fs::sha256_file(shim_path) else {
        return Ok(0);
    };
    let (mut updated, mut changed) = (0, false);
    let keys: Vec<String> = manifest.entries.keys().cloned().collect();
    for key in keys {
        let entry = &manifest.entries[&key];
        let had = entry["files"].get(SHIM).cloned();
        let path = paths::path(entry["target_dir"].as_str().unwrap_or_default()).join(SHIM);
        let Some(Value::String(had)) = had.filter(values::truthy) else {
            continue;
        };
        if had == want {
            continue;
        }
        match dk::fs::sha256_file(&path).ok() {
            Some(found) if found == had && copy(shim_path, &path).is_ok() => updated += 1,
            // already brought up for another game set up in the same folder: its record follows
            Some(found) if found == want => {}
            _ => continue,
        }
        manifest.entries[&key]["files"][SHIM] = json!(want);
        changed = true;
    }
    // not saved: the next start finds the new build in the folder and records it then
    if changed && let Err(e) = manifest.save() {
        dk::plugin::error!("the list of games set up was not saved after the update ({e})");
    }
    Ok(updated)
}

/// Whether two game folders are one folder on disk (two app ids over one install, or one reached through a link).
fn same_folder(a: &str, b: &str) -> bool {
    let real = |p: &str| {
        let p = paths::path(p);
        dk::fs::realpath(&std::path::absolute(&p).unwrap_or(p))
    };
    a == b || real(a) == real(b)
}

/// The other games set up in the same folder: None when there is none, else the names of the files they record.
fn others_in(manifest: &Manifest, key: &str, target: &str) -> Option<Vec<String>> {
    let mut others = None;
    for (k, e) in &manifest.entries {
        let dir = e.get("target_dir").and_then(Value::as_str);
        if k != key && values::truthy(e) && dir.is_some_and(|d| same_folder(d, target)) {
            let files = e
                .get("files")
                .and_then(Value::as_object)
                .into_iter()
                .flatten();
            others
                .get_or_insert_with(Vec::new)
                .extend(files.map(|(name, _)| name.clone()));
        }
    }
    others
}

/// Delete the entry's files that are still ours (same SHA) and the shim's status; returns the names kept because
/// they changed and those still ours that could not be deleted (remove_ours). With other games set up in the folder
/// (`others`: the files they record) the files they record and the status stay for them: they go with the last game
/// using the folder. Manifests of 1.x and early 2.0.0 builds
/// record such shared files under every game, so this also keeps them safe.
fn remove_files(
    entry: &Map<String, Value>,
    others: Option<&[String]>,
) -> (Vec<String>, Vec<String>) {
    let target = &paths::path(entry["target_dir"].as_str().unwrap_or_default());
    let mut files = entry["files"].as_object().cloned().unwrap_or_default();
    files.retain(|name, _| !others.is_some_and(|o| o.contains(name)));
    let removed = remove_ours(target, &files);
    if others.is_none() {
        // written by the shim at runtime; usually absent (the game never ran), never ours to keep
        for name in [STATUS.to_owned(), format!("{STATUS}.tmp")] {
            let _ = std::fs::remove_file(target.join(name));
        }
    }
    removed
}

/// Whether a game folder is missing because its drive is (an SD card taken out), not because the game was
/// uninstalled: a Steam game without its library's steamapps/common, a link to a place that is not there, or a
/// folder under /run/media (where SteamOS mounts cards) with nothing mounted.
fn drive_missing(target: &Path) -> bool {
    if target.exists() {
        return false;
    }
    let common = target.ancestors().find(|a| a.ends_with("steamapps/common"));
    common.is_some_and(|c| !c.exists())
        || target.ancestors().any(|a| a.is_symlink() && !a.exists())
        || not_mounted(target)
}

/// Whether what is left of a path under /run/media is still /run's own file system.
#[cfg(unix)]
fn not_mounted(target: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let device = |p: &Path| std::fs::metadata(p).ok().map(|m| m.dev());
    let left = target.ancestors().find(|a| a.exists());
    target.starts_with("/run/media") && left.and_then(device) == device(Path::new("/run"))
}

#[cfg(not(unix))]
fn not_mounted(_: &Path) -> bool {
    false
}

/// Delete the files (name: sha256) in target that are still ours (same SHA); returns the names kept because they
/// changed and those that could not be deleted (a folder gone read-only, a drive not connected) or read to tell
/// whether they are still ours (no permission, a disk error).
fn remove_ours(target: &Path, files: &Map<String, Value>) -> (Vec<String>, Vec<String>) {
    let (mut kept, mut stuck) = (vec![], vec![]);
    if drive_missing(target) {
        return (kept, files.keys().cloned().collect());
    }
    for (name, digest) in files {
        let path = target.join(name);
        if !path.exists() {
            continue;
        }
        match dll::digest(&path) {
            Ok(found) if Some(found.as_str()) == digest.as_str() => {
                if std::fs::remove_file(&path).is_err() {
                    stuck.push(name.clone());
                }
            }
            // never a folder or a link put there since: not our file, and it would stay recorded for good
            Err(_) if std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) => {
                stuck.push(name.clone());
            }
            _ => kept.push(name.clone()),
        }
    }
    (kept, stuck)
}

/// Whether a game is on: its entry is not `pending`. A pending entry is a turn-on of a new or moved game that never
/// finished (a crash or power loss while its files were written; the flag goes when it completes) or a turn-off that
/// could not delete every file: the game is off, and finish_pending takes its files out.
pub fn is_on(entry: &Value) -> bool {
    !entry.get("pending").is_some_and(values::truthy)
}

/// After a game's files went: the entry recording only those that could not be deleted (not on, so finish_pending
/// tries them again; never counted as the user's later), or no entry when none is left.
fn keep_stuck(manifest: &mut Manifest, key: &str, mut entry: Map<String, Value>, stuck: &[String]) {
    if stuck.is_empty() {
        manifest.entries.shift_remove(key);
        return;
    }
    entry.insert("pending".into(), json!(true));
    entry.shift_remove("launch_applied");
    if let Some(files) = entry.get_mut("files").and_then(Value::as_object_mut) {
        files.retain(|name, _| stuck.contains(name));
    }
    manifest.entries.insert(key.into(), Value::Object(entry));
}

/// Takes out the files of entries that are not on (is_on): those still ours go (never one that changed, nor one
/// another game in the folder records), and the entry with them once none is left. Returns how many entries went.
/// Blocking (it hashes the files): call it off the panel's thread.
pub fn finish_pending(manifest: &mut Manifest) -> usize {
    if !manifest.problem.is_empty() {
        return 0; // nothing is changed while the list cannot be saved
    }
    let pending: Vec<String> = manifest
        .entries
        .iter()
        .filter(|(_, e)| !is_on(e))
        .map(|(k, _)| k.clone())
        .collect();
    if pending.is_empty() {
        return 0;
    }
    let mut gone = 0;
    for key in pending {
        let entry = manifest.entries[&key]
            .as_object()
            .cloned()
            .unwrap_or_default();
        let target = entry["target_dir"].as_str().unwrap_or_default();
        let (_, stuck) = remove_files(&entry, others_in(manifest, &key, target).as_deref());
        gone += usize::from(stuck.is_empty());
        keep_stuck(manifest, &key, entry, &stuck);
    }
    if let Err(e) = manifest.save().or_else(|_| manifest.save()) {
        dk::plugin::error!(
            "unfinished turn-ons and turn-offs: the list of games set up was not saved ({e})"
        );
    }
    gone
}

/// Remove what we installed: {launch_options, kept: [files left because they changed]}, `stuck`: [files still ours
/// that could not be deleted] when there are any (they stay recorded, see keep_stuck), and `error` when the list of
/// games set up could not be saved: the game is off all the same (files gone, launch options given back), and the
/// list on disk may still name it, with files that are gone (turning it off again clears that).
pub fn disable(
    manifest: &mut Manifest,
    appid: &Value,
    launch_options: &Value,
) -> Result<Map<String, Value>, Error> {
    let entry = match manifest.key(appid)? {
        Some(key) if values::truthy(&manifest.entries[&key]) => Some(key),
        _ => None,
    };
    let Some(key) = entry else {
        let text = values::text(launch_options, "strip")?;
        return Ok(answer(json!(text), vec![]));
    };
    let entry = manifest.entries[&key]
        .as_object()
        .cloned()
        .unwrap_or_default();
    let target = entry["target_dir"].as_str().unwrap_or_default();
    let restored = restored_options(&entry, launch_options)?;
    let others = others_in(manifest, &key, target);
    // saved as not on before the files go, so the list never names a game as on without them, and a file that cannot
    // be deleted stays recorded; a failed save (a full disk) shows in the last one, tried once more
    let mut off = entry.clone();
    off.insert("pending".into(), json!(true));
    off.shift_remove("launch_applied");
    off.shift_remove("failed");
    manifest
        .entries
        .insert(key.clone(), Value::Object(off.clone()));
    let _ = manifest.save();
    let (kept, stuck) = remove_files(&entry, others.as_deref());
    keep_stuck(manifest, &key, off, &stuck);
    let saved = manifest.save();
    let left = parse(restored.as_str().unwrap_or_default()).is_err()
        && restored.as_str().is_some_and(|o| o.contains(ENTRY));
    let mut out = answer(restored, kept);
    if left {
        let why = format!(
            "FSR4 is off, but its launch option could not be taken out safely. Remove {ENTRY} in the game's properties."
        );
        out.insert("error".into(), json!(why));
    }
    if !stuck.is_empty() {
        out.insert("stuck".into(), json!(stuck));
    }
    if let Err(e) = saved.or_else(|_| manifest.save()) {
        let e = not_saved(e);
        dk::plugin::error!(
            "disable {key}: {}; the game is off, but until the next save the list on disk still names it",
            e.message()
        );
        out.insert("error".into(), json!(e.message()));
    }
    Ok(out)
}

fn answer(launch_options: Value, kept: Vec<String>) -> Map<String, Value> {
    let mut out = Map::new();
    out.insert("launch_options".into(), launch_options);
    out.insert("kept".into(), json!(kept));
    out
}

/// The last session status written by the shim, or None.
pub fn read_status(manifest: &Manifest, key: Option<&str>) -> Option<Map<String, Value>> {
    let entry = manifest.entries.get(key?)?;
    let dir = entry["target_dir"].as_str()?;
    let data = std::fs::read(paths::path(dir).join(STATUS)).ok()?;
    // the Proton path in it comes from a Windows code page, not always valid UTF-8
    match serde_json::from_str(&String::from_utf8_lossy(&data)) {
        Ok(Value::Object(status)) => Some(status),
        _ => None,
    }
}

/// `time.strptime(iso, "%Y-%m-%dT%H:%M:%SZ")` as seconds since the epoch (UTC).
/// deliberate: not dk::time::parse_iso, so a status is judged as in 1.4.0 (golden.rs); reopen when that ends.
fn epoch(iso: Option<&Value>) -> Option<i64> {
    let Some(Value::String(iso)) = iso else {
        return None;
    };
    static FORMAT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"(?i)^([0-9]{4})-(1[0-2]|0[1-9]|[1-9])-(3[01]|[12][0-9]|0[1-9]|[1-9]| [1-9])T(2[0-3]|[0-1][0-9]|[0-9]):([0-5][0-9]|[0-9]):(6[0-1]|[0-5][0-9]|[0-9])Z$",
        )
        .expect("a regex")
    });
    let c = FORMAT.captures(iso)?;
    let n = |i: usize| c[i].trim().parse::<i64>().ok();
    let (y, m, d) = (n(1)?, n(2)?, n(3)?);
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    let month_days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if y < 1 || d > month_days[(m - 1) as usize] {
        return None; // the date does not exist: ValueError
    }
    Some(dk::time::days(y, m, d) * 86400 + n(4)? * 3600 + n(5)? * 60 + n(6)?)
}

fn written_since(status: Option<&Map<String, Value>>, session_start: f64) -> bool {
    // shim clock has 1 s resolution
    epoch(status.and_then(|s| s.get("started"))).is_some_and(|t| t as f64 >= session_start - 5.0)
}

/// Why FSR 4 did not work in the last judged session: the entry's `failed` {since: the session's start, reason}. The
/// shim writes nothing when it is not loaded, so its status file still tells of an older session; a status written
/// since then tells more. A damaged value counts as none.
pub fn remembered_failure(entry: &Value, status: Option<&Map<String, Value>>) -> Option<String> {
    let failed = entry.get("failed")?;
    let since = failed.get("since")?.as_f64()?;
    let reason = failed.get("reason")?.as_str()?;
    (!written_since(status, since)).then(|| reason.to_owned())
}

/// `FSR <version> (<model>)` once FSR 4 runs in the current session, else None.
///
/// Only success counts: mid-session a status passes through states that read as failures (FFX requested, its DLL not
/// loaded yet), so failures stay with session_verdict at the end. A status from an earlier session never counts.
pub fn running_model(
    status: Option<&Map<String, Value>>,
    session_start: Option<f64>,
) -> Option<String> {
    let start = session_start.filter(|s| *s != 0.0)?;
    if !written_since(status, start) || verdict(status).0 != "ok" {
        return None;
    }
    status.map(model)
}

fn model(status: &Map<String, Value>) -> String {
    let provider = status.get("provider").filter(|p| values::truthy(p));
    let provider = provider.map(values::str_of).unwrap_or_default();
    let provider = provider.trim_matches([' ', '*']);
    let active = values::str_of(status.get("active").unwrap_or(&Value::Null));
    format!(
        "FSR {} ({active})",
        if provider.is_empty() { "4" } else { provider }
    )
}

/// verdict() for a session that just ended: a status not written during it means our DLL never loaded.
///
/// managed: whether the plugin set the launch options (else the user adds the token by hand). "missed": not loaded
/// although the token is there; often harmless (closed in a launcher, DirectX 11 mode), so the caller only warns when
/// it happens again.
pub fn session_verdict(
    status: Option<&Map<String, Value>>,
    session_start: f64,
    launch_options: &Value,
    managed: bool,
) -> Result<(&'static str, String), Error> {
    if session_start != 0.0 && !written_since(status, session_start) {
        // null: Steam did not return them, so nothing is known about our entry
        if !launch_options.is_null() && !has_token(&values::text(launch_options, "split")?) {
            if !managed {
                return Ok((
                    "failed",
                    format!(
                        "FSR4 Injector was not loaded: add {TOKEN} in front of %command% in \
                    the game's launch options (Copy launch options in the plugin)."
                    ),
                ));
            }
            return Ok((
                "failed",
                format!(
                    "FSR4 Injector was not loaded: the game's launch options no longer \
                contain {TOKEN} (another tool may have changed them). Toggle the game off and on to repair."
                ),
            ));
        }
        return Ok((
            "missed",
            "FSR4 Injector's DLL was not loaded in this session (the game did not start DirectX \
            12, for example it ran in DirectX 11 mode or was closed in its launcher)."
                .into(),
        ));
    }
    Ok(verdict(status))
}

/// (ok | unused | failed | unknown, the reason for people) for a session status.
pub fn verdict(status: Option<&Map<String, Value>>) -> (&'static str, String) {
    let Some(status) = status.filter(|s| !s.is_empty()) else {
        return ("unknown", "Start the game and use FSR once.".into());
    };
    let get = |k: &str| status.get(k).unwrap_or(&Value::Null);
    if !values::truthy(get("ffx_requested")) {
        return (
            "unused",
            "Pick AMD FSR as the upscaler in the game's graphics settings.".into(),
        );
    }
    let active = get("active");
    if ["INT8_LITE", "INT8", "INT8_NAVI2", "FP8"]
        .iter()
        .any(|m| active == &json!(m))
    {
        return ("ok", format!("{} ran in the last session.", model(status)));
    }
    if !values::truthy(get("dll_loaded")) {
        return ("failed", "The AMD FSR4 DLL did not load.".into());
    }
    if !values::truthy(get("family")) {
        let gpu = status.get("gpu").map_or("?".into(), values::str_of);
        return (
            "failed",
            format!("GPU {gpu} is not supported by this plugin version."),
        );
    }
    // AMD's DLL answers E_INVALIDARG when the game's FidelityFX DLL is not signed by AMD (e.g. Ubisoft's own build)
    if get("last_hr") == &json!("0x80070057") && !values::truthy(get("provider")) {
        return ("failed", "AMD's FSR4 refused this game's FidelityFX DLL because it is not signed by AMD, so the \
            game stays on FSR3."
            .into());
    }
    if active == &json!("unknown") {
        return (
            "failed",
            "This AMD DLL version is not recognised; the plugin needs an update.".into(),
        );
    }
    if active == &json!("FSR3") {
        return (
            "failed",
            "The AMD DLL refused FSR4 and fell back to FSR3 (likely after a SteamOS/Proton \
            update)."
                .into(),
        );
    }
    (
        "unknown",
        "FSR was requested but the result is not known yet.".into(),
    )
}

#[cfg(test)]
mod tests;
