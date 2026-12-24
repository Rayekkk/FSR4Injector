// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! Finding installed games that can take the FSR4 upgrade: Steam games and Windows games added to Steam as shortcuts.
//!
//! A game qualifies when it ships AMD's FidelityFX API loader as a separate DLL (FSR 3.1+ / FSR4 through the FFX API):
//! that is the only path the driver-side upgrade hooks into. The directory holding that DLL is where our two DLLs go.
//! Folders are walked in the order the file system lists them, as 1.x walked them, so the same DLL is found.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::paths;

const FFX_DLLS: [&str; 3] = [
    "amd_fidelityfx_dx12.dll",
    "amd_fidelityfx_upscaler_dx12.dll",
    "amd_fidelityfx_loader_dx12.dll",
];
/// AMD's FSR 4 library checks the Authenticode signature of these DLLs and refuses any signer but AMD (seen
/// 2026-12-04: Rayman Legends Retold ships Ubisoft's own signed build and gets E_INVALIDARG).
const AMD_SIGNER: &[u8] = b"Advanced Micro Devices";
/// Lower-case name fragments of anti-cheat files and folders: EAC, BattlEye, XIGNCODE, nProtect GameGuard,
/// PunkBuster, EQU8. Not "vanguard": Riot's lives outside game folders, and the word names game files (Mass
/// Effect's Vanguard class).
const ANTICHEAT: [&str; 11] = [
    "easyanticheat",
    "battleye",
    "beservice",
    "start_protected_game.exe",
    "eac_launcher",
    "xigncode",
    "gameguard",
    "npgamemon",
    "punkbuster",
    "pbsvc",
    "equ8",
];
const MAX_DEPTH: usize = 5;

// Steam writes a quote inside a key or value as \" and a backslash as \\
static KV: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?s)"((?:[^"\\]|\\.)+)"\s+"((?:[^"\\]|\\.)*)""#).unwrap());
static KV_ESCAPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"\\(["\\])"#).unwrap());
static UPLAY_LAUNCH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"uplay://launch/(\d+)").unwrap());
// In a Wine prefix's system.reg: a Ubisoft game's two keys and the values naming its folder
static UBISOFT_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^\[.*\\(?:Ubisoft\\\\Launcher\\\\Installs\\\\|Uplay Install )(\d+)\]").unwrap()
});
static UBISOFT_DIR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?i)^"(?:InstallDir|InstallLocation)"="(.*)"\s*$"#).unwrap());
static ESCAPE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\(x[0-9a-fA-F]{1,4}|.)").unwrap());

/// One game the panel lists.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Game {
    pub appid: u64,
    pub name: String,
    pub install_dir: String,
    pub target_dir: String,
    pub ffx_dll: String,
    pub anticheat: bool,
    pub ffx_by_amd: bool,
}

/// The lines of a text file, each without its line end (`\n`, `\r\n` or `\r`); bytes that are no UTF-8 as paths.rs keeps
/// them.
fn lines(data: &[u8]) -> Vec<String> {
    let text = paths::decode(data)
        .replace("\r\n", "\n")
        .replace('\r', "\n");
    text.lines().map(str::to_owned).collect()
}

fn text(path: &Path) -> Option<String> {
    std::fs::read(path).ok().map(|d| lines(&d).join("\n"))
}

/// The values of `key` in one of Steam's text files, their escapes decoded.
fn values(text: &str, key: &str) -> Vec<String> {
    KV.captures_iter(text)
        .filter(|c| c[1].to_lowercase() == key)
        .map(|c| KV_ESCAPE.replace_all(&c[2], "$1").into_owned())
        .collect()
}

/// Steam library roots, the main one first.
pub fn libraries(steam_root: &Path) -> Vec<String> {
    let mut roots = vec![paths::text(steam_root)];
    let Some(text) = text(&steam_root.join("steamapps").join("libraryfolders.vdf")) else {
        return roots;
    };
    for path in values(&text, "path") {
        let real = dk::fs::realpath(&abs(&path));
        if !roots.iter().any(|r| dk::fs::realpath(&abs(r)) == real) {
            roots.push(path);
        }
    }
    roots
}

