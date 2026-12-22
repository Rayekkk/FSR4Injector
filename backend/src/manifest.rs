// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! manifest.json, the list of games set up: the only record of what the plugin put into game folders.
//!
//! A damaged list comes back from its last-good copy. Without one it is read field by field: a value of a wrong kind
//! costs that field only, and what is no whole record of a game (its folder or its files cannot be read) stays in the
//! file as it was, while that game is refused every change and the others work. A file that is no list at all (or
//! cannot be read) blocks every change: `problem` says why and nothing is saved over it, so the record is never lost.

use std::path::{Path, PathBuf};

use dk::Error;
use indexmap::IndexMap;
use serde_json::{Map, Value, json};

use crate::env::Fingerprint;

/// Files by name with their SHA-256.
pub type Files = IndexMap<String, String>;

/// Why FSR 4 did not work in the last judged session, and when that session started (epoch s).
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub since: f64,
    pub reason: String,
}

/// One game set up.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Entry {
    /// The folder our files are in (paths.rs says how one that is not UTF-8 is written).
    pub target_dir: String,
    /// The files we put there.
    pub files: Files,
    /// The user's launch options, to give back.
    pub launch_original: String,
    /// The launch options we gave to Steam ("" is ours, emptied); None: the user manages them.
    pub launch_applied: Option<String>,
    pub enabled_at: Option<String>,
    /// Sessions in a row in which our DLL was not loaded.
    pub missed: Option<u64>,
    /// What FSR 4 was last confirmed working with.
    pub verified: Option<Fingerprint>,
    pub failed: Option<Failure>,
    /// A turn-on of a new or moved game that never finished (a crash or power loss while its files were written; the
    /// flag goes when it completes) or a turn-off that could not delete every file: the game is off, and
    /// finish_pending takes its files out.
    pub pending: bool,
    /// The entry as the file has it: saving changes the fields that are different now and leaves the rest.
    saved: Map<String, Value>,
}

/// A text; a number in its place counts as its digits, anything else as "".
pub fn text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

/// A switch; a number in its place counts as on unless it is 0, anything else as off.
pub fn flag(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(on)) => *on,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|n| n != 0.0),
        _ => false,
    }
}

impl Entry {
    /// A game about to be set up: recorded as not on until its files are there.
    pub fn new(target_dir: &str, launch_original: &str) -> Self {
        let saved = json!({"target_dir": target_dir, "files": {}, "launch_original": launch_original, "pending": true});
        Self::read(&saved).unwrap_or_default()
    }

    /// None: without its folder and all its files the record cannot be acted on.
    fn read(value: &Value) -> Option<Self> {
        let saved = value.as_object()?;
        let target_dir = saved
            .get("target_dir")?
            .as_str()
            .filter(|d| !d.is_empty())?;
        let files = saved.get("files")?.as_object()?.iter();
        let files: Option<Files> = files
            .map(|(name, sha)| Some((name.clone(), sha.as_str()?.to_owned())))
            .collect();
        let failure = |failed: &Value| {
            Some(Failure {
                since: failed.get("since")?.as_f64()?,
                reason: failed.get("reason")?.as_str()?.to_owned(),
            })
        };
        let string = |key: &str| saved.get(key).and_then(Value::as_str).map(str::to_owned);
        Some(Self {
            target_dir: target_dir.to_owned(),
            files: files?,
            launch_original: string("launch_original").unwrap_or_default(),
            // of another kind: still ours, so turning off takes our entry out of the options
            launch_applied: match saved.get("launch_applied") {
                None | Some(Value::Null) => None,
                Some(applied) => Some(applied.as_str().unwrap_or_default().to_owned()),
            },
            enabled_at: string("enabled_at"),
            missed: saved
                .get("missed")
                .and_then(Value::as_f64)
                .map(|n| n as u64),
            verified: saved.get("verified").and_then(Fingerprint::read),
            failed: saved.get("failed").and_then(failure),
            pending: flag(saved.get("pending")),
            saved: saved.clone(),
        })
    }

