// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//! The panel's calls end to end, on a plugin pointed at a temp folder.

use std::rc::Rc;

use dk::plugin::Plugin;
use dk::rpc::{Boundary, Ready, on};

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
fn settings_that_are_no_settings_come_back_from_the_last_good_copy() {
    let dir = TempDir::new();
    let file = dir.join("settings.json");
    let on = Settings {
        watermark: true,
        ..Settings::default()
    };
    on.save(&file).unwrap();
    std::fs::write(&file, "[]").unwrap();
    assert!(Settings::load(&file).watermark);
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
    std::fs::write(old.join("amd_fidelityfx_dx12.dll"), "x").unwrap();
    std::fs::write(new.join("amd_fidelityfx_dx12.dll"), "x").unwrap();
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
    assert_eq!(names_in(&old), [GAME_DLL]);
}

#[test]
fn a_game_not_found_is_listed_only_while_it_is_on() {
    let dir = TempDir::new();
    let (fsr4, _plugin) = with_game(&dir); // 70 is found
    for (appid, pending) in [(70, false), (71, false), (72, true)] {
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
    assert_eq!(names, ["G", "App 71"]);
    // only a finished walk of the library tells that a game is not there
    assert_eq!(state["games"][1].get("missing"), None);
    fsr4.scanned.set(Some(Instant::now()));
    let state = fsr4.state();
    assert_eq!(state["games"][0].get("missing"), None);
    let gone = &state["games"][1];
    assert_eq!(
        (&gone["missing"], &gone["enabled"]),
        (&json!(true), &json!(true))
    );
    assert_eq!(
        gone["reason"],
        "Not found: it is uninstalled, its drive is not connected, or it no longer has an FSR 3.1 DLL. Turn it off \
        if you no longer have the game."
    );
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
    let checked = plugin.call("verify_library", vec![]).unwrap();
    assert_eq!(checked["state"]["dll_ready"], false); // the stand-in is not AMD's
    fsr4.dll_ok.set(true);
    let on = plugin
        .call("enable_game", vec![json!(70), on["launch_options"].clone()])
        .unwrap();
    assert_eq!(on["ok"], true, "{on}");
    assert!(new.join("amdxc64.dll").is_file());
    assert_eq!(std::fs::read_dir(&old).unwrap().count(), 0);
}

/// Game 70 as Steam installed it in this folder of its library.
fn installed(fsr4: &Fsr4, folder: &str) -> PathBuf {
    let steam = fsr4.paths.steam_root().join("steamapps");
    let game = steam.join("common").join(folder);
    std::fs::create_dir_all(&game).unwrap();
    std::fs::write(game.join("amd_fidelityfx_dx12.dll"), "x").unwrap();
    let acf = format!("\"AppState\"\n{{\n\"appid\" \"70\"\n\"installdir\" \"{folder}\"\n}}\n");
    std::fs::write(steam.join("appmanifest_70.acf"), acf).unwrap();
    game
}

#[test]
fn a_game_whose_folder_moved_goes_off_with_its_files() {
    // turned off before and after a rescan, and a turn-off left for the next start; `mod_left`: the old folder is still
    // there, without the game
    for (rescan, at_start, mod_left) in [
        (false, false, false),
        (false, false, true),
        (true, false, false),
        (false, true, false),
    ] {
        let dir = TempDir::new();
        let (fsr4, plugin) = with_game(&dir);
        let old = installed(&fsr4, "old");
        plugin.call("scan_games", vec![]).unwrap();
        turn_on(&plugin);
        assert_eq!(std::fs::read_dir(&old).unwrap().count(), 4);
        std::fs::rename(&old, old.with_file_name("new")).unwrap();
        let new = installed(&fsr4, "new");
        if mod_left {
            std::fs::create_dir(&old).unwrap();
            std::fs::write(old.join("mod.ini"), "x").unwrap();
        }
        if rescan {
            plugin.call("scan_games", vec![]).unwrap();
        }
        if at_start {
            fsr4.manifest.borrow_mut().entries[&70].pending = true;
            fsr4.manifest.borrow_mut().save().unwrap();
            let (fsr4, _) = started(&dir);
            run(fsr4.scan_and_clean());
        } else {
            let off = plugin.call("disable_game", vec![json!(70), json!(LOADS)]);
            assert_eq!(off.unwrap()["ok"], true);
        }
        assert_eq!(names_in(&new), [GAME_DLL], "{rescan} {at_start}");
        let list = read_object(&dir.join("settings/manifest.json")).unwrap();
        assert_eq!(list, json!({}), "{rescan} {at_start}");
    }
}

/// A game renamed with our files in it, found by the panel's scan, Repair's or the start's.
#[test]
fn a_game_on_that_moved_is_judged_and_updated_in_its_new_folder() {
    for scan in ["scan_games", "verify_library", "start", "session_started"] {
        let dir = TempDir::new();
        let (fsr4, plugin) = with_game(&dir);
        let old = installed(&fsr4, "old");
        plugin.call("scan_games", vec![]).unwrap();
        turn_on(&plugin);
        std::fs::rename(&old, old.with_file_name("new")).unwrap();
        let new = installed(&fsr4, "new");
        drop((fsr4, plugin));
        let (fsr4, plugin) = with_game(&dir);
        // the plugin was updated, and its start did not find the DLL in the old folder
        std::fs::write(dir.join("plugin/bin/amdxc64.dll"), "newer").unwrap();
        match scan {
            "start" => run(fsr4.clone().scan_and_clean()),
            // played before anything looked for the games again
            "session_started" => {
                plugin.call(scan, vec![json!(70)]).unwrap();
            }
            _ => assert_eq!(plugin.call(scan, vec![]).unwrap()["ok"], true),
        }
        let list = read_object(&dir.join("settings/manifest.json")).unwrap();
        assert_eq!(list["70"]["target_dir"], new.to_str().unwrap(), "{scan}");
        assert_eq!(std::fs::read(new.join("amdxc64.dll")).unwrap(), b"newer");

        plugin.call("session_started", vec![json!(70)]).unwrap();
        let status = json!({"started": "2099-01-01T00:00:00Z", "ffx_requested": true, "dll_loaded": true,
                            "family": 150, "active": "INT8_LITE", "provider": "4.1.2"});
        std::fs::write(new.join(install::STATUS), status.to_string()).unwrap();
        let running = plugin.call("session_check", vec![json!(70)]).unwrap();
        assert_eq!(running["running"], "FSR 4.1.2 (INT8_LITE)", "{scan}");
        let end = plugin.call("session_ended", vec![json!(70), json!(LOADS)]);
        assert_eq!(end.unwrap()["verdict"], "ok", "{scan}");
        assert_eq!(shown(&plugin).0, "ok", "{scan}");

        fsr4.scanned.set(None);
        plugin.call("session_started", vec![json!(70)]).unwrap();
        let walked = fsr4.scanned.get().is_some();
        assert!(!walked, "{scan}: the game is where it was set up");
    }
}

#[test]
fn turning_off_games_that_are_not_there_walks_the_library_once() {
    let dir = TempDir::new();
    let (fsr4, plugin) = with_game(&dir);
    let game = installed(&fsr4, "G");
    plugin.call("scan_games", vec![]).unwrap();
    turn_on(&plugin);
    {
        let mut manifest = fsr4.manifest.borrow_mut();
        let entry = manifest.entries[&70].clone();
        for appid in [71, 72] {
            manifest.entries.insert(appid, entry.clone());
        }
    }
    let steam = fsr4.paths.steam_root().join("steamapps");
    let out = steam.with_file_name("out");
    std::fs::rename(&steam, &out).unwrap(); // the card is out
    let off = |appid: u64| {
        let off = plugin.call("disable_game", vec![json!(appid), json!(LOADS)]);
        off.unwrap()
    };
    // a walk drops this one: it is in no library
    let marker = games::Game {
        appid: 9,
        ..fsr4.games.borrow()[0].clone()
    };
    fsr4.scanned.set(None);
    // 70 is listed, but not there any more
    assert_eq!(off(70)["ok"], true);
    assert!(fsr4.games.borrow().is_empty());
    fsr4.games.borrow_mut().push(marker.clone());
    // the next one is not listed: known from that walk
    assert_eq!(off(71)["ok"], true);
    assert_eq!(fsr4.games.borrow().len(), 1, "no second walk");
    // an older walk does not count: the card can be back since, also elsewhere
    fsr4.scanned.set(None);
    let last = off(72);
    assert_eq!(
        last["stuck"],
        json!(["amdxc64.dll", "amdxcffx64.dll", "fsr4injector.gpu"])
    );
    assert!(fsr4.games.borrow().is_empty());
    // the files on the card are not forgotten
    std::fs::rename(&out, &steam).unwrap();
    run(fsr4.clone().scan_and_clean());
    assert_eq!(names_in(&game), [GAME_DLL]);
    assert!(fsr4.manifest.borrow().entries.is_empty());
}

const GAME_DLL: &str = "amd_fidelityfx_dx12.dll";

fn names_in(folder: &Path) -> Vec<String> {
    let files = std::fs::read_dir(folder).unwrap();
    let mut names: Vec<_> = files
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// The library is walked only when a game is not where it was found, and once for all of them.
#[test]
fn a_game_moved_or_removed_since_the_scan_gets_no_files_at_its_old_place() {
    // the whole folder gone, or what Steam leaves of it (mods, saves)
    for left_behind in [false, true] {
        let dir = TempDir::new();
        let (fsr4, plugin) = with_game(&dir);
        let old = installed(&fsr4, "old");
        plugin.call("scan_games", vec![]).unwrap();
        let gone = |folder: &Path| {
            std::fs::remove_dir_all(folder).unwrap();
            if left_behind {
                std::fs::create_dir(folder).unwrap();
                std::fs::write(folder.join("mod.ini"), "x").unwrap();
            }
        };
        let old_as_left = |folder: &Path| match left_behind {
            true => assert_eq!(names_in(folder), ["mod.ini"]),
            false => assert!(!folder.exists()),
        };
        gone(&old);
        let new = installed(&fsr4, "new");
        let mut other = fsr4.games.borrow()[0].clone();
        other.appid = 71; // removed too, and not known yet
        fsr4.games.borrow_mut().push(other);
        turn_on(&plugin);
        old_as_left(&old);
        assert_eq!(
            names_in(&new),
            [
                GAME_DLL,
                "amdxc64.dll",
                "amdxcffx64.dll",
                "fsr4injector.gpu"
            ]
        );
        let list = read_object(&dir.join("settings/manifest.json")).unwrap();
        assert_eq!(list["70"]["target_dir"], new.to_str().unwrap());
        assert!(fsr4.found_in(71).is_none(), "one walk renews every game");

        // turned off, then uninstalled: refused, also when tried again
        let off = plugin.call("disable_game", vec![json!(70), json!(LOADS)]);
        assert_eq!(off.unwrap()["ok"], true);
        gone(&new);
        std::fs::remove_file(fsr4.paths.steam_root().join("steamapps/appmanifest_70.acf")).unwrap();
        for _ in 0..2 {
            let refused = plugin.call("enable_game", vec![json!(70), json!(LOADS)]);
            let refused = refused.unwrap();
            assert_eq!(refused["error"], "Game not found; rescan the library.");
            assert!(refused.get("launch_options").is_none());
            old_as_left(&new);
        }
        let list = read_object(&dir.join("settings/manifest.json")).unwrap();
        assert_eq!(list, json!({}));
    }
}

/// The plugin started on `dir` with game 70 found in `home/g` and everything a turn-on needs.
fn with_game(dir: &TempDir) -> (Rc<Fsr4>, Plugin) {
    let (fsr4, plugin) = started(dir);
    std::fs::write(dir.join("data/amdxcffx64.dll"), "amd").unwrap();
    fsr4.dll_ok.set(true);
    *fsr4.gpu.borrow_mut() = Some(Gpu::new(5390, 150, 20));
    let folder = dir.join("home/g");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(GAME_DLL), "x").unwrap();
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
    std::fs::rename(dir.join("home/g").join(GAME_DLL), moved.join(GAME_DLL)).unwrap();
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

#[test]
fn an_unfinished_change_is_finished_at_the_next_start() {
    let dir = TempDir::new();
    let (fsr4, plugin) = with_game(&dir);
    turn_on(&plugin);
    fsr4.manifest.borrow_mut().entries[&70].pending = true;
    fsr4.manifest.borrow_mut().save().unwrap();
    let (fsr4, _) = with_game(&dir);
    let scan = Boundary::new(None).handler("scan_games", &[], &[], on(&fsr4, Fsr4::scan_games));
    let answer = run(async {
        fsr4.start_scan();
        scan(vec![]).await.unwrap()
    });
    assert_eq!(answer["ok"], true, "{answer}");
    assert_eq!(names_in(&dir.join("home/g")), [GAME_DLL]);
    assert_eq!(
        read_object(&dir.join("settings/manifest.json")).unwrap(),
        json!({})
    );
}

#[test]
fn the_start_takes_temp_files_out_of_games_found_and_games_set_up() {
    let dir = TempDir::new();
    let (fsr4, plugin) = with_game(&dir);
    turn_on(&plugin);
    // the scan finds the game elsewhere, so home/g is only in the list
    let left = [dir.join("home/g"), installed(&fsr4, "G")].map(|f| f.join("amdxc64.dll.fsr4i-tmp"));
    for file in &left {
        std::fs::write(file, "left").unwrap();
    }
    run(fsr4.scan_and_clean());
    assert_eq!(left.map(|file| file.exists()), [false, false]);
}

/// The list as 1.4.0 wrote it: a folder is its own text, also with the characters U+F780..U+F7FF.
#[test]
fn a_game_1_4_0_set_up_in_a_folder_with_private_characters_is_kept_up_and_goes_off() {
    let dir = TempDir::new();
    let folder = dir.join("dane \u{F7E9}\u{F780}");
    std::fs::create_dir_all(&folder).unwrap();
    let mut files = serde_json::Map::new();
    for name in ["amdxc64.dll", "amdxcffx64.dll", "fsr4injector.gpu"] {
        std::fs::write(folder.join(name), name).unwrap();
        files.insert(name.into(), json!(dk::fs::sha256(name.as_bytes())));
    }
    let list = json!({"70": {"target_dir": folder, "files": files, "launch_original": "-x", "mode": "native",
                             "launch_applied": LOADS, "enabled_at": "2026-12-01T10:00:00Z"}});
    std::fs::create_dir_all(dir.join("settings")).unwrap();
    std::fs::write(dir.join("settings/manifest.json"), list.to_string()).unwrap();
    let (_, plugin) = started(&dir);
    assert_eq!(std::fs::read(folder.join("amdxc64.dll")).unwrap(), b"shim");
    let off = plugin.call("disable_game", vec![json!(70), json!(LOADS)]);
    assert_eq!(off.unwrap()["ok"], true);
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);
}

#[test]
fn what_a_later_version_keeps_in_env_json_stays() {
    let dir = TempDir::new();
    let (_, plugin) = started(&dir);
    std::fs::write(dir.join("os-release"), "VERSION_ID=1").unwrap();
    let env = dir.join("settings/env.json");
    std::fs::write(&env, r#"{"steamos": "0", "later": [1]}"#).unwrap();
    plugin.call("startup_notice", vec![]).unwrap();
    let saved = read_object(&env).unwrap();
    assert_ne!(saved["steamos"], "0");
    assert_eq!(saved["later"], json!([1]));
}

#[test]
fn a_steamos_update_is_told_once_and_only_with_a_game_set_up() {
    let dir = TempDir::new();
    let (_, plugin) = with_game(&dir);
    let notice = |release: &str| {
        std::fs::write(dir.join("os-release"), release).unwrap();
        let answer = plugin.call("startup_notice", vec![]).unwrap();
        answer["message"].as_str().unwrap().to_owned()
    };
    assert_eq!(notice("VERSION_ID=1"), "");
    assert_eq!(notice("VERSION_ID=2"), "");
    turn_on(&plugin);
    assert_eq!(notice(""), ""); // no version to read: the last one stays known
    let told = notice("VERSION_ID=3");
    assert!(told.starts_with("SteamOS was updated (2 → 3)."), "{told}");
    assert_eq!(notice("VERSION_ID=3"), "");
}

#[test]
fn a_game_confirmed_before_a_steamos_update_asks_for_a_new_check() {
    let dir = TempDir::new();
    let (_, plugin) = with_game(&dir);
    turn_on(&plugin);
    std::fs::write(dir.join("os-release"), "VERSION_ID=1").unwrap();
    plugin.call("session_started", vec![json!(70)]).unwrap();
    ran(&dir, &dk::time::now_iso());
    plugin
        .call("session_ended", vec![json!(70), json!(LOADS)])
        .unwrap();
    assert_eq!(shown(&plugin).0, "ok");
    std::fs::write(dir.join("os-release"), "VERSION_ID=2").unwrap();
    let (verdict, reason) = shown(&plugin);
    assert_eq!(verdict, "changed");
    assert!(
        reason.as_str().unwrap().contains("SteamOS 1 → 2"),
        "{reason}"
    );
}

#[test]
fn a_session_is_watched_only_with_its_toast_on() {
    let dir = TempDir::new();
    let (_, plugin) = with_game(&dir);
    turn_on(&plugin);
    for on in [false, true] {
        plugin
            .call("set_setting", vec![json!("session_toast"), json!(on)])
            .unwrap();
        let answer = plugin.call("session_started", vec![json!(70)]).unwrap();
        assert_eq!(answer, json!({"ok": true, "managed": true, "watch": on}));
    }
}

#[test]
fn only_a_system_error_is_named_when_a_setting_is_not_saved() {
    let dir = TempDir::new();
    // read, but larger than the limit once it is written with its indents
    let later = json!({"later": vec![0; 300_000]}).to_string();
    std::fs::create_dir_all(dir.join("settings")).unwrap();
    std::fs::write(dir.join("settings/settings.json"), later).unwrap();
    let (_, plugin) = started(&dir);
    let refused = plugin
        .call("set_setting", vec![json!("watermark"), json!(true)])
        .unwrap();
    assert_eq!(refused, dk::rpc::fail(dk::rpc::UNEXPECTED, None));
    let state = plugin.call("get_state", vec![]).unwrap()["state"].clone();
    assert_eq!(state["settings"]["watermark"], false);
}

#[test]
fn a_setting_that_was_not_saved_does_not_change() {
    let dir = TempDir::new();
    let (_, plugin) = started(&dir);
    let args = || vec![json!("watermark"), json!(true)];
    fill_disk();
    let refused = plugin.call("set_setting", args()).unwrap();
    dk::fs::fault::clear();
    assert_eq!(refused["ok"], false);
    for answer in [refused, plugin.call("get_state", vec![]).unwrap()] {
        assert_eq!(answer["state"]["settings"]["watermark"], false, "{answer}");
    }
}

#[test]
fn launch_options_left_to_the_user_are_not_touched() {
    let dir = TempDir::new();
    let (_, plugin) = with_game(&dir);
    let off = vec![json!("auto_launch_options"), json!(false)];
    plugin.call("set_setting", off).unwrap();
    for (name, enabled) in [("enable_game", true), ("disable_game", false)] {
        let answer = plugin.call(name, vec![json!(70), json!("-x")]).unwrap();
        assert_eq!(
            (&answer["ok"], &answer["launch_options"]),
            (&json!(true), &json!("-x"))
        );
        let game = &answer["state"]["games"][0];
        assert_eq!(
            (&game["enabled"], &game["managed_options"]),
            (&json!(enabled), &json!(false))
        );
    }
}

#[test]
fn the_watermark_follows_its_switch() {
    let dir = TempDir::new();
    let (_, plugin) = with_game(&dir);
    turn_on(&plugin);
    let mut options = json!(LOADS);
    for on in [true, false] {
        plugin
            .call("set_setting", vec![json!("watermark"), json!(on)])
            .unwrap();
        let answer = plugin
            .call("apply_watermark", vec![json!(70), options])
            .unwrap();
        options = answer["launch_options"].clone();
        assert_eq!(
            options.as_str().unwrap().contains("FSR_WATERMARK=1"),
            on,
            "{answer}"
        );
        let state = plugin.call("get_state", vec![]).unwrap()["state"].clone();
        assert_eq!(state["games"][0]["watermark"], on);
    }
    assert_eq!(options, LOADS);
    // the user's own is not ours to take out
    let mut entry = Entry::new("/g", "FSR_WATERMARK=1 %command%");
    entry.launch_applied = Some(format!("FSR_WATERMARK=1 {LOADS}"));
    assert!(!install::our_watermark(&entry));
    // refused: Steam gets back what it has
    let unclosed = json!("\"%command%");
    let refused = plugin
        .call("apply_watermark", vec![json!(70), unclosed.clone()])
        .unwrap();
    assert_eq!(
        (&refused["ok"], &refused["launch_options"]),
        (&json!(false), &unclosed)
    );
}

/// What goes wrong in a call.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Trouble {
    Refused,
    /// Before the work has done anything.
    PanicAtOnce,
    Panic,
    DiskFull,
}

thread_local! {
    static TROUBLE: Cell<Option<Trouble>> = const { Cell::new(None) };
}

/// The disk is full from this write on (this thread only).
fn fill_disk() {
    dk::fs::fault::fail_after_bytes(0, dk::fs::fault::ENOSPC);
}

/// `Fsr4::change` hands its work through here: the trouble of the test's thread happens on the thread that works.
pub(super) fn on_trial<T>(
    work: impl FnOnce(&mut Manifest) -> Result<T, Error>,
) -> impl FnOnce(&mut Manifest) -> Result<T, Error> {
    let trouble = TROUBLE.get();
    move |manifest| {
        if trouble == Some(Trouble::DiskFull) {
            fill_disk();
        }
        assert_ne!(trouble, Some(Trouble::PanicAtOnce), "on trial");
        let result = work(manifest);
        dk::fs::fault::clear();
        assert_ne!(trouble, Some(Trouble::Panic), "on trial");
        result
    }
}

/// Runs `call` with `trouble`: a panic on this thread comes from `held`, which borrows what the call needs.
fn in_trouble(fsr4: &Fsr4, trouble: Trouble, held: Held, call: impl FnOnce() -> Value) -> Value {
    let panics = trouble == Trouble::Panic;
    let _settings = (panics && held == Held::Settings).then(|| fsr4.settings.borrow_mut());
    let _manifest = (panics && held == Held::Manifest).then(|| fsr4.manifest.borrow_mut());
    let _games = (panics && held == Held::Games).then(|| fsr4.games.borrow_mut());
    if trouble == Trouble::DiskFull {
        fill_disk();
    }
    TROUBLE.set(Some(trouble));
    let answer = call();
    TROUBLE.set(None);
    dk::fs::fault::clear();
    answer
}

#[derive(Clone, Copy, PartialEq)]
enum Held {
    /// The work off this thread panics (on_trial).
    Nothing,
    Settings,
    Manifest,
    Games,
}

type Setup = fn(&TempDir, &Fsr4);

/// A call that changes something, on a plugin with game 70 found (`on`: turned on too).
struct Change {
    name: &'static str,
    args: Vec<Value>,
    on: bool,
    held: Held,
    /// What makes it refuse, what takes that away again, and how the message starts; None: it refuses nothing.
    refused: Option<(Setup, Setup, &'static str)>,
    /// How the message on a full disk starts; None: the call answers as always, nothing the user asked for is lost.
    disk_full: Option<&'static str>,
}

const LIST_NOT_SAVED: &str = "could not save the plugin's list of games set up (";

fn changes() -> Vec<Change> {
    let lock: Setup = |_, f| f.manifest.borrow_mut().problem = "damaged".into();
    let unlock: Setup = |_, f| f.manifest.borrow_mut().problem.clear();
    let damaged = Some((lock, unlock, "damaged"));
    let change = |name, args| Change {
        name,
        args,
        on: true,
        held: Held::Nothing,
        refused: None,
        disk_full: None,
    };
    vec![
        Change {
            held: Held::Settings,
            disk_full: Some("The setting could not be saved ("),
            ..change("set_setting", vec![json!("session_toast"), json!(true)])
        },
        Change {
            on: false,
            refused: Some((
                |dir, _| std::fs::write(dir.join("home/g/amdxc64.dll"), "the game's").unwrap(),
                |dir, _| std::fs::remove_file(dir.join("home/g/amdxc64.dll")).unwrap(),
                "amdxc64.dll already exists in the game folder",
            )),
            disk_full: Some(LIST_NOT_SAVED),
            ..change("enable_game", vec![json!(70), json!("-x")])
        },
        // Repair
        Change {
            refused: damaged,
            disk_full: Some("could not write to the game folder ("),
            ..change("enable_game", vec![json!(70), json!(LOADS)])
        },
        Change {
            refused: damaged,
            disk_full: Some(LIST_NOT_SAVED),
            ..change("disable_game", vec![json!(70), json!(LOADS)])
        },
        Change {
            held: Held::Manifest,
            refused: damaged,
            disk_full: Some(LIST_NOT_SAVED),
            ..change("apply_watermark", vec![json!(70), json!(LOADS)])
        },
        Change {
            held: Held::Manifest,
            disk_full: Some("Steam did not keep the new launch options"), // what the call is there to say
            ..change("launch_options_saved", vec![json!(70), json!("-x")])
        },
        Change {
            held: Held::Manifest,
            ..change("session_started", vec![json!(70)])
        },
        Change {
            held: Held::Manifest,
            ..change("session_ended", vec![json!(70), json!(LOADS)])
        },
        Change {
            held: Held::Manifest,
            ..change("startup_notice", vec![])
        },
        Change {
            held: Held::Games,
            ..change("scan_games", vec![])
        },
        Change {
            held: Held::Games,
            ..change("verify_library", vec![])
        },
        Change {
            refused: Some((
                |_, _| TROUBLE.set(Some(Trouble::Refused)),
                |_, _| TROUBLE.set(None),
                "cancelled",
            )),
            disk_full: Some("the DLL could not be saved ("),
            ..change("download_dll", vec![])
        },
        Change {
            held: Held::Manifest,
            ..change("cancel_download", vec![])
        },
    ]
}

/// `dll::fetch` without the network.
async fn fetched(dest: &Path, _: &Cancel, progress: &dyn Fn(u64)) -> Result<(), Error> {
    progress(5);
    match TROUBLE.get() {
        Some(Trouble::Refused) => return Err(Error::refusal("cancelled")),
        Some(Trouble::Panic) => panic!("on trial"),
        _ => {}
    }
    let saved = dk::fs::write_atomic(dest, dk::fs::Content::Bytes(b"amd"), &Default::default());
    saved.map_err(|e| Error::refusal(format!("the DLL could not be saved ({})", e.shown())))?;
    Ok(())
}

/// `future` as the plugin runs it, at most 10 s.
fn run<T>(future: impl Future<Output = T>) -> T {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let limit = std::time::Duration::from_secs(10);
    let future = async {
        tokio::time::timeout(limit, future)
            .await
            .expect("no answer")
    };
    tokio::task::LocalSet::new().block_on(&runtime, future)
}

/// What is left after a call: the panel's state, the plugin's files and the game's folder, without times.
fn left(dir: &TempDir, plugin: &Plugin) -> Vec<String> {
    let state = plugin.call("get_state", vec![]).unwrap();
    let mut left = vec![state["state"].to_string()];
    for folder in ["settings", "home/g", "data"] {
        let mut files: Vec<_> = std::fs::read_dir(dir.join(folder)).unwrap().collect();
        files.sort_by_key(|f| f.as_ref().unwrap().file_name());
        for file in files.into_iter().map(Result::unwrap) {
            let text = String::from_utf8_lossy(&std::fs::read(file.path()).unwrap()).into_owned();
            let lines = text.lines().filter(|l| !l.contains("\"enabled_at\""));
            let text: Vec<&str> = lines.collect();
            left.push(format!("{:?}: {}", file.file_name(), text.join("\n")));
        }
    }
    left
}

/// Every call that changes something, refused, panicking and on a full disk: the user reads why, and the same call
/// made again leaves what it leaves when nothing went wrong.
#[test]
fn a_call_that_failed_says_why_and_works_when_made_again() {
    let ready = |dir: &TempDir, change: &Change| {
        std::fs::write(dir.join("os-release"), "VERSION_ID=1").unwrap();
        let (fsr4, plugin) = with_game(dir);
        if change.on {
            turn_on(&plugin);
        }
        std::fs::write(dir.join("settings/env.json"), r#"{"steamos": "0"}"#).unwrap();
        // the game as the library has it, so a scan finds it too
        let steam = fsr4.paths.steam_root().join("steamapps");
        std::fs::create_dir_all(steam.join("common/G")).unwrap();
        let acf = "\"AppState\"\n{\n\"appid\" \"71\"\n\"name\" \"G\"\n\"installdir\" \"G\"\n}\n";
        std::fs::write(steam.join("appmanifest_71.acf"), acf).unwrap();
        std::fs::write(steam.join("common/G/amd_fidelityfx_dx12.dll"), "x").unwrap();
        (fsr4, plugin)
    };
    for change in changes() {
        let name = change.name;
        let call = |fsr4: &Rc<Fsr4>, plugin: &Plugin| {
            if name == "session_ended" {
                plugin.call("session_started", vec![json!(70)]).unwrap();
            }
            if name != "download_dll" {
                return plugin.call(name, change.args.clone()).unwrap();
            }
            let fetch = on(fsr4, |s, (): ()| s.download_by(fetched));
            let rpc = Boundary::new(None).handler(name, &[], &[], fetch);
            run(rpc(vec![])).unwrap()
        };
        let good = TempDir::new();
        let (fsr4, plugin) = ready(&good, &change);
        let want = call(&fsr4, &plugin);
        let want_left = left(&good, &plugin);
        let here = |text: &str, dir: &TempDir| {
            let path = |d: &TempDir| d.0.to_str().unwrap().replace('\\', "\\\\");
            text.replace(&path(dir), &path(&good))
        };
        for trouble in [Trouble::Refused, Trouble::Panic, Trouble::DiskFull] {
            let at = format!("{name} {:?} {trouble:?}", change.args);
            let dir = TempDir::new();
            let (fsr4, plugin) = ready(&dir, &change);
            let answer = match (trouble, &change.refused) {
                (Trouble::Refused, None) => continue,
                (Trouble::Refused, Some((set, unset, _))) => {
                    set(&dir, &fsr4);
                    let answer = call(&fsr4, &plugin);
                    unset(&dir, &fsr4);
                    answer
                }
                _ => in_trouble(&fsr4, trouble, change.held, || call(&fsr4, &plugin)),
            };
            let says = match trouble {
                Trouble::Refused => change.refused.as_ref().map(|r| r.2),
                Trouble::PanicAtOnce | Trouble::Panic => Some(dk::rpc::UNEXPECTED),
                Trouble::DiskFull => change.disk_full,
            };
            let error = answer["error"].as_str().unwrap_or("");
            match says {
                Some(says) => {
                    assert_eq!(answer["ok"], false, "{at}: {answer}");
                    assert!(error.starts_with(says), "{at}: {answer}");
                }
                None => assert_eq!(answer["ok"], true, "{at}: {answer}"),
            }
            if name == "disable_game" && trouble != Trouble::Refused {
                // the game is off, so its options are given back all the same
                assert_eq!(answer["launch_options"], want["launch_options"], "{at}");
            }
            // these go on with the list in memory, and the one on disk stays as it was until the next save: what the
            // next start makes of that
            let kept_in_memory = ["disable_game", "launch_options_saved", "session_ended"];
            let restart = trouble == Trouble::DiskFull && kept_in_memory.contains(&name);
            let (fsr4, plugin) = match restart {
                true => with_game(&dir),
                false => (fsr4, plugin),
            };
            let again = call(&fsr4, &plugin);
            assert_eq!(again["ok"], want["ok"], "{at}: {again}");
            let left: Vec<String> = left(&dir, &plugin).iter().map(|l| here(l, &dir)).collect();
            assert_eq!(left, want_left, "{at}");
        }
    }
}

#[test]
fn a_download_that_failed_shows_a_refusal_and_logs_anything_else() {
    for (error, shown, in_log) in [
        (Error::refusal("cancelled"), "cancelled", false),
        (Error::other("no /home/deck"), dk::rpc::UNEXPECTED, true),
    ] {
        let dir = TempDir::new();
        let (fsr4, plugin) = started(&dir);
        let log = Rc::new(RefCell::new(String::new()));
        let to = log.clone();
        let boundary = Boundary::new(None).log_to(move |_, line| to.borrow_mut().push_str(line));
        let fetch = on(&fsr4, move |s, (): ()| {
            let error = error.clone();
            s.download_by(async move |_: &Path, _: &Cancel, _: &dyn Fn(u64)| Err(error))
        });
        let answer = run(boundary.handler("download_dll", &[], &[], fetch)(vec![])).unwrap();
        assert_eq!(answer["error"], shown);
        assert_eq!(log.borrow().contains("no /home/deck"), in_log, "{log:?}");
        let polled = plugin.call("download_progress", vec![]).unwrap();
        let download = &polled["download"];
        assert_eq!(
            (&download["state"], &download["error"]),
            (&json!("error"), &json!(shown))
        );
        if !in_log {
            assert_eq!(answer["state"]["download"], *download);
        }
    }
}

#[test]
fn a_cancelled_download_is_no_failure() {
    let by_user = async |fsr4: Rc<Fsr4>| drop(fsr4.cancel_download(()).await.unwrap());
    let by_unload = async |fsr4: Rc<Fsr4>| fsr4.unload();
    cancelled_download(by_user, Error::refusal("cancelled"));
    cancelled_download(by_unload, Error::refusal("cancelled"));
    cancelled_download(by_user, Error::other("the disk is gone")); // at the same moment
}

fn cancelled_download(cancel: impl AsyncFnOnce(Rc<Fsr4>), error: Error) {
    let dir = TempDir::new();
    let (fsr4, _) = started(&dir);
    let until_cancelled = async move |_: &Path, cancel: &Cancel, progress: &dyn Fn(u64)| {
        progress(5);
        while !cancel.is_cancelled() {
            tokio::task::yield_now().await;
        }
        Err(error)
    };
    let answer = run(async {
        let download = tokio::task::spawn_local(fsr4.clone().download_by(until_cancelled));
        tokio::task::yield_now().await;
        assert!(fsr4.download.borrow().state == Phase::Running);
        cancel(fsr4.clone()).await;
        download.await.unwrap().unwrap()
    });
    assert_eq!(answer["ok"], true, "{answer}");
    let shown = &answer["state"]["download"];
    assert_eq!(
        (&shown["state"], &shown["done"], &shown["error"]),
        (&json!("idle"), &json!(0), &json!(""))
    );
}

#[test]
fn a_turn_off_that_did_nothing_leaves_the_game_on() {
    let dir = TempDir::new();
    let (fsr4, plugin) = with_game(&dir);
    turn_on(&plugin);
    let off = || plugin.call("disable_game", vec![json!(70), json!(LOADS)]);
    let answer = in_trouble(&fsr4, Trouble::PanicAtOnce, Held::Nothing, || {
        off().unwrap()
    });
    assert_eq!(answer["error"], dk::rpc::UNEXPECTED);
    assert_eq!(
        answer.get("launch_options"),
        None,
        "Steam keeps the options it has"
    );
    let state = plugin.call("get_state", vec![]).unwrap()["state"].clone();
    assert_eq!(state["games"][0]["enabled"], true);
    assert_eq!(off().unwrap()["ok"], true);
}

/// A save that failed leaves the file older than the list in memory: a panic in another change does not bring it back.
#[test]
fn a_panic_does_not_bring_back_a_list_older_than_the_one_in_memory() {
    let dir = TempDir::new();
    let (fsr4, plugin) = with_game(&dir);
    turn_on(&plugin);
    let panic_elsewhere = || {
        let answer = in_trouble(&fsr4, Trouble::Panic, Held::Nothing, || {
            plugin
                .call("disable_game", vec![json!(71), json!("")])
                .unwrap()
        });
        assert_eq!(answer["error"], dk::rpc::UNEXPECTED);
    };
    // a plugin update: the game gets the new DLL, and the list cannot be saved
    let (list, aside) = (dir.join("settings/manifest.json"), dir.join("aside"));
    std::fs::rename(&list, &aside).unwrap();
    std::fs::create_dir(&list).unwrap();
    std::fs::write(fsr4.paths.shim(), "new shim").unwrap();
    let updated = install::refresh_shim(&mut fsr4.manifest.borrow_mut(), &fsr4.paths.shim());
    assert_eq!(updated, 1);
    std::fs::remove_dir(&list).unwrap();
    std::fs::rename(&aside, &list).unwrap();
    panic_elsewhere();
    // still known as ours, so it goes; and the game stays off
    let off = in_trouble(&fsr4, Trouble::DiskFull, Held::Nothing, || {
        plugin
            .call("disable_game", vec![json!(70), json!(LOADS)])
            .unwrap()
    });
    assert_eq!((&off["ok"], &off["kept"]), (&json!(false), &json!([])));
    assert_eq!(names_in(&dir.join("home/g")), [GAME_DLL]);
    panic_elsewhere();
    let state = plugin.call("get_state", vec![]).unwrap()["state"].clone();
    assert_eq!(state["games"][0]["enabled"], false);
}

#[test]
fn a_startup_scan_that_panics_does_not_keep_the_panel_waiting() {
    let dir = TempDir::new();
    let (fsr4, _) = with_game(&dir);
    let rpc = Boundary::new(None).handler("scan_games", &[], &[], on(&fsr4, Fsr4::scan_games));
    let held = fsr4.games.borrow_mut(); // the scan cannot store what it found
    let answer = run(async {
        fsr4.start_scan();
        rpc(vec![]).await.unwrap()
    });
    assert_eq!(answer["error"], dk::rpc::UNEXPECTED);
    drop(held);
    assert_eq!(run(rpc(vec![])).unwrap()["state"]["scanned"], true);
}

#[test]
fn an_update_that_is_refused_can_be_asked_for_again() {
    let dir = TempDir::new();
    let (_, plugin) = started(&dir);
    let ask = || {
        plugin
            .call("perform_update", vec![json!("no version")])
            .unwrap()
    };
    let refused = ask();
    assert_eq!(refused["ok"], false);
    assert_ne!(refused["error"], dk::rpc::UNEXPECTED);
    assert_eq!(ask(), refused);
}