/// `os.path.abspath` for realpath, which wants an absolute path.
fn abs(path: &str) -> PathBuf {
    let path = paths::path(path);
    std::path::absolute(&path).unwrap_or(path)
}

/// A folder's entries as `os.scandir` gives them: (name, is a folder (links followed), is a link). Names stay as the
/// file system has them: a folder whose name is not UTF-8 is walked too (paths.rs keeps its name).
fn entries(dir: &Path) -> Option<Vec<(OsString, bool, bool)>> {
    let list = std::fs::read_dir(dir).ok()?;
    Some(
        list.flatten()
            .map(|e| {
                let link = e.file_type().is_ok_and(|t| t.is_symlink());
                let folder = match link {
                    true => std::fs::metadata(e.path()).is_ok_and(|m| m.is_dir()),
                    false => e.file_type().is_ok_and(|t| t.is_dir()),
                };
                (e.file_name(), folder, link)
            })
            .collect(),
    )
}

/// (directory with the FFX DLL, its name, anti-cheat seen) for one game: `os.walk` from the top, at most
/// MAX_DEPTH folders down, linked folders listed but not entered.
fn find_ffx(install_dir: &str) -> (Option<(String, String)>, bool) {
    let mut found = None;
    let mut anticheat = false;
    let slashes = |p: &[u8]| p.iter().filter(|b| **b == b'/').count();
    let base = slashes(install_dir.trim_end_matches('/').as_bytes());
    let mut todo = vec![paths::path(install_dir)];
    while let Some(root) = todo.pop() {
        let Some(list) = entries(&root) else {
            continue;
        };
        let (dirs, files): (Vec<_>, Vec<_>) = list.into_iter().partition(|(_, folder, _)| *folder);
        let lowered = |n: &OsString| n.to_string_lossy().to_lowercase();
        if dirs
            .iter()
            .chain(&files)
            .any(|(n, _, _)| ANTICHEAT.iter().any(|m| lowered(n).contains(m)))
        {
            anticheat = true;
        }
        if found.is_none()
            && let Some((hit, _, _)) = files
                .iter()
                // a dangling link is no DLL; one that cannot be looked at may be (as in Fsr4::still_in)
                .find(|(n, _, _)| {
                    FFX_DLLS.contains(&lowered(n).as_str())
                        && root.join(n).try_exists().unwrap_or(true)
                })
        {
            found = Some((paths::text(&root), hit.to_string_lossy().into_owned()));
        }
        if slashes(root.as_os_str().as_encoded_bytes()) - base >= MAX_DEPTH {
            continue;
        }
        // depth first, in listing order: pushed last to first
        for (name, _, link) in dirs.iter().rev() {
            if !link {
                todo.push(root.join(name));
            }
        }
    }
    (found, anticheat)
}

/// AMD named in the DLL's Authenticode certificates (`Some(false)` when unsigned); `None` when unreadable. Only a
/// prediction: AMD's library verifies the signature itself, this reads the signer's name.
fn amd_signed(path: &Path) -> Option<bool> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut head = Vec::with_capacity(4096);
    (&mut file).take(4096).read_to_end(&mut head).ok()?;
    let slice = |from: usize, len: usize| {
        head.get(from..)
            .map(|h| &h[..len.min(h.len())])
            .unwrap_or(&[])
    };
    let pe = {
        let raw = slice(0x3C, 4);
        let mut bytes = [0u8; 8];
        bytes[..raw.len()].copy_from_slice(raw);
        u64::from_le_bytes(bytes) as usize
    };
    if slice(0, 2) != b"MZ" || slice(pe, 4) != b"PE\0\0" {
        return None;
    }
    let opt = pe + 24;
    // data directory 4 (certificates) holds a file offset, not an RVA; PE32 and PE32+ differ in where it is
    let directories = opt
        + if slice(opt, 2) == b"\x0b\x01" {
            96
        } else {
            112
        };
    let at = directories + 4 * 8;
    let fields = head.get(at..at + 8)?; // struct.error past the end
    let offset = u32::from_le_bytes(fields[..4].try_into().ok()?);
    let size = u32::from_le_bytes(fields[4..].try_into().ok()?);
    if offset == 0 || size == 0 {
        return Some(false);
    }
    file.seek(SeekFrom::Start(u64::from(offset))).ok()?;
    let mut certificates = vec![];
    file.take(u64::from(size).min(1 << 20))
        .read_to_end(&mut certificates)
        .ok()?;
    Some(
        certificates
            .windows(AMD_SIGNER.len())
            .any(|w| w == AMD_SIGNER),
    )
}

