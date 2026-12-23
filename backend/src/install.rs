// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! Putting our two DLLs next to a game and taking them away again.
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

use std::path::{Path, PathBuf};

use dk::Error;
use dk::fs::{Content, WriteOptions};
use serde::Serialize;
use serde_json::Value;

use crate::gpu::Gpu;
use crate::manifest::{Entry, Files, Manifest, flag, text};
use crate::{dll, paths};

pub const SHIM: &str = "amdxc64.dll";
pub const FFX: &str = "amdxcffx64.dll";
pub const GPU: &str = "fsr4injector.gpu"; // the GPU's real family/revision for the shim
pub const STATUS: &str = "fsr4injector.status.json";
/// Every file the plugin puts into a game folder.
const OUR_FILES: [&str; 3] = [SHIM, FFX, GPU];
/// Required: without it Wine loads its builtin amdxc64 from system32 and ignores ours (checked on Proton 11).
pub const TOKEN: &str = "WINEDLLOVERRIDES=amdxc64=n,b";
const ENTRY: &str = "amdxc64=n,b"; // our entry inside WINEDLLOVERRIDES
const WATERMARK: &str = "FSR_WATERMARK=1"; // the shim turns it into AMD's own on-screen FSR 4 watermark
const PREFIX: &str = "WINEDLLOVERRIDES=";

/// What goes in front of %command%; also what the panel's copy buttons copy.
pub fn launch_prefix(watermark: bool) -> String {
    match watermark {
        true => format!("{TOKEN} {WATERMARK}"),
        false => TOKEN.into(),
    }
}

/// Shown when the launch options cannot be changed safely: an unclosed quote, or a WINEDLLOVERRIDES value that mixes
/// quotes or escapes.
pub const UNSAFE_OPTIONS: &str = "The game's launch options have quotes the plugin cannot change safely, so it leaves \
    them alone. Fix them, or turn off Add launch option automatically and add WINEDLLOVERRIDES=amdxc64=n,b by hand.";

fn unsafe_options() -> Error {
    Error::refusal(UNSAFE_OPTIONS)
}

/// Whitespace: Unicode's and the four ASCII information separators.
fn space(c: char) -> bool {
    c.is_whitespace() || matches!(c, '\x1c'..='\x1f')
}

pub fn strip(text: &str) -> &str {
    text.trim_matches(space)
}

