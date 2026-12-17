// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//! The panel's calls end to end, on a plugin pointed at a temp folder.

use super::*;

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
    runtime.block_on(fsr4.start()).unwrap();
    let ready = Ready::new();
    ready.set();
    (fsr4.clone(), plugin(fsr4, ready))
}

#[test]
fn the_state_comes_in_python_s_shape() {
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
    assert_eq!(
        wrong["error"],
        "Unexpected error (TypeError). Details are in the Decky log."
    );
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
    assert_eq!(refused["error"], "Unknown setting.");
    let refused = plugin
        .call("set_setting", vec![json!(["watermark"]), json!(true)])
        .unwrap();
    assert_eq!(
        refused["error"],
        "Unexpected error (TypeError). Details are in the Decky log."
    );
    let answer = plugin
        .call("set_setting", vec![json!("watermark"), json!(true)])
        .unwrap();
    assert_eq!(answer["state"]["settings"]["watermark"], true);
    assert_eq!(
        std::fs::read_to_string(dir.join("settings/settings.json")).unwrap(),
        "{\n \"auto_launch_options\": true,\n \"watermark\": true,\n \"session_toast\": false\n}\n"
    );
    assert_eq!(
        load_settings(&dir.join("settings/settings.json"))["watermark"],
        true
    );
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
        .call("enable_game", vec![json!(70.0), json!("")])
        .unwrap();
    assert_eq!(refused["error"], "Download the AMD FSR4 DLL first.");
    fsr4.dll_ok.set(true);
    let refused = plugin
        .call("enable_game", vec![json!(true), json!("")])
        .unwrap();
    assert_eq!(refused["error"], "Game not found; rescan the library.");
    let refused = plugin
        .call("enable_game", vec![json!(70), json!("")])
        .unwrap();
    assert_eq!(
        refused["error"],
        "No AMD GPU was found, or its details could not be read."
    );
    *fsr4.gpu.borrow_mut() = json!({"device": 0x1681, "family": 145, "rev": 0, "model": null});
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
    assert_eq!(
        answer["error"],
        "Unexpected error (AttributeError). Details are in the Decky log."
    );
    let answer = plugin.call("download_progress", vec![]).unwrap();
    assert_eq!(answer["dll_ready"], false);
    let answer = plugin.call("startup_notice", vec![]).unwrap();
    assert_eq!(answer, json!({"ok": true, "message": ""}));
    let answer = plugin
        .call("apply_watermark", vec![json!(70), json!(null)])
        .unwrap();
    assert_eq!(
        answer,
        json!({"ok": false, "error": "FSR4 Injector does not manage this game's launch options.",
               "launch_options": null})
    );
}

#[test]
fn plus_one_counts_as_python_adds() {
    assert_eq!(plus_one(None).unwrap(), json!(1));
    assert_eq!(plus_one(Some(&json!(true))).unwrap(), json!(2));
    assert_eq!(plus_one(Some(&json!(1.5))).unwrap(), json!(2.5));
    assert_eq!(plus_one(Some(&json!("x"))).unwrap_err().name(), "TypeError");
}

#[test]
#[cfg(unix)]
fn a_game_that_moved_and_fails_to_turn_on_gets_its_options_back() {
    let dir = TempDir::new();
    let (fsr4, plugin) = started(&dir);
    std::fs::write(dir.join("data/amdxcffx64.dll"), "amd").unwrap();
    fsr4.dll_ok.set(true);
    *fsr4.gpu.borrow_mut() =
        json!({"device": 5390, "family": 150, "rev": 20, "model": "INT8_LITE"});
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
    for (key, pending) in [("70", false), ("71", true)] {
        let entry =
            json!({"target_dir": "/gone", "files": {}, "launch_original": "", "pending": pending});
        let mut manifest = fsr4.manifest.borrow_mut();
        manifest.entries.insert(key.into(), entry);
    }
    let state = fsr4.state().unwrap();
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
    *fsr4.gpu.borrow_mut() =
        json!({"device": 5390, "family": 150, "rev": 20, "model": "INT8_LITE"});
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