/// False when a FidelityFX DLL AMD's library checks is signed by someone else: FSR 4 then probably fails.
fn ffx_by_amd(target_dir: &str) -> bool {
    let Ok(list) = std::fs::read_dir(paths::path(target_dir)) else {
        return true;
    };
    !list
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| FFX_DLLS.contains(&n.to_lowercase().as_str()))
        .any(|n| amd_signed(&paths::path(target_dir).join(n)) == Some(false))
}

/// One map of Steam's binary VDF (shortcuts.vdf) from `i`: (the map, keys in lower case; the offset after it).
fn binary_map(data: &[u8], mut i: usize, depth: usize) -> Option<(Map<String, Value>, usize)> {
    if depth > 900 {
        return None; // RecursionError
    }
    let mut out = Map::new();
    // a file that ends without its last 0x08 counts too, as for Steam
    while let Some(&kind) = data.get(i).filter(|k| **k != 0x08) {
        let end = i + 1 + data.get(i + 1..)?.iter().position(|b| *b == 0)?;
        let key = String::from_utf8_lossy(&data[i + 1..end]).to_lowercase();
        i = end + 1;
        let value = match kind {
            0x00 => {
                let (map, next) = binary_map(data, i, depth + 1)?;
                i = next;
                Value::Object(map)
            }
            0x01 => {
                let end = i + data.get(i..)?.iter().position(|b| *b == 0)?;
                let text = paths::decode(&data[i..end]);
                i = end + 1;
                Value::String(text)
            }
            0x02 => {
                // read unsigned: Steam's client and its app ids for shortcuts are the unsigned 32-bit value
                let raw = data.get(i..(i + 4).min(data.len())).unwrap_or(&[]);
                let mut bytes = [0u8; 4];
                bytes[..raw.len()].copy_from_slice(raw);
                i += 4;
                json!(u32::from_le_bytes(bytes))
            }
            // types no game's fields have (float, pointer, color; 64-bit numbers): skipped, the rest is read
            0x03 | 0x04 | 0x06 => {
                i += 4;
                continue;
            }
            0x07 | 0x0A => {
                i += 8;
                continue;
            }
            _ => return None,
        };
        out.insert(key, value);
    }
    Some((out, i + 1))
}

/// `os.path.splitext(os.path.basename(path))[0]`.
fn stem(path: &str) -> String {
    let base = path.rsplit('/').next().unwrap_or(path);
    match base.rfind('.') {
        Some(dot) if base[..dot].chars().any(|c| c != '.') => base[..dot].to_owned(),
        _ => base.to_owned(),
    }
}