    /// The entry as the file gets it. Keys that are new go to the end in this order, as every version wrote them.
    fn write(&mut self) -> Value {
        let was = Self::read(&Value::Object(self.saved.clone())).unwrap_or_default();
        let pending = self.pending.then_some(true);
        let mut set = |key: &str, changed: bool, value: Value| {
            if changed && value.is_null() {
                self.saved.shift_remove(key);
            } else if changed {
                self.saved.insert(key.to_owned(), value);
            }
        };
        let failed = |f: &Failure| json!({"since": f.since, "reason": f.reason});
        set(
            "target_dir",
            self.target_dir != was.target_dir,
            json!(self.target_dir),
        );
        set("files", self.files != was.files, json!(self.files));
        set(
            "launch_original",
            self.launch_original != was.launch_original,
            json!(self.launch_original),
        );
        set("pending", self.pending != was.pending, json!(pending));
        set(
            "launch_applied",
            self.launch_applied != was.launch_applied,
            json!(self.launch_applied),
        );
        set(
            "enabled_at",
            self.enabled_at != was.enabled_at,
            json!(self.enabled_at),
        );
        set("missed", self.missed != was.missed, json!(self.missed));
        set(
            "verified",
            self.verified != was.verified,
            json!(self.verified),
        );
        set(
            "failed",
            self.failed != was.failed,
            json!(self.failed.as_ref().map(failed)),
        );
        Value::Object(self.saved.clone())
    }

    /// The game's own FidelityFX path (FSR 3.1+). deliberate: written but not read, the 1.x form of the list stays.
    pub fn set_mode(&mut self) {
        self.saved.entry("mode").or_insert_with(|| json!("native"));
    }
}

/// The app id a key of the list stands for.
pub fn app_id(key: &str) -> Option<u64> {
    key.trim().parse().ok()
}

/// What every version wrote; anything else is damage, and the last-good copy is better.
fn check(list: &Value) -> Result<(), String> {
    dk::json::require_object(list)?;
    for (key, entry) in list.as_object().into_iter().flatten() {
        let files = entry.get("files").and_then(Value::as_object);
        let applied = entry.get("launch_applied").unwrap_or(&Value::Null);
        let good = !key.is_empty()
            && key.bytes().all(|b| b.is_ascii_digit())
            && entry.get("target_dir").is_some_and(Value::is_string)
            && files.is_some_and(|f| f.values().all(Value::is_string))
            && entry.get("launch_original").is_none_or(Value::is_string)
            && matches!(applied, Value::Null | Value::Bool(false) | Value::String(_));
        if !good {
            return Err(format!("entry {key:?} is not a game set up by this plugin"));
        }
    }
    Ok(())
}

/// A damaged list without a good copy, when it still is one: an object with an app id among its keys.
fn damaged_list(path: &Path) -> Option<Map<String, Value>> {
    let data = dk::fs::read_bytes(path, dk::fs::MAX_JSON_BYTES, None).ok()?;
    match dk::json::parse(&data, None).ok()? {
        Value::Object(list) if list.keys().any(|key| app_id(key).is_some()) => Some(list),
        _ => None,
    }
}

#[derive(Clone)]
pub struct Manifest {
    path: PathBuf,
    /// The games set up by app id, in the file's order.
    pub entries: IndexMap<u64, Entry>,
    /// What is no whole record of a game, and a second record of one: kept in the file as it is, and nothing is done
    /// with it.
    pub unread: Map<String, Value>,
    pub problem: String,
    pub recovered: String,
}

