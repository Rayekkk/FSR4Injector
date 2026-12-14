// SPDX-License-Identifier: BSD-3-Clause
//! Launch options and verdicts against what Python 1.4.0 computes (golden.rs), and the rules of game folders: only
//! files we wrote, removed only while their SHA matches, never through a link.

use super::*;
use crate::golden;

#[test]
fn launch_options_match_python() {
    for (options, watermark, want) in golden::WITH_TOKEN {
        assert_eq!(
            with_token(options, *watermark),
            *want,
            "{options:?} {watermark}"
        );
    }
    for (options, want) in golden::HAS_TOKEN {
        assert_eq!(has_token(options), *want, "{options:?}");
    }
    for (current, original, applied, want) in golden::WITHOUT_TOKEN {
        let got = without_token(current, &json!(original), &json!(applied)).unwrap();
        assert_eq!(got, json!(want), "{current:?} {original:?} {applied:?}");
    }
}

fn status(text: &str) -> Option<Map<String, Value>> {
    serde_json::from_str::<Value>(text)
        .unwrap()
        .as_object()
        .cloned()
}

#[test]
fn verdicts_match_python() {
    for (text, verdict_want, reason) in golden::VERDICTS {
        let s = status(text);
        assert_eq!(
            verdict(s.as_ref()),
            (*verdict_want, (*reason).to_owned()),
            "{text}"
        );
    }
    for (text, start, options, managed, verdict_want, reason, running) in golden::SESSIONS {
        let s = status(text);
        let got = session_verdict(s.as_ref(), *start, &json!(options), *managed).unwrap();
        assert_eq!(
            got,
            (*verdict_want, (*reason).to_owned()),
            "{text} {start} {options}"
        );
        let model = running_model(s.as_ref(), Some(*start)).unwrap_or_default();
        assert_eq!(model, *running, "{text} {start}");
    }
    assert_eq!(running_model(None, None), None);
}

/// A game folder, the plugin's files and an empty manifest in a fresh folder.
struct Setup {
    dir: crate::tests::TempDir,
    manifest: Manifest,
    shim: PathBuf,
    ffx: PathBuf,
    game: PathBuf,
}

fn setup() -> Setup {
    let dir = crate::tests::TempDir::new();
    let game = dir.join("game");
    std::fs::create_dir_all(&game).unwrap();
    std::fs::create_dir_all(dir.join("data")).unwrap();
    let (shim, ffx) = (dir.join("shim.dll"), dir.join("data/amdxcffx64.dll"));
    std::fs::write(&shim, "shim v1").unwrap();
    std::fs::write(&ffx, "amd library").unwrap();
    let manifest = Manifest::open(dir.join("settings/manifest.json"));
    Setup {
        dir,
        manifest,
        shim,
        ffx,
        game,
    }
}

const GPU_INFO: &str = r#"{"device": 5390, "family": 150, "rev": 20, "model": "INT8_LITE"}"#;

fn enable_in(s: &mut Setup, options: &str, launch: bool) -> Result<Value, Error> {
    let target = Target {
        appid: "70".into(),
        target_dir: s.game.to_str().unwrap(),
    };
    let gpu: Value = serde_json::from_str(GPU_INFO).unwrap();
    enable(
        &mut s.manifest,
        &target,
        &s.shim,
        &s.ffx,
        &json!(options),
        &gpu,
        launch,
        false,
    )
}

fn listing(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn enable_then_disable_restores_the_folder_and_the_options() {
    let mut s = setup();
    std::fs::write(s.game.join("game.exe"), "x").unwrap();
    let options = enable_in(&mut s, "-dx12", true).unwrap();
    assert_eq!(
        options,
        json!("WINEDLLOVERRIDES=amdxc64=n,b %command% -dx12")
    );
    assert_eq!(
        listing(&s.game),
        [
            "amdxc64.dll",
            "amdxcffx64.dll",
            "fsr4injector.gpu",
            "game.exe"
        ]
    );
    assert_eq!(
        std::fs::read_to_string(s.game.join(GPU)).unwrap(),
        "5390 150 20\n"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let (a, b) = (
            std::fs::metadata(&s.ffx).unwrap(),
            std::fs::metadata(s.game.join(FFX)).unwrap(),
        );
        assert_eq!(a.ino(), b.ino(), "one hard-linked copy of AMD's library");
    }
    let saved: Value =
        serde_json::from_slice(&std::fs::read(s.dir.join("settings/manifest.json")).unwrap())
            .unwrap();
    let entry = &saved["70"];
    assert_eq!(entry["launch_original"], "-dx12");
    assert_eq!(entry["mode"], "native");
    assert_eq!(entry["files"].as_object().unwrap().len(), 3);
    let keys: Vec<&String> = entry.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "target_dir",
            "files",
            "launch_original",
            "mode",
            "launch_applied",
            "enabled_at"
        ]
    );
    // the shim leaves its status; a status file goes with the rest
    std::fs::write(s.game.join(STATUS), "{}").unwrap();
    let result = disable(&mut s.manifest, &json!(70.0), &options).unwrap();
    assert_eq!(result["launch_options"], "-dx12");
    assert_eq!(result["kept"], json!([]));
    assert_eq!(listing(&s.game), ["game.exe"]);
    assert!(s.manifest.entries.is_empty());
    // a game not set up: the options as they are
    let result = disable(&mut s.manifest, &json!(71), &json!("  a  ")).unwrap();
    assert_eq!(result["launch_options"], "a");
    assert_eq!(
        disable(&mut s.manifest, &json!([1]), &json!(""))
            .unwrap_err()
            .name(),
        "TypeError"
    );
}