/// Windows games added to Steam ("Add a Non-Steam Game"), for every Steam user: (appid, name, exe, options).
fn shortcuts(steam_root: &Path) -> Vec<(u64, String, String, String)> {
    let mut found = vec![];
    let Ok(users) = std::fs::read_dir(steam_root.join("userdata")) else {
        return found;
    };
    for user in users.flatten() {
        let path = user.path().join("config").join("shortcuts.vdf");
        let Ok(data) = std::fs::read(path) else {
            continue;
        };
        let Some((root, _)) = binary_map(&data, 0, 0) else {
            continue;
        };
        let Some(Value::Object(entries)) = root.get("shortcuts") else {
            continue;
        };
        for e in entries.values() {
            let Value::Object(e) = e else { continue };
            let (Some(Value::Number(appid)), Some(Value::String(exe))) =
                (e.get("appid"), e.get("exe"))
            else {
                continue;
            };
            let exe = exe.trim().trim_matches('"');
            // Proton runs only .exe shortcuts; Linux launchers (Heroic, Lutris, scripts) would point the walk at
            // their own folders or the home directory
            if exe.starts_with('/') && exe.to_lowercase().ends_with(".exe") {
                let text = |k: &str| match e.get(k) {
                    Some(Value::String(s)) => s.clone(),
                    _ => String::new(),
                };
                let name = match text("appname") {
                    name if name.is_empty() => paths::shown(&stem(exe)),
                    name => paths::shown(&name),
                };
                found.push((
                    appid.as_u64().unwrap_or(0),
                    name,
                    exe.to_owned(),
                    text("launchoptions"),
                ));
            }
        }
    }
    found
}

/// {Ubisoft game id: its folder as Windows sees it} from a Wine prefix's registry.
fn ubisoft_installs(prefix: &str) -> HashMap<String, String> {
    let mut found = HashMap::new();
    let Ok(data) = std::fs::read(paths::path(prefix).join("system.reg")) else {
        return found;
    };
    let mut game: Option<String> = None;
    for line in lines(&data) {
        if line.starts_with('[') {
            game = UBISOFT_KEY.captures(&line).map(|c| c[1].to_owned());
        } else if let Some(game) = &game
            && let Some(value) = UBISOFT_DIR.captures(&line)
        {
            // Wine writes non-ASCII as \x2019 and doubles backslashes
            let folder = ESCAPE.replace_all(&value[1], |c: &regex::Captures| {
                let m = &c[1];
                // `len(m[1]) > 1` counts characters: only `x` and its digits, never `\é`, take this branch
                match m.chars().nth(1).is_some() {
                    true => u32::from_str_radix(&m[1..], 16)
                        .ok()
                        .and_then(char::from_u32)
                        // no path has NUL, and in paths.rs it hides the next character: `..` past the check below
                        .filter(|c| *c != '\0')
                        .unwrap_or('\u{fffd}')
                        .to_string(),
                    false => m.to_owned(),
                }
            });
            found.entry(game.clone()).or_insert(folder.into_owned());
        }
    }
    found
}

/// `os.path.normpath` of an absolute path.
fn normpath(path: &str) -> String {
    let mut parts: Vec<&str> = vec![];
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    format!("/{}", parts.join("/"))
}

/// Where a shortcut's game is searched from: its .exe's folder, or None when the game cannot be told.
///
/// A shortcut that starts a launcher with a game's id (Non Steam Launchers runs upc.exe for every Ubisoft game) needs
/// that game's folder: all of its shortcuts share one .exe, and the walk from there would find any of its games.
fn shortcut_root(
    exe: &str,
    options: &str,
    registries: &mut HashMap<String, HashMap<String, String>>,
) -> Option<String> {
    let Some(game) = UPLAY_LAUNCH.captures(options) else {
        return Some(match exe.rfind('/') {
            Some(0) => "/".into(),
            Some(i) => exe[..i].to_owned(),
            None => String::new(),
        });
    };
    let (prefix, _) = exe.split_once("/drive_c/")?;
    let installs = registries
        .entry(prefix.to_owned())
        .or_insert_with(|| ubisoft_installs(prefix));
    let folder = installs
        .get(&game[1])
        .cloned()
        .unwrap_or_default()
        .replace('\\', "/");
    let (drive, rest) = folder.split_once(':')?;
    let rest = rest.trim_matches('/');
    // the registry is written by whatever runs in the prefix: no climbing out of a drive, no whole drive either
    if drive.chars().count() != 1 || rest.is_empty() || rest.split('/').any(|p| p == "..") {
        return None;
    }
    let drive = match drive.to_lowercase().as_str() {
        "c" => "drive_c".to_owned(),
        d => format!("dosdevices/{d}:"),
    };
    Some(normpath(&format!("{prefix}/{drive}/{rest}")))
}

