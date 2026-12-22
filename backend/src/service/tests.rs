// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//! The panel's calls end to end, on a plugin pointed at a temp folder.

use std::rc::Rc;

use dk::plugin::Plugin;
use dk::rpc::Ready;

use super::*;
use crate::plugin;

/// A folder of its own for each test, removed afterwards.
pub(crate) struct TempDir(pub PathBuf);

impl TempDir {
    pub(crate) fn new() -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("fsr4-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub(crate) fn join(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn paths(dir: &TempDir) -> Paths {
    for folder in ["home", "plugin/bin", "settings", "data", "dri", "drm"] {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
    }
    std::fs::write(dir.join("plugin/plugin.json"), r#"{"version": "9.9.9"}"#).unwrap();
    std::fs::write(dir.join("plugin/bin/amdxc64.dll"), "shim").unwrap();
    Paths {
        home: dir.join("home"),
        plugin_dir: dir.join("plugin"),
        settings_dir: dir.join("settings"),
        data_dir: dir.join("data"),
        os_release: dir.join("os-release"),
        dri: dir.join("dri"),
        sysfs: dir.join("drm"),
    }
}

/// A started plugin (without its startup scan); calls run on their own runtime.
fn started(dir: &TempDir) -> (Rc<Fsr4>, Plugin) {
    let fsr4 = Rc::new(Fsr4::new(paths(dir)));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(fsr4.start());
    let ready = Ready::new();
    ready.set();
    (fsr4.clone(), plugin(fsr4, ready))
}

#[test]
fn the_state_has_the_fields_the_panel_reads() {
    let dir = TempDir::new();
    let (_, plugin) = started(&dir);
    let answer = plugin.call("get_state", vec![]).unwrap();
    assert_eq!(answer["ok"], true);
    let state = &answer["state"];
    let keys: Vec<&String> = state.as_object().unwrap().keys().collect();
    assert_eq!(
        keys,
        [
            "version",
            "home",
            "dll_ready",
            "shim_ready",
            "gpu",
            "recipe",
            "eula_url",
            "download",
            "settings",
            "copy_options",
            "scanned",
            "error",
            "games"
        ]
    );
    assert_eq!(state["version"], "9.9.9");
    assert_eq!(state["shim_ready"], true);
    assert_eq!(state["gpu"], Value::Null);
    assert_eq!(
        state["download"],
        json!({"state": "idle", "done": 0, "total": 44843008, "error": ""})
    );
    assert_eq!(
        state["copy_options"]["watermark"],
        "WINEDLLOVERRIDES=amdxc64=n,b FSR_WATERMARK=1 %command%"
    );
    let wrong = plugin.call("enable_game", vec![json!(1)]).unwrap();
    assert_eq!(wrong["error"], dk::rpc::UNEXPECTED);
}

#[test]
fn settings_are_checked_saved_and_read_back() {
    let dir = TempDir::new();
    let (_, plugin) = started(&dir);
    let refused = plugin
        .call("set_setting", vec![json!("nope"), json!(true)])
        .unwrap();
    assert_eq!(refused["error"], "Unknown setting.");
    let refused = plugin
        .call("set_setting", vec![json!("watermark"), json!(1)])
        .unwrap();
    assert_eq!(refused["error"], dk::rpc::UNEXPECTED);
    let refused = plugin
        .call("set_setting", vec![json!(["watermark"]), json!(true)])
        .unwrap();
    assert_eq!(refused["error"], dk::rpc::UNEXPECTED);
    let answer = plugin
        .call("set_setting", vec![json!("watermark"), json!(true)])
        .unwrap();
    assert_eq!(answer["state"]["settings"]["watermark"], true);
    assert_eq!(
        std::fs::read_to_string(dir.join("settings/settings.json")).unwrap(),
        "{\n \"auto_launch_options\": true,\n \"watermark\": true,\n \"session_toast\": false\n}\n"
    );
    assert!(Settings::load(&dir.join("settings/settings.json")).watermark);
}

#[test]
fn settings_of_every_released_version_are_read_key_by_key() {
    // (the file, the three switches, the file after `watermark` is turned on)
    for (text, switches, after) in [
        // 1.0.0 and 1.1.0; 1.2.0 to 1.4.0
        (
            r#"{"auto_launch_options": false, "watermark": false}"#,
            (false, false, false),
            json!({"auto_launch_options": false, "watermark": true, "session_toast": false}),
        ),
        (
            r#"{"auto_launch_options": true, "watermark": true, "session_toast": true}"#,
            (true, true, true),
            json!({"auto_launch_options": true, "watermark": true, "session_toast": true}),
        ),
        // one value of a wrong kind has its default, the others stay; so do keys of a later version
        (
            r#"{"auto_launch_options": "no", "watermark": null, "session_toast": true, "later": [1]}"#,
            (true, false, true),
            json!({"auto_launch_options": true, "watermark": true, "session_toast": true, "later": [1]}),
        ),
        (
            "[]",
            (true, false, false),
            json!({"auto_launch_options": true, "watermark": true, "session_toast": false}),
        ),
    ] {
        let dir = TempDir::new();
        let file = dir.join("settings.json");
        std::fs::write(&file, text).unwrap();
        let mut settings = Settings::load(&file);
        let read = (
            settings.auto_launch_options,
            settings.watermark,
            settings.session_toast,
        );
        assert_eq!(read, switches, "{text}");
        settings.watermark = true;
        settings.save(&file).unwrap();
        assert_eq!(read_object(&file).unwrap(), after, "{text}");
    }
}

#[test]
fn enabling_needs_the_dll_a_game_and_a_gpu_model() {
    let dir = TempDir::new();
    let (fsr4, plugin) = started(&dir);
    let refused = plugin
        .call("enable_game", vec![json!(70), json!("")])
        .unwrap();
    assert_eq!(
        refused,
        json!({"ok": false, "error": "Game not found; rescan the library."})
    );
    fsr4.games.borrow_mut().push(games::Game {
        appid: 70,
        name: "G".into(),
        install_dir: "/g".into(),
        target_dir: "/g".into(),
        ffx_dll: "amd_fidelityfx_dx12.dll".into(),
        anticheat: false,
        ffx_by_amd: true,
    });
    let refused = plugin
        .call("enable_game", vec![json!(70), json!("")])
        .unwrap();
    assert_eq!(refused["error"], "Download the AMD FSR4 DLL first.");
    fsr4.dll_ok.set(true);
    let refused = plugin
        .call("enable_game", vec![json!(true), json!("")])
        .unwrap();
    assert_eq!(refused["error"], dk::rpc::UNEXPECTED);
    let refused = plugin
        .call("enable_game", vec![json!(70), json!("")])
        .unwrap();
    assert_eq!(
        refused["error"],
        "No AMD GPU was found, or its details could not be read."
    );
    *fsr4.gpu.borrow_mut() = Some(Gpu::new(0x1681, 145, 0));
    let refused = plugin
        .call("enable_game", vec![json!(70), json!("")])
        .unwrap();
    assert_eq!(
        refused["error"],
        "AMD's FSR 4 has no model for this GPU (PCI 1002:1681, family 145, revision 0), so games would stay on FSR 3."
    );
}

#[test]
fn sessions_of_games_not_set_up_are_not_judged() {
    let dir = TempDir::new();
    let (_, plugin) = started(&dir);
    let answer = plugin.call("session_started", vec![json!(70)]).unwrap();
    assert_eq!(
        answer,
        json!({"ok": true, "managed": false, "watch": false})
    );
    let answer = plugin.call("session_check", vec![json!(70)]).unwrap();
    assert_eq!(answer, json!({"ok": true, "running": null}));
    let answer = plugin.call("session_ended", vec![json!(70)]).unwrap();
    assert_eq!(answer, json!({"ok": true, "managed": false}));
    let answer = plugin
        .call("launch_options_saved", vec![json!(70), json!(5)])
        .unwrap();
    assert_eq!(answer["error"], dk::rpc::UNEXPECTED);
    let answer = plugin.call("download_progress", vec![]).unwrap();
    assert_eq!(answer["dll_ready"], false);
    let answer = plugin.call("startup_notice", vec![]).unwrap();
    assert_eq!(answer, json!({"ok": true, "message": ""}));
    let answer = plugin
        .call("apply_watermark", vec![json!(70), json!("-x")])
        .unwrap();
    assert_eq!(
        answer,
        json!({"ok": false, "error": "FSR4 Injector does not manage this game's launch options.",
               "launch_options": "-x"})
    );
}

#[test]
#[cfg(unix)]
fn a_game_that_moved_and_fails_to_turn_on_gets_its_options_back() {
    let dir = TempDir::new();
    let (fsr4, plugin) = started(&dir);
    std::fs::write(dir.join("data/amdxcffx64.dll"), "amd").unwrap();
    fsr4.dll_ok.set(true);
    *fsr4.gpu.borrow_mut() = Some(Gpu::new(5390, 150, 20));
    let (old, new) = (dir.join("home/old"), dir.join("home/new"));
    std::fs::create_dir_all(&old).unwrap();
    std::fs::create_dir_all(&new).unwrap();
    let game = |folder: &Path| games::Game {
        appid: 70,
        name: "G".into(),
        install_dir: folder.to_str().unwrap().into(),
        target_dir: folder.to_str().unwrap().into(),
        ffx_dll: "amd_fidelityfx_dx12.dll".into(),
        anticheat: false,
        ffx_by_amd: true,
    };
    fsr4.games.borrow_mut().push(game(&old));
    let on = plugin
        .call("enable_game", vec![json!(70), json!("-dx12")])
        .unwrap();
    let applied = on["launch_options"].clone();
    assert_eq!(applied, "WINEDLLOVERRIDES=amdxc64=n,b %command% -dx12");
    // a game update moved its FidelityFX DLL, and a link stands where the plugin writes
    *fsr4.games.borrow_mut() = vec![game(&new)];
    std::os::unix::fs::symlink(dir.join("nowhere"), new.join("fsr4injector.gpu")).unwrap();
    let failed = plugin
        .call("enable_game", vec![json!(70), applied])
        .unwrap();
    assert_eq!(failed["ok"], false);
    assert_eq!(failed["launch_options"], "-dx12");
    assert!(fsr4.manifest.borrow().entries.is_empty());
    assert_eq!(std::fs::read_dir(&old).unwrap().count(), 0);
}

#[test]
fn a_game_not_found_is_listed_only_while_it_is_on() {
    let dir = TempDir::new();
    let (fsr4, _plugin) = started(&dir);
    for (appid, pending) in [(70, false), (71, true)] {
        let mut entry = Entry::new("/gone", "");
        entry.pending = pending;
        let mut manifest = fsr4.manifest.borrow_mut();
        manifest.entries.insert(appid, entry);
    }
    let state = fsr4.state();
    let names: Vec<&Value> = state["games"]
        .as_array()
        .unwrap()
        .iter()
        .map(|g| &g["name"])
        .collect();
    assert_eq!(names, ["App 70"]);
    // the log names folders without the home folder
    let home = fsr4.paths.home.to_string_lossy().into_owned();
    assert_eq!(fsr4.tilde(&format!("{home}/games/x")), "~/games/x");
}

#[test]
fn repair_follows_a_game_whose_dll_an_update_moved() {
    let dir = TempDir::new();
    let (fsr4, plugin) = started(&dir);
    std::fs::write(dir.join("data/amdxcffx64.dll"), "amd").unwrap();
    *fsr4.gpu.borrow_mut() = Some(Gpu::new(5390, 150, 20));
    let steam = fsr4.paths.steam_root().join("steamapps");
    let (old, new) = (steam.join("common/G/old"), steam.join("common/G/new"));
    std::fs::create_dir_all(&old).unwrap();
    std::fs::create_dir_all(&new).unwrap();
    std::fs::write(old.join("amd_fidelityfx_dx12.dll"), "x").unwrap();
    let acf = "\"AppState\"\n{\n\"appid\" \"70\"\n\"name\" \"G\"\n\"installdir\" \"G\"\n}\n";
    std::fs::write(steam.join("appmanifest_70.acf"), acf).unwrap();
    plugin.call("scan_games", vec![]).unwrap();
    fsr4.dll_ok.set(true);
    let on = plugin
        .call("enable_game", vec![json!(70), json!("")])
        .unwrap();
    assert_eq!(on["ok"], true, "{on}");
    std::fs::rename(
        old.join("amd_fidelityfx_dx12.dll"),
        new.join("amd_fidelityfx_dx12.dll"),
    )
    .unwrap();
    // Repair: the library, then every game that is on
    plugin.call("verify_library", vec![]).unwrap();
    fsr4.dll_ok.set(true); // the stand-in is not AMD's
    let on = plugin
        .call("enable_game", vec![json!(70), on["launch_options"].clone()])
        .unwrap();
    assert_eq!(on["ok"], true, "{on}");
    assert!(new.join("amdxc64.dll").is_file());
    assert_eq!(std::fs::read_dir(&old).unwrap().count(), 0);
}

/// The plugin started on `dir` with game 70 found in `home/g` and everything a turn-on needs.
fn with_game(dir: &TempDir) -> (Rc<Fsr4>, Plugin) {
    let (fsr4, plugin) = started(dir);
    std::fs::write(dir.join("data/amdxcffx64.dll"), "amd").unwrap();
    fsr4.dll_ok.set(true);
    *fsr4.gpu.borrow_mut() = Some(Gpu::new(5390, 150, 20));
    let folder = dir.join("home/g");
    std::fs::create_dir_all(&folder).unwrap();
    fsr4.games.borrow_mut().push(games::Game {
        appid: 70,
        name: "G".into(),
        install_dir: folder.to_str().unwrap().into(),
        target_dir: folder.to_str().unwrap().into(),
        ffx_dll: "amd_fidelityfx_dx12.dll".into(),
        anticheat: false,
        ffx_by_amd: true,
    });
    (fsr4, plugin)
}

const LOADS: &str = "WINEDLLOVERRIDES=amdxc64=n,b %command%";
const EARLIER: &str = "2020-01-01T00:00:00Z";

/// The status file of a session started then, in which FSR 4 ran.
fn ran(dir: &TempDir, started: &str) {
    let status = json!({"started": started, "ffx_requested": true, "dll_loaded": true, "family": 150,
                        "active": "INT8_LITE", "provider": "4.1.2"});
    std::fs::write(dir.join("home/g").join(install::STATUS), status.to_string()).unwrap();
}

fn turn_on(plugin: &Plugin) {
    let on = plugin
        .call("enable_game", vec![json!(70), json!(LOADS)])
        .unwrap();
    assert_eq!(on["ok"], true, "{on}");
}

/// (verdict, reason) of a session in which the shim wrote nothing.
fn silent_session(plugin: &Plugin, options: &str) -> (Value, Value) {
    plugin.call("session_started", vec![json!(70)]).unwrap();
    let end = plugin
        .call("session_ended", vec![json!(70), json!(options)])
        .unwrap();
    (end["verdict"].clone(), end["reason"].clone())
}

/// (verdict, reason) the panel shows for the game.
fn shown(plugin: &Plugin) -> (Value, Value) {
    let answer = plugin.call("get_state", vec![]).unwrap();
    assert_eq!(answer["ok"], true, "{answer}");
    let game = &answer["state"]["games"][0];
    (game["verdict"].clone(), game["reason"].clone())
}

#[test]
fn a_failed_session_is_shown_until_it_is_no_longer_true() {
    let dir = TempDir::new();
    let (fsr4, plugin) = with_game(&dir);
    turn_on(&plugin);
    ran(&dir, EARLIER);
    let ok = shown(&plugin);
    assert_eq!(ok.0, "ok");

    let failed = silent_session(&plugin, "%command%");
    assert_eq!(failed.0, "failed");
    assert_eq!(shown(&plugin), failed);
    let (_, restarted) = with_game(&dir);
    assert_eq!(shown(&restarted), failed);
    // one missed session neither warns nor proves that FSR 4 is back
    assert_eq!(silent_session(&plugin, LOADS).0, "missed");
    assert_eq!(shown(&plugin), failed);

    // a newer status counts even when its session was not judged (Decky restarted during the game)
    ran(&dir, &dk::time::now_iso());
    assert_eq!(shown(&plugin), ok);
    ran(&dir, EARLIER);
    assert_eq!(shown(&plugin), failed);

    let remembered = || fsr4.manifest.borrow().entries[&70].failed.is_some();
    turn_on(&plugin); // Repair: the game has not run since
    assert!(remembered());
    assert_eq!(shown(&plugin), failed);

    plugin.call("session_started", vec![json!(70)]).unwrap();
    ran(&dir, &dk::time::now_iso());
    let end = plugin
        .call("session_ended", vec![json!(70), json!(LOADS)])
        .unwrap();
    assert_eq!(end["verdict"], "ok");
    assert!(!remembered());

    ran(&dir, EARLIER);
    assert_eq!(silent_session(&plugin, "%command%").0, "failed");
    plugin
        .call("disable_game", vec![json!(70), json!(LOADS)])
        .unwrap();
    turn_on(&plugin);
    assert_eq!(shown(&plugin).0, "unknown");
}

#[test]
fn a_failure_goes_when_the_game_is_set_up_anew() {
    let dir = TempDir::new();
    let (fsr4, plugin) = with_game(&dir);
    let failed = || fsr4.manifest.borrow().entries[&70].failed.is_some();
    turn_on(&plugin);
    silent_session(&plugin, "%command%");
    assert!(failed());

    // a game update moved its DLL to another folder
    let moved = dir.join("home/g/moved");
    std::fs::create_dir_all(&moved).unwrap();
    fsr4.games.borrow_mut()[0].target_dir = moved.to_str().unwrap().into();
    turn_on(&plugin);
    assert!(!failed());
    assert_eq!(shown(&plugin).0, "unknown");

    // a turn-on that was cut off is finished
    silent_session(&plugin, "%command%");
    assert!(failed());
    fsr4.manifest.borrow_mut().entries[&70].pending = true;
    turn_on(&plugin);
    assert!(!failed());
    assert_eq!(shown(&plugin).0, "unknown");
}

#[test]
fn only_the_second_missed_session_in_a_row_is_shown() {
    let dir = TempDir::new();
    let (_, plugin) = with_game(&dir);
    turn_on(&plugin);
    ran(&dir, EARLIER);
    assert_eq!(silent_session(&plugin, LOADS).0, "missed");
    assert_eq!(shown(&plugin).0, "ok");
    let failed = silent_session(&plugin, LOADS);
    assert_eq!(failed.0, "failed");
    assert_eq!(shown(&plugin), failed);
}

#[test]
fn a_damaged_remembered_failure_is_ignored() {
    let dir = TempDir::new();
    let (_, plugin) = with_game(&dir);
    turn_on(&plugin);
    ran(&dir, EARLIER);
    let list = dir.join("settings/manifest.json");
    for damaged in [
        json!(null),
        json!("x"),
        json!([1]),
        json!({}),
        json!({"since": "x", "reason": "r"}),
        json!({"since": 4e9, "reason": 5}),
    ] {
        let mut saved = read_object(&list).unwrap();
        saved["70"]["failed"] = damaged;
        std::fs::write(&list, saved.to_string()).unwrap();
        let (_, restarted) = with_game(&dir);
        assert_eq!(shown(&restarted).0, "ok");
    }
}