#[test]
fn a_foreign_file_stops_the_install_and_a_changed_one_stays() {
    let mut s = setup();
    std::fs::write(s.game.join(SHIM), "someone else's").unwrap();
    let e = enable_in(&mut s, "", true).unwrap_err();
    assert_eq!(
        (e.name(), e.message()),
        (
            "InstallError",
            "amdxc64.dll already exists in the game folder and is not ours; leaving it alone"
        )
    );
    assert!(s.manifest.entries.is_empty());
    std::fs::remove_file(s.game.join(SHIM)).unwrap();
    enable_in(&mut s, "", false).unwrap();
    std::fs::write(s.game.join(SHIM), "edited by the user").unwrap();
    let result = disable(&mut s.manifest, &json!(70), &json!(" x ")).unwrap();
    assert_eq!(result["kept"], json!(["amdxc64.dll"]));
    assert_eq!(
        result["launch_options"], "x",
        "hands-off: the options as the panel sent them"
    );
    assert_eq!(listing(&s.game), ["amdxc64.dll"]);
}

#[test]
fn a_plugin_update_refreshes_only_our_own_shim() {
    let mut s = setup();
    enable_in(&mut s, "", true).unwrap();
    std::fs::write(&s.shim, "shim v2").unwrap();
    assert_eq!(refresh_shim(&mut s.manifest, &s.shim).unwrap(), 1);
    assert_eq!(
        std::fs::read_to_string(s.game.join(SHIM)).unwrap(),
        "shim v2"
    );
    assert_eq!(refresh_shim(&mut s.manifest, &s.shim).unwrap(), 0);
    std::fs::write(s.game.join(SHIM), "the user's").unwrap();
    std::fs::write(&s.shim, "shim v3").unwrap();
    assert_eq!(refresh_shim(&mut s.manifest, &s.shim).unwrap(), 0);
    assert_eq!(
        std::fs::read_to_string(s.game.join(SHIM)).unwrap(),
        "the user's"
    );
}

#[test]
#[cfg(unix)]
fn a_link_in_the_game_folder_is_never_written_through() {
    let mut s = setup();
    let outside = s.dir.join("outside.dll");
    std::fs::write(&outside, "keep").unwrap();
    std::os::unix::fs::symlink(&outside, s.game.join(GPU)).unwrap();
    // its SHA is not ours: refused before anything is written
    assert_eq!(
        enable_in(&mut s, "", true).unwrap_err().name(),
        "InstallError"
    );
    std::fs::remove_file(s.game.join(GPU)).unwrap();
    std::os::unix::fs::symlink(s.dir.join("nowhere"), s.game.join(GPU)).unwrap();
    let e = enable_in(&mut s, "", true).unwrap_err();
    assert_eq!(
        e.message(),
        "a file the plugin writes is a link in the game folder; leaving it alone"
    );
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
    assert!(!s.dir.join("nowhere").exists());
    // what was written before is recorded, so it can be undone
    assert_eq!(
        s.manifest.entries["70"]["files"].as_object().unwrap().len(),
        2
    );
    // a game folder that is itself a link (moved to another drive) works
    let mut s = setup();
    let moved = s.dir.join("sd/game");
    std::fs::create_dir_all(&moved).unwrap();
    std::fs::remove_dir(&s.game).unwrap();
    std::os::unix::fs::symlink(&moved, &s.game).unwrap();
    enable_in(&mut s, "", true).unwrap();
    assert_eq!(listing(&moved).len(), 3);
}

#[test]
fn the_watermark_switch_keeps_the_users_own() {
    let mut s = setup();
    enable_in(&mut s, "FSR_WATERMARK=1 %command%", true).unwrap();
    let on = set_watermark(
        &mut s.manifest,
        &json!(70),
        &json!("WINEDLLOVERRIDES=amdxc64=n,b FSR_WATERMARK=1 %command%"),
        false,
    );
    assert_eq!(
        on.unwrap().unwrap(),
        "WINEDLLOVERRIDES=amdxc64=n,b FSR_WATERMARK=1 %command%"
    );
    assert_eq!(
        set_watermark(&mut s.manifest, &json!(71), &json!(""), true).unwrap(),
        None
    );
    let mut s = setup();
    enable_in(&mut s, "", false).unwrap();
    assert_eq!(
        set_watermark(&mut s.manifest, &json!(70), &json!(""), true).unwrap(),
        None,
        "hands-off games are the user's"
    );
}