/// Launch option words as the shell splits them (at spaces and tabs), each as typed (its quotes and escapes kept); an
/// error for an unclosed quote or a trailing backslash, which the shell refuses too, and for a newline, another
/// control character or a non-ASCII space outside quotes (a newline ends the shell command, so rejoining the words
/// with a space would change what runs).
fn words(options: &str) -> Result<Vec<&str>, Error> {
    let options = strip(options);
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
            None if c.is_control() || space(c) => return Err(unsafe_options()),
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
    let mut prefix = vec![TOKEN.to_owned()];
    if watermark {
        prefix.push(WATERMARK.into());
    }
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
        _ => strip(options).to_owned(), // as typed; options that cannot be changed are never ours to restore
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

/// Whether the user's own options have AMD's watermark: it is not ours to take out then.
fn has_watermark(options: &str) -> bool {
    options.split(space).any(|w| w == WATERMARK)
}

/// Whether we put AMD's watermark into the game's launch options and it is still there.
pub fn our_watermark(entry: &Entry) -> bool {
    let applied = entry.launch_applied.as_deref().unwrap_or("");
    has_watermark(applied) && !has_watermark(&entry.launch_original)
}

/// Undo with_token: the original when untouched since, else just our entry and watermark taken out (other overrides
/// and a watermark the user already had stay); options that cannot be changed safely stay as they are.
fn without_token(current: &str, original: &str, applied: &str) -> String {
    let current = strip(current);
    if applied == current && !holds_more(current, original) {
        return original.to_owned();
    }
    let restore = parse(original).ok().and_then(|(words, command)| {
        let (_, at) = effective(&words, command).ok()?;
        Overrides::of(words[at?]).ok().flatten()
    });
    let watermark = !has_watermark(original);
    let words = parse(current).and_then(|(w, c)| without_ours(&w, c, watermark, restore));
    match words {
        Err(_) => current.to_owned(),
        // the %command% is ours: arguments the user had before and removed since do not come back
        Ok(words) if words == ["%command%"] && !original.contains("%command%") => String::new(),
        Ok(words) => words.join(" "),
    }
}

/// The launch options to give back when a game is turned off: none of ours left in them, or the panel's own when
/// the user manages them.
pub fn restored_options(entry: &Entry, current: &str) -> String {
    match &entry.launch_applied {
        Some(applied) => without_token(current, &entry.launch_original, applied),
        None => current.to_owned(),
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
    // the library itself, not a link to it
    let source = dk::fs::realpath(&std::path::absolute(src).unwrap_or_else(|_| src.to_owned()));
    // a dangling link there is the user's or a mod manager's: the copy refuses it, the rename would replace it
    if (dst.is_symlink() && !dst.exists()) || std::fs::hard_link(&source, &tmp).is_err() {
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
    OUR_FILES.contains(&rest)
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

fn gpu_file_content(gpu: &Gpu) -> Vec<u8> {
    format!("{} {} {}\n", gpu.device, gpu.family, gpu.rev).into_bytes()
}

/// What goes into a game folder: the shim, AMD's library, and the GPU whose real family and revision the shim passes
/// to it.
pub struct Sources {
    pub shim: PathBuf,
    pub ffx: PathBuf,
    pub gpu: Gpu,
}

/// Install into the game's target folder; returns the launch options to apply.
///
/// launch: false leaves the launch options to the user (returned unchanged, and never touched on disable).
pub fn enable(
    manifest: &mut Manifest,
    appid: u64,
    target: &str,
    sources: &Sources,
    options: &str,
    launch: bool,
    watermark: bool,
) -> Result<String, Error> {
    follow(manifest, appid, target);
    let gpu = gpu_file_content(&sources.gpu);
    let mut want: Vec<(&str, String)> = vec![
        (SHIM, dk::fs::sha256_file(&sources.shim)?),
        (FFX, dll::digest(&sources.ffx)?),
        (GPU, dk::fs::sha256(&gpu)),
    ];
    // this game's own record of the folder (none when its DLL moved; another spelling of it is the same folder)
    let known = manifest
        .entries
        .get(&appid)
        .filter(|e| same_folder(&e.target_dir, target))
        .map(|e| e.files.clone())
        .unwrap_or_default();
    let others = others_in(manifest, appid, target).unwrap_or_default();
    // the same bytes already there and not this game's: another game's in a shared folder is recorded as shared (it
    // goes when the last game using the folder is turned off), the user's own is used as it is and never recorded
    let (mut shared_files, mut theirs) = (vec![], vec![]);
    for (name, digest) in &want {
        let path = paths::path(target).join(name);
        if path.exists() {
            let found = dll::digest(&path).map_err(|e| {
                Error::refusal(format!(
                    "could not read {name} in the game folder ({})",
                    e.shown()
                ))
            })?;
            if &found == digest && !known.contains_key(*name) {
                match others.iter().any(|n| n == name) {
                    true => shared_files.push((*name, digest.clone())),
                    false => theirs.push(*name),
                }
            } else if &found != digest && known.get(*name) != Some(&found) {
                return Err(Error::refusal(format!(
                    "{name} already exists in the game folder and is not ours; leaving it alone"
                )));
            }
        }
    }
    want.retain(|(name, _)| !theirs.contains(name) && !shared_files.iter().any(|(n, _)| n == name));
    let original = original_options(options);
    // refused before anything changes
    let new_options = match launch {
        true => Some(with_token(options, watermark)?),
        false => None,
    };
    let before = manifest.entries.get(&appid).cloned();
    let mut entry = match &before {
        Some(entry) => entry.clone(),
        None => Entry::new(target, &original),
    };
    if entry.pending {
        // off since its last turn-off could not delete a file: the options as they are now are the user's
        entry.launch_original = original;
    } else if new_options.is_some() {
        // on already (Repair): what was edited since is the user's, and launch_applied is about to cover it
        entry.launch_original = original_options(&restored_options(&entry, options));
    }
    if !same_folder(&entry.target_dir, target) {
        // a game update moved its FidelityFX DLL: leave nothing behind in the old folder
        let others = others_in(manifest, appid, &entry.target_dir);
        remove_files(&entry, others.as_deref());
        entry.files.clear();
        entry.pending = true; // on again once the files are in the new folder
    }
    entry.target_dir = target.to_owned(); // the scan's spelling, also of the same folder
    for (name, digest) in shared_files {
        entry.files.insert(name.into(), digest);
    }
    entry.set_mode();
    // the files about to be written are recorded first: a crash during a write leaves a file that turning off
    // removes (one recorded but never written is skipped there), never one counted as the user's later
    let mut planned = false;
    for (name, digest) in &want {
        if !entry.files.contains_key(*name) {
            entry.files.insert((*name).into(), digest.clone());
            planned = true;
        }
    }
    if planned || before.is_some() {
        manifest.entries.insert(appid, entry.clone());
    }
    let saved = match planned {
        true => manifest.save().map_err(not_saved),
        false => Ok(()),
    };
    let (mut written, mut created) = (Files::new(), vec![]);
    let install = || -> Result<(), Error> {
        saved?;
        for (name, digest) in &want {
            let dst = paths::path(target).join(name);
            let existed = std::fs::symlink_metadata(&dst).is_ok();
            match *name {
                GPU => write(&dst, &gpu)?,
                FFX => link_or_copy(&sources.ffx, &dst)?,
                _ => copy(&sources.shim, &dst)?,
            }
            if !existed {
                created.push((*name).to_owned());
            }
            entry.files.insert((*name).into(), digest.clone());
            written.insert((*name).into(), digest.clone());
            manifest.entries.insert(appid, entry.clone());
            manifest.save().map_err(not_saved)?;
        }
        if let Some(new) = &new_options {
            entry.launch_applied = Some(new.clone());
        }
        entry.enabled_at = Some(dk::time::now_iso());
        // new in this folder: the next session tells. Repair keeps the failure, the game has not run since
        if entry.pending {
            entry.pending = false;
            entry.failed = None;
        }
        manifest.entries.insert(appid, entry.clone()); // even when every file was already there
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
        roll_back(manifest, appid, target, before, written, &created);
    }
    match result {
        Ok(()) => Ok(new_options.unwrap_or_else(|| options.to_owned())),
        Err(e) if e.name() == dk::fs::UNSAFE_PATH => Err(Error::refusal(
            "a file the plugin writes is a link in the game folder; leaving it alone",
        )),
        Err(e) if e.is_os() => Err(Error::refusal(format!(
            "could not write to the game folder ({})",
            e.shown()
        ))),
        Err(e) => Err(e),
    }
}

/// A failed save of the list of games set up, named as such (not as the game folder).
fn not_saved(e: Error) -> Error {
    #[cfg(test)] // enable knows a killed process by it
    if e.name() == dk::fs::fault::KILLED {
        return e;
    }
    match e.is_refusal() {
        true => e,
        false => Error::refusal(format!(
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
    appid: u64,
    target: &str,
    before: Option<Entry>,
    written: Files,
    created: &[String],
) {
    match before {
        Some(mut entry) if same_folder(&entry.target_dir, target) => {
            for (name, digest) in written {
                if created.contains(&name) || entry.files.contains_key(&name) {
                    entry.files.insert(name, digest);
                }
            }
            manifest.entries.insert(appid, entry);
        }
        _ => {
            let others = others_in(manifest, appid, target).unwrap_or_default();
            let ours: Files = written
                .into_iter()
                .filter(|(name, _)| created.contains(name) && !others.contains(name))
                .collect();
            let (_, stuck) = remove_ours(&paths::path(target), &ours);
            if let Some(now) = manifest.entries.get(&appid).cloned() {
                keep_stuck(manifest, appid, now, &stuck);
            }
        }
    }
    // the cause (a full disk) often fails this save too: once more, then say what the file on disk still claims
    if let Err(e) = manifest.save().or_else(|_| manifest.save()) {
        dk::plugin::error!(
            "enable {appid}: the list of games set up was not saved after undoing ({e}); until the next save it may \
            still name files that were removed"
        );
    }
}

/// Add or take out FSR_WATERMARK=1 in a game whose launch options we manage; None when we do not; UNSAFE_OPTIONS
/// when they cannot be changed safely.
pub fn set_watermark(
    manifest: &mut Manifest,
    appid: u64,
    current: &str,
    on: bool,
) -> Result<Option<String>, Error> {
    let entry = manifest.entries.get(&appid);
    let Some(before) = entry.filter(|e| e.launch_applied.is_some()).cloned() else {
        return Ok(None);
    };
    let new = match on {
        true => with_token(current, true)?,
        false => {
            let users_watermark = has_watermark(&before.launch_original);
            let words = words(current)?.into_iter();
            let words: Vec<&str> = words
                .filter(|w| *w != WATERMARK || users_watermark)
                .collect();
            words.join(" ")
        }
    };
    let mut changed = before.clone();
    // what was edited since the turn-on is the user's: launch_applied is about to cover it
    changed.launch_original = restored_options(&before, current);
    changed.launch_applied = Some(new.clone());
    manifest.entries.insert(appid, changed);
    if let Err(e) = manifest.save() {
        manifest.entries.insert(appid, before); // Steam keeps the options it has
        return Err(not_saved(e));
    }
    Ok(Some(new))
}

/// After a plugin update, bring games' amdxc64.dll up to the bundled build; returns how many were updated.
///
/// Only files that still match what we installed are replaced, so nothing the user put there is touched.
pub fn refresh_shim(manifest: &mut Manifest, shim: &Path) -> usize {
    let Ok(want) = dk::fs::sha256_file(shim) else {
        return 0;
    };
    let (mut updated, mut changed) = (0, false);
    for entry in manifest.entries.values_mut() {
        let path = paths::path(&entry.target_dir).join(SHIM);
        let had = entry.files.get_mut(SHIM);
        let Some(had) = had.filter(|had| !had.is_empty() && **had != want) else {
            continue;
        };
        match dk::fs::sha256_file(&path).ok() {
            Some(found) if found == *had && copy(shim, &path).is_ok() => updated += 1,
            // already brought up for another game set up in the same folder: its record follows
            Some(found) if found == want => {}
            _ => continue,
        }
        *had = want.clone();
        changed = true;
    }
    // not saved: the next start finds the new build in the folder and records it then
    if changed && let Err(e) = manifest.save() {
        dk::plugin::error!("the list of games set up was not saved after the update ({e})");
    }
    updated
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
fn others_in(manifest: &Manifest, appid: u64, target: &str) -> Option<Vec<String>> {
    let mut others = None;
    for (id, entry) in &manifest.entries {
        if *id != appid && same_folder(&entry.target_dir, target) {
            others
                .get_or_insert_with(Vec::new)
                .extend(entry.files.keys().cloned());
        }
    }
    others
}

/// Points the game's entry at `target`, where the game is now, when its folder moved with our files in it (renamed,
/// another library, a card mounted elsewhere), and the entries of other games in that folder too. Ours are only the
/// recorded files (same SHA) that are gone from the old folder; what stayed there is deleted. One that cannot be read in
/// the new folder stays recorded: turning off reads it again before it deletes anything. The user can have AMD's
/// library too, so that one alone proves no move, and in a folder where another game is set up its own record counts.
pub fn follow(manifest: &mut Manifest, appid: u64, target: &str) {
    let Some(game) = manifest.entries.get(&appid) else {
        return;
    };
    if same_folder(&game.target_dir, target) || others_in(manifest, appid, target).is_some() {
        return;
    }
    let (old, new) = (paths::path(&game.target_dir), paths::path(target));
    // with its drive out, a file missing from the old folder says nothing: only a readable one proves the move then
    let old_missing = drive_missing(&old);
    let moved = |name: &str, digest: &str, unread: bool| {
        let path = new.join(name);
        old.join(name).try_exists().is_ok_and(|there| !there)
            && match dll::digest(&path) {
                Ok(found) => found == digest,
                Err(_) => unread && !gone(&path) && file_or_unknown(&path),
            }
    };
    let mut files = game.files.iter();
    if !files.any(|(n, d)| n != FFX && moved(n, d, !old_missing)) {
        return;
    }
    let mut followed = vec![];
    for (id, entry) in &manifest.entries {
        if !same_folder(&entry.target_dir, &game.target_dir) {
            continue;
        }
        let (mut here, mut stayed) = (entry.clone(), entry.clone());
        here.target_dir = target.to_owned();
        here.files.retain(|n, d| moved(n, d, true));
        stayed.files.retain(|n, _| !here.files.contains_key(n));
        // shortcut: files on both sides, one of them stuck in the old folder: the entry stays there (it names one
        // folder), upgrade if that is ever seen
        if !old_missing && !remove_files(&stayed, None).1.is_empty() {
            return;
        }
        followed.push((*id, here));
    }
    manifest.entries.extend(followed);
    // the next scan after a restart follows it again
    if let Err(e) = manifest.save() {
        dk::plugin::warn!("game {appid} moved: the list of games set up was not saved ({e})");
    }
}

/// Delete the entry's files that are still ours (same SHA) and the shim's status; returns the names kept because
/// they changed and those still ours that could not be deleted (remove_ours). With other games set up in the folder
/// (`others`: the files they record) the files they record and the status stay for them: they go with the last game
/// using the folder. Manifests of 1.x record such shared files
/// under every game, so this also keeps them safe.
fn remove_files(entry: &Entry, others: Option<&[String]>) -> (Vec<String>, Vec<String>) {
    let target = &paths::path(&entry.target_dir);
    let mut files = entry.files.clone();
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

/// Whether the file is gone. Any other error (no permission, a disk error) leaves it unknown.
fn gone(path: &Path) -> bool {
    match path.try_exists() {
        Ok(there) => !there,
        Err(e) => e.kind() == std::io::ErrorKind::NotADirectory,
    }
}

/// Whether what cannot be read there may still be our file: never a folder or a link put there since, which would stay
/// recorded for good.
fn file_or_unknown(path: &Path) -> bool {
    std::fs::symlink_metadata(path).map_or(true, |m| m.is_file())
}

/// Delete the files (name: sha256) in target that are still ours (same SHA); returns the names kept because they
/// changed and those that could not be deleted (a folder gone read-only, a drive not connected) or read to tell
/// whether they are there and still ours (no permission, a disk error).
fn remove_ours(target: &Path, files: &Files) -> (Vec<String>, Vec<String>) {
    let (mut kept, mut stuck) = (vec![], vec![]);
    if drive_missing(target) {
        return (kept, files.keys().cloned().collect());
    }
    for (name, digest) in files {
        let path = target.join(name);
        if gone(&path) {
            continue;
        }
        match dll::digest(&path) {
            Ok(found) if found == *digest => {
                if std::fs::remove_file(&path).is_err() {
                    stuck.push(name.clone());
                }
            }
            Err(_) if file_or_unknown(&path) => stuck.push(name.clone()),
            _ => kept.push(name.clone()),
        }
    }
    (kept, stuck)
}

/// After a game's files went: the entry recording only those that could not be deleted (not on, so finish_pending
/// tries them again; never counted as the user's later), or no entry when none is left.
fn keep_stuck(manifest: &mut Manifest, appid: u64, mut entry: Entry, stuck: &[String]) {
    if stuck.is_empty() {
        manifest.entries.shift_remove(&appid);
        return;
    }
    entry.pending = true;
    entry.launch_applied = None;
    entry.files.retain(|name, _| stuck.contains(name));
    manifest.entries.insert(appid, entry);
}

/// Takes out the files of entries that are not on (`pending`): those still ours go (never one that changed, nor one
/// another game in the folder records), and the entry with them once none is left. Returns how many entries went.
/// Blocking (it hashes the files): call it off the panel's thread.
pub fn finish_pending(manifest: &mut Manifest) -> usize {
    if !manifest.problem.is_empty() {
        return 0; // nothing is changed while the list cannot be saved
    }
    let entries = manifest.entries.iter();
    let pending: Vec<(u64, Entry)> = entries
        .filter(|(_, e)| e.pending)
        .map(|(appid, e)| (*appid, e.clone()))
        .collect();
    if pending.is_empty() {
        return 0;
    }
    let mut gone = 0;
    for (appid, entry) in pending {
        let others = others_in(manifest, appid, &entry.target_dir);
        let (_, stuck) = remove_files(&entry, others.as_deref());
        gone += usize::from(stuck.is_empty());
        keep_stuck(manifest, appid, entry, &stuck);
    }
    if let Err(e) = manifest.save().or_else(|_| manifest.save()) {
        dk::plugin::error!(
            "unfinished turn-ons and turn-offs: the list of games set up was not saved ({e})"
        );
    }
    gone
}

/// What turning a game off left, as the panel gets it.
#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Off {
    /// The launch options to give back.
    pub launch_options: String,
    /// Files left because they changed.
    pub kept: Vec<String>,
    /// Files still ours that could not be deleted: they stay recorded (keep_stuck).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub stuck: Vec<String>,
    /// The game is off all the same: its launch option has to be taken out by hand, or the list of games set up could
    /// not be saved, and the one on disk may still name the game, with files that are gone (turning it off again
    /// clears that).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Remove what we installed.
pub fn disable(manifest: &mut Manifest, appid: u64, launch_options: &str) -> Off {
    let Some(entry) = manifest.entries.get(&appid).cloned() else {
        return Off {
            launch_options: launch_options.to_owned(),
            ..Off::default()
        };
    };
    let restored = restored_options(&entry, launch_options);
    let others = others_in(manifest, appid, &entry.target_dir);
    // saved as not on before the files go, so the list never names a game as on without them, and a file that cannot
    // be deleted stays recorded; a failed save (a full disk) shows in the last one, tried once more
    let mut off = entry.clone();
    off.pending = true;
    off.launch_applied = None;
    off.failed = None;
    manifest.entries.insert(appid, off.clone());
    let _ = manifest.save();
    let (kept, stuck) = remove_files(&entry, others.as_deref());
    keep_stuck(manifest, appid, off, &stuck);
    let saved = manifest.save().or_else(|_| manifest.save());
    let left = parse(&restored).is_err() && restored.contains(ENTRY);
    let mut error = left.then(|| {
        format!(
            "FSR4 is off, but its launch option could not be taken out safely. Remove {ENTRY} in the game's properties."
        )
    });
    if let Err(e) = saved {
        let e = not_saved(e);
        dk::plugin::error!(
            "disable {appid}: {}; the game is off, but until the next save the list on disk still names it",
            e.message()
        );
        error = Some(e.message().to_owned());
    }
    Off {
        launch_options: restored,
        kept,
        stuck,
        error,
    }
}

/// What the shim says of a session (`write_status` in shim/src/fsr4i.c). Read field by field, as manifest.json is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// When the session started (epoch s).
    pub started: Option<i64>,
    pub ffx_requested: bool,
    pub dll_loaded: bool,
    /// The model that runs, `FSR3` or `unknown`.
    pub active: String,
    pub provider: String,
    pub gpu: String,
    /// Whether the shim knows the GPU's family.
    pub family: bool,
    pub last_hr: String,
    /// The Proton folder and the shim's version, for env.rs.
    pub compat_tool: String,
    pub shim: String,
    /// The file as it is, for the log.
    pub raw: String,
}

impl Status {
    /// None for what is no status, and for an empty one.
    fn read(raw: String) -> Option<Self> {
        let Ok(Value::Object(status)) = serde_json::from_str(&raw) else {
            return None;
        };
        let get = |key: &str| status.get(key);
        (!status.is_empty()).then(|| Self {
            started: get("started").and_then(Value::as_str).and_then(epoch),
            ffx_requested: flag(get("ffx_requested")),
            dll_loaded: flag(get("dll_loaded")),
            active: text(get("active")),
            provider: text(get("provider")),
            gpu: text(get("gpu")),
            family: flag(get("family")),
            last_hr: text(get("last_hr")),
            compat_tool: text(get("compat_tool")),
            shim: text(get("shim")),
            raw,
        })
    }
}

/// The last session status written by the shim, or None.
pub fn read_status(entry: &Entry) -> Option<Status> {
    let data = std::fs::read(paths::path(&entry.target_dir).join(STATUS)).ok()?;
    // the Proton path in it comes from a Windows code page, not always valid UTF-8
    Status::read(String::from_utf8_lossy(&data).into_owned())
}

/// A time as the shim writes it (`%Y-%m-%dT%H:%M:%SZ`, a digit missing here and there) as seconds since the epoch.
/// deliberate: not dk::time::parse_iso, so a status is judged as in 1.4.0 (golden.rs); reopen when that ends.
fn epoch(iso: &str) -> Option<i64> {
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
        return None; // the date does not exist
    }
    Some(dk::time::days(y, m, d) * 86400 + n(4)? * 3600 + n(5)? * 60 + n(6)?)
}

fn written_since(status: Option<&Status>, session_start: f64) -> bool {
    // shim clock has 1 s resolution
    status
        .and_then(|s| s.started)
        .is_some_and(|t| t as f64 >= session_start - 5.0)
}

/// Why FSR 4 did not work in the last judged session (the entry's `failed`). The shim writes nothing when it is not
/// loaded, so its status file still tells of an older session; a status written since then tells more.
pub fn remembered_failure<'a>(entry: &'a Entry, status: Option<&Status>) -> Option<&'a str> {
    let failed = entry.failed.as_ref()?;
    (!written_since(status, failed.since)).then_some(&failed.reason)
}

/// `FSR <version> (<model>)` once FSR 4 runs in the current session, else None.
///
/// Only success counts: mid-session a status passes through states that read as failures (FFX requested, its DLL not
/// loaded yet), so failures stay with session_verdict at the end. A status from an earlier session never counts.
pub fn running_model(status: Option<&Status>, session_start: Option<f64>) -> Option<String> {
    let start = session_start.filter(|s| *s != 0.0)?;
    if !written_since(status, start) || verdict(status).0 != "ok" {
        return None;
    }
    status.map(model)
}

fn model(status: &Status) -> String {
    let provider = match status.provider.trim_matches([' ', '*']) {
        "" => "4",
        provider => provider,
    };
    format!("FSR {provider} ({})", status.active)
}

/// In the launch options of a game started through Decky Launch Options.
const DLO: &str = ".dlo/run";

/// verdict() for a session that just ended: a status not written during it means our DLL never loaded.
///
/// managed: whether the plugin set the launch options (else the user adds the token by hand). "missed": not loaded
/// although the token is there; often harmless (closed in a launcher, DirectX 11 mode), so the caller only warns when
/// it happens again.
pub fn session_verdict(
    status: Option<&Status>,
    session_start: f64,
    launch_options: Option<&str>,
    managed: bool,
) -> (&'static str, String) {
    if session_start != 0.0 && !written_since(status, session_start) {
        // None: Steam did not return them, so nothing is known about our entry
        if let Some(options) = launch_options.filter(|options| !has_token(options)) {
            let dlo = options.contains(DLO);
            if !managed && dlo {
                return (
                    "failed",
                    "FSR4 Injector was not loaded. The game starts through Decky Launch Options: check that FSR4 \
                    Injector is on for this game there. If it is and the game was updated or reinstalled, press Repair \
                    FSR4 in all games."
                        .into(),
                );
            }
            if !managed {
                return (
                    "failed",
                    format!(
                        "FSR4 Injector was not loaded: add {TOKEN} in front of %command% in \
                    the game's launch options (Copy launch options in the plugin)."
                    ),
                );
            }
            return (
                "failed",
                format!(
                    "FSR4 Injector was not loaded: the game's launch options no longer \
                contain {TOKEN} (another tool may have changed them). With Add launch option automatically on, turn the \
                game off and on again{}.",
                    if dlo {
                        ", or turn on FSR4 Injector for it in Decky Launch Options"
                    } else {
                        ""
                    }
                ),
            );
        }
        let mut reason =
            "FSR4 Injector's DLL was not loaded in this session (the game did not start DirectX \
            12, for example it ran in DirectX 11 mode or was closed in its launcher). If the game was updated or \
            reinstalled, press Repair FSR4 in all games."
                .to_owned();
        // its options replace the variable of Steam's launch options, which still show our entry
        if launch_options.is_some_and(|options| options.contains(DLO)) {
            reason += " If an option in Decky Launch Options sets WINEDLLOVERRIDES for this game, it replaced the \
                plugin's: turn on FSR4 Injector for the game there too.";
        }
        return ("missed", reason);
    }
    verdict(status)
}

/// (ok | unused | failed | unknown, the reason for people) for a session status.
pub fn verdict(status: Option<&Status>) -> (&'static str, String) {
    let Some(status) = status else {
        return ("unknown", "Start the game and use FSR once.".into());
    };
    if !status.ffx_requested {
        return (
            "unused",
            "Pick AMD FSR as the upscaler in the game's graphics settings. If it is already chosen, try Proton 11 or \
            Proton Experimental."
                .into(),
        );
    }
    let active = status.active.as_str();
    if ["INT8_LITE", "INT8", "INT8_NAVI2", "FP8"].contains(&active) {
        return (
            "ok",
            format!("{} ran when FSR was last used.", model(status)),
        );
    }
    if !status.dll_loaded {
        return ("failed", "The AMD FSR4 DLL did not load.".into());
    }
    if !status.family {
        let gpu = match status.gpu.as_str() {
            "" => "?",
            gpu => gpu,
        };
        return (
            "failed",
            format!("GPU {gpu} is not supported by this plugin version."),
        );
    }
    // AMD's DLL answers E_INVALIDARG when the game's FidelityFX DLL is not signed by AMD (e.g. Ubisoft's own build)
    if status.last_hr == "0x80070057" && status.provider.is_empty() {
        return ("failed", "AMD's FSR4 refused this game's FidelityFX DLL because it is not signed by AMD, so the \
            game stays on FSR3."
            .into());
    }
    if active == "unknown" {
        return (
            "failed",
            "This AMD DLL version is not recognised; the plugin needs an update.".into(),
        );
    }
    if active == "FSR3" {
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