fn game(
    appid: u64,
    name: String,
    install_dir: String,
    target: (String, String),
    anticheat: bool,
) -> Game {
    let ffx_by_amd = ffx_by_amd(&target.0);
    Game {
        appid,
        name,
        install_dir,
        target_dir: target.0,
        ffx_dll: target.1,
        anticheat,
        ffx_by_amd,
    }
}

/// Installed games with an FFX API DLL, sorted by name; `keep`: app ids with FSR 4 on.
pub fn scan(steam_root: &Path, keep: &HashSet<u64>) -> Vec<Game> {
    let mut games = vec![];
    for lib in libraries(steam_root) {
        let apps = paths::path(&lib).join("steamapps");
        let Ok(list) = std::fs::read_dir(&apps) else {
            continue;
        };
        let manifests: Vec<OsString> = list
            .flatten()
            .map(|e| e.file_name())
            .filter(|n| {
                let n = n.to_string_lossy();
                n.starts_with("appmanifest_") && n.ends_with(".acf")
            })
            .collect();
        for name in manifests {
            let Some(text) = text(&apps.join(&name)) else {
                continue;
            };
            let (appid, title, installdir) = (
                values(&text, "appid"),
                values(&text, "name"),
                values(&text, "installdir"),
            );
            let (Some(appid), Some(installdir)) = (appid.first(), installdir.first()) else {
                continue;
            };
            let Some(appid) = appid
                .bytes()
                .all(|b| b.is_ascii_digit())
                .then(|| appid.parse::<u64>().ok())
                .flatten()
            else {
                continue;
            };
            // installdir is a folder name in steamapps/common; anything path-like could lead out of the library
            if ["", ".", ".."].contains(&installdir.as_str())
                || installdir.contains('/')
                || installdir.contains('\\')
            {
                continue;
            }
            let install_dir = paths::text(&apps.join("common").join(paths::path(installdir)));
            if !paths::path(&install_dir).is_dir() {
                continue;
            }
            let (target, anticheat) = find_ffx(&install_dir);
            if let Some(target) = target {
                // Steam names some games only "appid_588650" (Dead Cells): that is no name
                let title = title.first().filter(|t| **t != format!("appid_{appid}"));
                let title = paths::shown(title.unwrap_or(installdir));
                games.push(game(appid, title, install_dir, target, anticheat));
            }
        }
    }
    // A shortcut is searched from its root down. One game folder belongs to one entry: two app ids over the same
    // files would undo each other's setup. A shortcut with FSR 4 on (keep) holds its folder, else the one whose root
    // is deepest, i.e. closest to the game: a launcher's shortcut (Ubisoft Connect, whose games sit below it) gets
    // only games that have no shortcut of their own.
    let mut seen: HashSet<PathBuf> = games
        .iter()
        .map(|g| dk::fs::realpath(&abs(&g.target_dir)))
        .collect();
    let mut ids: HashSet<u64> = games.iter().map(|g| g.appid).collect();
    let mut registries = HashMap::new();
    let mut rooted: Vec<(u64, String, String)> = shortcuts(steam_root)
        .into_iter()
        .filter_map(|(appid, name, exe, options)| {
            shortcut_root(&exe, &options, &mut registries).map(|root| (appid, name, root))
        })
        .filter(|(_, _, root)| !root.is_empty())
        .collect();
    rooted.sort_by_key(|(appid, _, root)| {
        let depth = normpath(root).matches('/').count();
        (!keep.contains(appid), std::cmp::Reverse(depth))
    });
    for (appid, title, install_dir) in rooted {
        if ids.contains(&appid) || !paths::path(&install_dir).is_dir() {
            continue;
        }
        let (target, anticheat) = find_ffx(&install_dir);
        if let Some(target) = target {
            let real = dk::fs::realpath(&abs(&target.0));
            if seen.insert(real) {
                ids.insert(appid);
                games.push(game(appid, title, install_dir, target, anticheat));
            }
        }
    }
    games.sort_by_key(|g| g.name.to_lowercase());
    games
}

#[cfg(all(test, unix))] // paths with '/', as on the device
mod tests;