impl Manifest {
    pub fn open(path: PathBuf) -> Self {
        let mut manifest = Self {
            path,
            entries: IndexMap::new(),
            unread: Map::new(),
            problem: String::new(),
            recovered: String::new(),
        };
        let options = dk::fs::Json {
            validate: Some(&check),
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
        if matches!(loaded.status, Status::Lost | Status::Recovered) {
            manifest.recovered = loaded.detail;
        }
        let mut list = match loaded.value {
            Value::Object(list) => list,
            _ => Map::new(),
        };
        if loaded.status == Status::Lost {
            match damaged_list(&manifest.path) {
                Some(damaged) => list = damaged,
                None => {
                    manifest.problem =
                        "The list of games set up is damaged, so no game can be changed. \
                                        It is kept as it is; the Decky log has the details."
                            .into();
                }
            }
        }
        for (key, value) in list {
            let appid = app_id(&key).filter(|id| {
                !manifest.entries.contains_key(id) && manifest.may_change(*id).is_ok()
            });
            match (appid, Entry::read(&value)) {
                (Some(appid), Some(entry)) => {
                    manifest.entries.insert(appid, entry);
                }
                _ => {
                    manifest.unread.insert(key, value);
                }
            }
        }
        manifest
    }

    /// Refuses a change while the list cannot be read, and of a game whose only record cannot: a new one beside it
    /// would forget the files it has.
    pub fn may_change(&self, appid: u64) -> Result<(), Error> {
        if !self.problem.is_empty() {
            return Err(Error::refusal(self.problem.clone()));
        }
        let unread = self.unread.keys().any(|key| app_id(key) == Some(appid));
        if unread && !self.entries.contains_key(&appid) {
            return Err(Error::refusal(
                "The plugin's record of this game is damaged, so FSR4 cannot be turned on or off for it. The record \
                 and the files in the game folder are kept as they are; the Decky log has the details.",
            ));
        }
        Ok(())
    }

    /// The list as the file has it now: a change that stopped halfway saved what it did there.
    pub fn read_again(&self) -> Self {
        Self::open(self.path.clone())
    }

    pub fn save(&mut self) -> Result<(), Error> {
        if !self.problem.is_empty() {
            return Err(Error::refusal(self.problem.clone()));
        }
        let mut list = Map::new();
        for (appid, entry) in &mut self.entries {
            let mut key = appid.to_string();
            while self.unread.contains_key(&key) {
                key.insert(0, '0'); // the second record of this game has the plain key
            }
            list.insert(key, entry.write());
        }
        list.extend(self.unread.clone());
        dk::fs::write_json(&self.path, &Value::Object(list), &Default::default())?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::service::tests::TempDir;

    /// The list opened from this text, and what a save then writes.
    fn opened(text: &str) -> (Manifest, String) {
        let dir = TempDir::new();
        let path = dir.join("manifest.json");
        std::fs::write(&path, text).unwrap();
        let mut manifest = Manifest::open(path.clone());
        assert_eq!(manifest.problem, "", "{text}");
        manifest.save().unwrap();
        (manifest, std::fs::read_to_string(path).unwrap())
    }

    #[test]
    fn a_list_of_every_released_version_is_read_and_written_back() {
        for (version, text) in [
            ("1.0.0", include_str!("testdata/manifest-1.0.0.json")),
            ("1.4.0", include_str!("testdata/manifest-1.4.0.json")),
        ] {
            let (manifest, written) = opened(text);
            assert_eq!(written.trim_end(), text.trim_end(), "{version}");
            assert!(manifest.unread.is_empty());
            let on = &manifest.entries[&1091500];
            assert_eq!(
                on.target_dir,
                "/home/deck/.local/share/Steam/steamapps/common/Cyberpunk 2077/bin/x64"
            );
            assert_eq!(on.files.len(), 3);
            assert_eq!(on.launch_original, "gamemoderun %command%");
            assert_eq!(
                on.launch_applied.as_deref(),
                Some("WINEDLLOVERRIDES=amdxc64=n,b gamemoderun %command%")
            );
            assert_eq!(on.verified.as_ref().unwrap().steamos, "3.7.13 (20250630.1)");
            assert!(!on.pending && on.failed.is_none());
            assert_eq!(on.missed, (version == "1.4.0").then_some(1));
            // the launch options left to the user
            assert_eq!(manifest.entries[&1245620].launch_applied, None);
        }
    }

    #[test]
    fn one_field_of_a_wrong_kind_costs_only_that_field() {
        const GOOD: &str = r#"{"target_dir": "/g", "files": {"amdxc64.dll": "ab", "fsr4injector.gpu": "cd"}, "launch_original": "-x", "launch_applied": "y", "enabled_at": "z", "missed": 1, "failed": {"since": 2, "reason": "r"}, "mine": [1]}"#;
        let good: Value = serde_json::from_str(GOOD).unwrap();
        let want = opened(&json!({"70": good}).to_string()).0.entries[&70].clone();
        for (key, bad) in [
            ("launch_original", json!(null)),
            ("launch_applied", json!(5)),
            ("enabled_at", json!({})),
            ("missed", json!("1")),
            ("failed", json!({"since": "2"})),
            ("verified", json!(7)),
            ("pending", json!("no")),
        ] {
            let mut entry = good.clone();
            entry[key] = bad;
            let list = json!({"70": entry, "71": good});
            let (manifest, written) = opened(&list.to_string());
            assert_eq!(
                serde_json::from_str::<Value>(&written).unwrap(),
                list,
                "{key}"
            );
            assert_eq!(manifest.entries[&71], want, "{key}");
            let mut read = manifest.entries[&70].clone();
            match key {
                "launch_original" => assert_eq!(
                    std::mem::replace(&mut read.launch_original, "-x".into()),
                    ""
                ),
                "launch_applied" => {
                    assert_eq!(read.launch_applied.replace("y".into()).unwrap(), "")
                }
                "enabled_at" => assert_eq!(read.enabled_at.replace("z".into()), None),
                "missed" => assert_eq!(read.missed.replace(1), None),
                "failed" => assert_eq!(
                    std::mem::replace(&mut read.failed, want.failed.clone()),
                    None
                ),
                _ => {}
            }
            read.saved = want.saved.clone();
            assert_eq!(read, want, "{key}");
        }
        // what is no whole record stays in the file, also when the others change
        let list = json!({"70": good, "71": {"target_dir": 5}, "x": good, "72": 1,
                          "73": {"target_dir": "/g", "files": {"amdxc64.dll": 5}}});
        let (mut manifest, _) = opened(&list.to_string());
        assert_eq!(manifest.entries.len(), 1);
        manifest.entries.shift_remove(&70);
        let dir = TempDir::new();
        manifest.path = dir.join("manifest.json");
        manifest.save().unwrap();
        let written: Value =
            serde_json::from_slice(&std::fs::read(&manifest.path).unwrap()).unwrap();
        let mut want = list;
        want.as_object_mut().unwrap().shift_remove("70");
        assert_eq!(written, want);
        assert!(manifest.may_change(70).is_ok());
        for appid in 71..=73 {
            assert!(
                manifest.may_change(appid).unwrap_err().is_refusal(),
                "{appid}"
            );
        }
    }

    #[test]
    fn a_change_leaves_what_it_does_not_touch_as_it_was() {
        // written by hand: another order, keys of a later version, a count as 1.0
        let (mut manifest, _) = opened(
            r#"{" 070 ": {"later": {"a": 1}, "files": {"amdxc64.dll": "ab", "fsr4injector.gpu": "cd"}, "target_dir": "/g", "pending": 0, "missed": 1.0}}"#,
        );
        let entry = &mut manifest.entries[&70];
        assert_eq!((entry.missed, entry.pending), (Some(1), false));
        entry.files.insert("fsr4injector.gpu".into(), "ef".into());
        entry.launch_applied = Some("y".into());
        assert_eq!(
            entry.write().to_string(),
            r#"{"later":{"a":1},"files":{"amdxc64.dll":"ab","fsr4injector.gpu":"ef"},"target_dir":"/g","pending":0,"missed":1.0,"launch_applied":"y"}"#
        );
        // written once more: nothing left to change
        let entry = entry.write();
        assert_eq!(manifest.entries[&70].write(), entry);
    }
    #[test]
    fn a_second_record_of_a_game_never_replaces_the_first() {
        let entry = |folder: &str| json!({"target_dir": folder, "files": {}});
        for (first, second) in [("100", "100 "), ("070", "70"), ("70", "070")] {
            let text = json!({first: entry("/a"), second: entry("/b")}).to_string();
            let (manifest, written) = opened(&text);
            let folders = |m: &Manifest| -> Vec<String> {
                m.entries.values().map(|e| e.target_dir.clone()).collect()
            };
            assert_eq!(folders(&manifest), ["/a"], "{text}");
            assert_eq!(manifest.unread[second], entry("/b"), "{text}");
            // and stays the first one in the file
            let (again, _) = opened(&written);
            assert_eq!(folders(&again), ["/a"], "{written}");
            assert_eq!(again.unread, manifest.unread, "{written}");
        }
        // a damaged first one is not replaced either
        let (manifest, _) = opened(&json!({"70": {}, "070": entry("/b")}).to_string());
        assert!(manifest.entries.is_empty() && manifest.may_change(70).is_err());
    }

    #[test]
    fn a_file_that_is_no_list_says_so() {
        for text in [
            r#"{"version": 2, "games": {"70": {}}}"#,
            r#"{"x": 1}"#,
            "[]",
            "{",
        ] {
            let dir = TempDir::new();
            let path = dir.join("manifest.json");
            std::fs::write(&path, text).unwrap();
            let mut manifest = Manifest::open(path.clone());
            assert!(manifest.problem.contains("is damaged"), "{text}");
            assert!(manifest.save().unwrap_err().is_refusal());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }
}