#[test]
fn a_damaged_manifest_blocks_changes() {
    let s = setup();
    std::fs::create_dir_all(s.dir.join("settings")).unwrap();
    std::fs::write(
        s.dir.join("settings/manifest.json"),
        r#"{"70": {"target_dir": 5, "files": {}}}"#,
    )
    .unwrap();
    let manifest = Manifest::open(s.dir.join("settings/manifest.json"));
    assert!(
        manifest
            .problem
            .starts_with("The list of games set up is damaged")
    );
    assert!(
        manifest
            .recovered
            .contains("not a game set up by this plugin"),
        "{}",
        manifest.recovered
    );
    assert_eq!(manifest.save().unwrap_err().name(), "InstallError");
    // keys as Python's int(): 070 is 70, and the old format without "mode" loads
    std::fs::write(
        s.dir.join("settings/manifest.json"),
        r#"{"070": {"target_dir": "/g", "files": {"amdxc64.dll": "ab"}, "launch_applied": null}}"#,
    )
    .unwrap();
    let manifest = Manifest::open(s.dir.join("settings/manifest.json"));
    assert_eq!(manifest.problem, "");
    assert_eq!(manifest.key(&json!(true)).unwrap(), None);
    assert_eq!(manifest.key(&json!(70)).unwrap(), Some("70".into()));
}

#[test]
fn dates_read_as_strptime_reads_them() {
    let at = |s: &str| epoch(Some(&json!(s)));
    assert_eq!(at("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(at("2026-10-10T10:10:10Z"), Some(1791627010));
    assert_eq!(at("2024-02-29t1:2:3z"), Some(1709168523));
    assert_eq!(at("2023-02-29T00:00:00Z"), None);
    assert_eq!(at("2026-10-10T10:10:10"), None);
    assert_eq!(epoch(Some(&json!(5))), None);
}

#[test]
fn only_the_temp_names_we_ever_wrote_are_leftovers() {
    use std::ffi::OsStr;
    for name in [
        "amdxcffx64.dll.0123456789ab.fsr4i-tmp",
        "amdxcffx64.dll.fsr4i-tmp",
        "amdxc64.dll.fsr4i-tmp",
        "fsr4injector.gpu.fsr4i-tmp",
    ] {
        assert!(is_leftover(OsStr::new(name)), "{name}");
    }
    for name in [
        "amdxcffx64.dll",
        "amdxcffx64.dll.0123456789AB.fsr4i-tmp",
        "amdxcffx64.dll.0123456789a.fsr4i-tmp",
        "amdxcffx64.dll.0123456789abc.fsr4i-tmp",
        "amdxc64.dll.0123456789ab.fsr4i-tmp",
        "other.dll.fsr4i-tmp",
        "amdxcffx64.dll.0123456789ab.fsr4i-tmp.bak",
        ".amdxcffx64.dll.0123456789ab.fsr4i-tmp",
        "fsr4i-tmp",
    ] {
        assert!(!is_leftover(OsStr::new(name)), "{name}");
    }
}

#[test]
fn leftover_temp_files_are_removed_and_nothing_else() {
    let s = setup();
    let other = s.dir.join("other");
    std::fs::create_dir_all(&other).unwrap();
    for (folder, name) in [
        (&s.game, "amdxcffx64.dll.0123456789ab.fsr4i-tmp"),
        (&s.game, "amdxcffx64.dll.ba9876543210.fsr4i-tmp"),
        (&other, "amdxc64.dll.fsr4i-tmp"),
    ] {
        std::fs::write(folder.join(name), "left").unwrap();
    }
    std::fs::write(s.game.join("amdxcffx64.dll"), "the game's").unwrap();
    std::fs::write(s.game.join("notes.fsr4i-tmp"), "not ours").unwrap();
    // a folder with the name is not a file
    std::fs::create_dir(s.game.join("fsr4injector.gpu.fsr4i-tmp")).unwrap();
    let missing = s.dir.join("gone");
    assert_eq!(
        remove_leftovers([s.game.as_path(), other.as_path(), missing.as_path()]),
        3
    );
    assert_eq!(
        listing(&s.game),
        [
            "amdxcffx64.dll",
            "fsr4injector.gpu.fsr4i-tmp",
            "notes.fsr4i-tmp"
        ]
    );
    assert!(listing(&other).is_empty());
    assert_eq!(remove_leftovers([s.game.as_path()]), 0);
}

#[test]
#[cfg(unix)]
fn a_leftover_name_that_is_a_link_is_left_alone() {
    let s = setup();
    let outside = s.dir.join("outside.dll");
    std::fs::write(&outside, "keep").unwrap();
    let link = s.game.join("amdxcffx64.dll.0123456789ab.fsr4i-tmp");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    assert_eq!(remove_leftovers([s.game.as_path()]), 0);
    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read_to_string(&outside).unwrap(), "keep");
}
