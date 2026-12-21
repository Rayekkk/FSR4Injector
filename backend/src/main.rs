// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! FSR4Injector - official AMD FSR 4.1 (Lite model) for RDNA 3.5 APUs under Proton.
//!
//! Two files go next to a game's FidelityFX DLL: AMD's own amdxcffx64.dll (fetched from AMD, see dll.rs) and our
//! amdxc64.dll shim (shim/, LGPL), which tells the AMD DLL the GPU family Wine cannot provide. Launch options are
//! applied by the panel through SteamClient; this backend computes them so they can be undone exactly, and the panel
//! reports back what Steam kept. Every RPC answers {ok, error?, state?} (DeckyKit D2, dk::rpc). Answers and files
//! keep the form of FSR4Injector 1.x (Python), so the games set up and the settings carry over; what differs is in
//! tests/diff/README.md.

mod dll;
mod env;
mod games;
#[cfg(test)]
mod golden;
mod gpu;
mod install;
mod paths;
mod values;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use dk::net::Cancel;
use dk::plugin::{Plugin, error, info, warn};
use dk::rpc::{Boundary, Methods, Ready, fail, ok, with};
use dk::update::{Config, Updates};
use dk::{Error, json};
use serde_json::{Map, Value};

use install::Manifest;

const REPOSITORY: &str = "Rayekkk/FSR4Injector";
/// auto_launch_options: turning a game on also adds the launch option; watermark: AMD's FSR 4 watermark with it;
/// session_toast: a toast during the game once FSR 4 runs.
const SETTINGS: [(&str, bool); 3] = [
    ("auto_launch_options", true),
    ("watermark", false),
    ("session_toast", false),
];
const UNEXPECTED: &str = "Unexpected error. Details are in the Decky log.";

/// Where the plugin reads and writes; a test points them elsewhere.
struct Paths {
    home: PathBuf,
    plugin_dir: PathBuf,
    settings_dir: PathBuf,
    data_dir: PathBuf,
    os_release: PathBuf,
    dri: PathBuf,
    sysfs: PathBuf,
}

impl Paths {
    fn shim(&self) -> PathBuf {
        self.plugin_dir.join("bin").join(install::SHIM)
    }

    fn ffx(&self) -> PathBuf {
        self.data_dir.join(install::FFX)
    }

    fn steam_root(&self) -> PathBuf {
        self.home.join(".local").join("share").join("Steam")
    }
}

fn gpu_unsupported(gpu: &Value) -> String {
    if gpu.is_null() {
        return "No AMD GPU was found, or its details could not be read.".into();
    }
    format!(
        "AMD's FSR 4 has no model for this GPU (PCI 1002:{:04x}, family {}, revision {}), so games would stay on \
         FSR 3.",
        gpu["device"].as_u64().unwrap_or(0),
        gpu["family"],
        gpu["rev"]
    )
}

/// The switches; a damaged or unreadable file gives the defaults (it is replaced on the next change).
fn load_settings(path: &Path) -> Map<String, Value> {
    let options = dk::fs::Json {
        validate: Some(&dk::json::require_object),
        ..Default::default()
    };
    let saved = match dk::fs::read_json(path, json!({}), &options) {
        Ok(saved) => saved,
        Err(e) => {
            warn!("settings could not be read ({}); using defaults", e.shown());
            json!({})
        }
    };
    SETTINGS
        .iter()
        .map(|(k, default)| {
            let value = saved.get(*k).filter(|v| v.is_boolean()).cloned();
            ((*k).to_owned(), value.unwrap_or(json!(default)))
        })
        .collect()
}

/// The plugin's state between calls (`self` in Python).
struct Fsr4 {
    paths: Paths,
    version: String,
    updates: Updates,
    manifest: RefCell<Manifest>,
    settings: RefCell<Map<String, Value>>,
    games: RefCell<Vec<games::Game>>,
    download: RefCell<Map<String, Value>>,
    dll_ok: Cell<bool>,
    gpu: RefCell<Value>,
    lock: tokio::sync::Mutex<()>,
    cancel: RefCell<Cancel>,
    /// appid -> session start (epoch s)
    sessions: RefCell<HashMap<String, f64>>,
    scanned: Cell<bool>,
    /// false while the startup scan runs: a panel opened meanwhile waits for it instead of walking the library twice
    startup_scan: tokio::sync::watch::Sender<bool>,
}

fn download_state(state: &str, done: u64, error: &str) -> Map<String, Value> {
    let value =
        json!({"state": state, "done": done, "total": dll::RECIPE.packed_size, "error": error});
    value.as_object().cloned().expect("an object")
}

impl Fsr4 {
    fn new(paths: Paths) -> Self {
        let version = dk::plugin_version(&paths.plugin_dir, env!("CARGO_PKG_VERSION"));
        let mut config = Config::new(
            REPOSITORY,
            "FSR4Injector",
            "FSR4 Injector",
            &version,
            &paths.home,
        );
        config.package_name = Some("fsr4injector".into());
        config.required.push("bin/amdxc64.dll".into());
        config.max_expanded = 64 << 20;
        config.max_members = 512;
        Self {
            manifest: RefCell::new(Manifest::open(paths.settings_dir.join("manifest.json"))),
            settings: RefCell::new(
                SETTINGS
                    .iter()
                    .map(|(k, v)| ((*k).to_owned(), json!(v)))
                    .collect(),
            ),
            games: RefCell::default(),
            download: RefCell::new(download_state("idle", 0, "")),
            dll_ok: Cell::new(false),
            gpu: RefCell::new(Value::Null),
            lock: tokio::sync::Mutex::new(()),
            cancel: RefCell::default(),
            sessions: RefCell::default(),
            scanned: Cell::new(false),
            startup_scan: tokio::sync::watch::Sender::new(true),
            updates: Updates::new(config),
            version,
            paths,
        }
    }

    fn settings_path(&self) -> PathBuf {
        self.paths.settings_dir.join("settings.json")
    }

    fn setting(&self, key: &str) -> bool {
        self.settings.borrow()[key].as_bool().unwrap_or(false)
    }

    /// `_main`, up to the startup scan; everything the calls read exists before anything that can fail.
    async fn start(&self) -> Result<(), Error> {
        {
            let manifest = self.manifest.borrow();
            if !manifest.problem.is_empty() {
                error!("manifest: {} {}", manifest.problem, manifest.recovered);
            } else if !manifest.recovered.is_empty() {
                warn!("manifest: {}", manifest.recovered);
            }
        }
        // a full disk must not stop the start: games are still listed and can be turned off
        if let Err(e) = std::fs::create_dir_all(&self.paths.data_dir) {
            error!("the folder for AMD's library could not be made: {e}");
        }
        // before this process writes there: what a kill left, up to 85 MB
        for folder in [&self.paths.data_dir, &self.paths.settings_dir] {
            if let Err(e) = dk::fs::sweep_temp(folder) {
                warn!("leftover temp files: {e}");
            }
        }
        *self.settings.borrow_mut() = load_settings(&self.settings_path());
        let ffx = self.paths.ffx();
        // hashing 82 MB takes a moment: off the thread that answers the panel
        let valid = tokio::task::spawn_blocking(move || dll::is_valid(&ffx)).await;
        self.dll_ok.set(valid.unwrap_or(false));
        *self.gpu.borrow_mut() = gpu::detect(&self.paths.dri, &self.paths.sysfs);
        info!("GPU: {}", values::str_of(&self.gpu.borrow()));
        let refreshed = install::refresh_shim(&mut self.manifest.borrow_mut(), &self.paths.shim())?;
        if refreshed > 0 {
            info!("updated amdxc64.dll in {refreshed} configured game(s)");
        }
        Ok(())
    }

    fn game_view(&self, game: Map<String, Value>) -> Result<Value, Error> {
        let manifest = self.manifest.borrow();
        let key = values::key(&game["appid"])?;
        let entry = key.as_ref().and_then(|k| manifest.entries.get(k));
        let status = install::read_status(&manifest, key.as_deref());
        let (mut verdict, mut reason) = install::verdict(status.as_ref());
        if let Some(why) = entry.and_then(|e| install::remembered_failure(e, status.as_ref())) {
            (verdict, reason) = ("failed", why);
        }
        if entry.is_some_and(values::truthy) && verdict == "ok" {
            let changed = env::changes(
                entry.and_then(|e| e.get("verified")),
                &self.paths.os_release,
            )?;
            if !changed.is_empty() {
                verdict = "changed";
                reason = format!(
                    "Updated since FSR4 was last confirmed: {}. Play once to re-check.",
                    changed.join(", ")
                );
            }
        }
        let mut view = game;
        view.insert("enabled".into(), json!(entry.is_some_and(install::is_on)));
        view.insert("verdict".into(), json!(verdict));
        view.insert("reason".into(), json!(reason));
        let managed = entry.is_some_and(|e| {
            values::truthy(e) && e.get("launch_applied").is_some_and(|a| !a.is_null())
        });
        view.insert("managed_options".into(), json!(managed));
        Ok(Value::Object(view))
    }

    /// Text for the log, with the home folder as `~`.
    fn tilde(&self, text: &str) -> String {
        text.replace(&*self.paths.home.to_string_lossy(), "~")
    }

    /// The panel's state; reads each set-up game's status file.
    fn state(&self) -> Result<Value, Error> {
        let mut list: Vec<Map<String, Value>> =
            self.games.borrow().iter().map(games::Game::view).collect();
        let known: HashSet<String> = self
            .games
            .borrow()
            .iter()
            .map(|g| g.appid.to_string())
            .collect();
        for (appid, entry) in &self.manifest.borrow().entries {
            // off and not found: only waiting for its drive (finish_pending), nothing to switch
            if !known.contains(appid) && install::is_on(entry) {
                let number: Value = serde_json::from_str(appid).unwrap_or(json!(appid));
                let missing = json!({"appid": number, "name": format!("App {appid}"),
                                     "target_dir": entry["target_dir"], "anticheat": false, "ffx_by_amd": true});
                list.push(missing.as_object().cloned().expect("an object"));
            }
        }
        let games: Vec<Value> = list
            .into_iter()
            .map(|g| self.game_view(g))
            .collect::<Result<_, _>>()?;
        let recipe = &dll::RECIPE;
        Ok(json!({
            "version": self.version,
            "home": self.paths.home.to_string_lossy(), // the About page shows a saved update as ~/…
            "dll_ready": self.dll_ok.get(),
            "shim_ready": self.paths.shim().is_file(),
            "gpu": *self.gpu.borrow(),
            "recipe": {"driver": recipe.driver, "fsr": recipe.fsr, "dll_size": recipe.dll_size},
            "eula_url": dll::EULA_URL,
            "download": *self.download.borrow(),
            "settings": *self.settings.borrow(),
            "copy_options": {"plain": format!("{} %command%", install::launch_prefix(false)),
                             "watermark": format!("{} %command%", install::launch_prefix(true))},
            "scanned": self.scanned.get(),
            "error": self.manifest.borrow().problem, // stays on screen: no game can be changed while it is set
            "games": games,
        }))
    }

    async fn set_setting(&self, key: &Value, value: &Value) -> Result<Value, Error> {
        values::key(key)?; // a list or dict is Python's TypeError
        let known = key
            .as_str()
            .filter(|k| SETTINGS.iter().any(|(s, _)| s == k));
        let (Some(key), Some(value)) = (known, value.as_bool()) else {
            return Ok(fail("Unknown setting.", Some(self.state()?)));
        };
        {
            let _lock = self.lock.lock().await; // two quick changes would both start from the same old settings
            let mut new = self.settings.borrow().clone();
            new.insert(key.into(), json!(value));
            let saved = dk::fs::write_json(
                &self.settings_path(),
                &Value::Object(new.clone()),
                &Default::default(),
            );
            match saved {
                Ok(_) => *self.settings.borrow_mut() = new,
                Err(e) if e.is_os() => {
                    // the switch stays as it was, in memory too
                    error!("settings not saved: {e}");
                    let why = format!("The setting could not be saved ({}).", e.shown());
                    return Ok(fail(why, Some(self.state()?)));
                }
                Err(e) => return Err(e),
            }
        }
        info!("setting {key} = {}", if value { "True" } else { "False" });
        Ok(ok(Some(self.state()?)))
    }

    async fn apply_watermark(&self, appid: &Value, launch_options: &Value) -> Result<Value, Error> {
        let on = self.setting("watermark");
        let new = {
            let _lock = self.lock.lock().await;
            install::set_watermark(&mut self.manifest.borrow_mut(), appid, launch_options, on)
        };
        let new = match new {
            Err(e) if e.name() == "InstallError" => {
                let answer = fail(e.message(), None);
                return Ok(with(
                    answer,
                    &extra("launch_options", launch_options.clone()),
                ));
            }
            new => new?,
        };
        let Some(new) = new else {
            let answer = fail(
                "FSR4 Injector does not manage this game's launch options.",
                None,
            );
            return Ok(with(
                answer,
                &extra("launch_options", launch_options.clone()),
            ));
        };
        info!(
            "watermark {} for {}",
            if on { "on" } else { "off" },
            values::str_of(appid)
        );
        Ok(with(ok(None), &extra("launch_options", json!(new))))
    }

    async fn scan_games(&self) -> Result<Value, Error> {
        let mut done = self.startup_scan.subscribe();
        if !*done.borrow() {
            let _ = done.wait_for(|finished| *finished).await;
            if !self.scanned.get() {
                // Python awaited the failed startup scan, which raised its error into this call
                return Err(Error::new("PanicException", "the startup scan failed"));
            }
            return Ok(ok(Some(self.state()?)));
        }
        self.scan().await?;
        Ok(ok(Some(self.state()?)))
    }

    /// A failed walk keeps the games found before, as Python did when `fsr4_games.scan` raised.
    async fn scan(&self) -> Result<(), Error> {
        let (root, keep) = (
            self.paths.steam_root(),
            self.manifest.borrow().entries.keys().cloned().collect(),
        );
        // walking the library takes a while: off the thread that answers the panel
        let found = tokio::task::spawn_blocking(move || games::scan(&root, &keep))
            .await
            .map_err(|e| Error::new("PanicException", e.to_string()))?;
        *self.games.borrow_mut() = found;
        self.scanned.set(true);
        Ok(())
    }

    /// Every folder the plugin puts its DLLs in: the games found and the ones set up (also those not found now).
    fn game_folders(&self) -> Vec<PathBuf> {
        let manifest = self.manifest.borrow();
        let set_up = manifest
            .entries
            .values()
            .filter_map(|e| e["target_dir"].as_str());
        let games = self.games.borrow();
        let found = games.iter().map(|g| g.target_dir.as_str());
        let folders: std::collections::BTreeSet<&str> =
            set_up.chain(found).filter(|f| !f.is_empty()).collect();
        folders.into_iter().map(paths::path).collect()
    }

    /// Removes the temp files 1.x left in these game folders after an interrupted copy or link, off the panel's thread.
    async fn remove_leftovers(folders: Vec<PathBuf>) {
        let removed = tokio::task::spawn_blocking(move || {
            install::remove_leftovers(folders.iter().map(PathBuf::as_path))
        })
        .await
        .unwrap_or(0);
        if removed > 0 {
            info!("removed {removed} leftover temp file(s) from game folders");
        }
    }

    async fn startup_notice(&self) -> Result<Value, Error> {
        let path = self.paths.settings_dir.join("env.json");
        let now = env::steamos_build(&self.paths.os_release);
        let options = dk::fs::Json {
            validate: Some(&dk::json::require_object),
            ..Default::default()
        };
        let saved = dk::fs::read_json(&path, json!({}), &options).unwrap_or_else(|_| json!({}));
        let before = saved["steamos"].as_str().unwrap_or("").to_owned();
        let mut message = String::new();
        if !before.is_empty()
            && !now.is_empty()
            && before != now
            && !self.manifest.borrow().entries.is_empty()
        {
            message = format!(
                "SteamOS was updated ({before} → {now}). FSR4 is re-checked the next time you play each game; \
                 you'll be told if it stopped working."
            );
        }
        if !now.is_empty() && now != before {
            // the message is still shown; it may come once more next time
            if let Err(e) = dk::fs::write_json(&path, &json!({"steamos": now}), &Default::default())
            {
                if !e.is_os() {
                    return Err(e);
                }
                warn!("env.json not saved: {e}");
            }
        }
        Ok(with(ok(None), &extra("message", json!(message))))
    }

    async fn download_dll(&self) -> Result<Value, Error> {
        if self.download.borrow()["state"] == "running" {
            return Ok(fail(
                "The download is already running.",
                Some(self.state()?),
            ));
        }
        *self.download.borrow_mut() = download_state("running", 0, "");
        let cancel = Cancel::new();
        *self.cancel.borrow_mut() = cancel.clone();
        info!("AMD FSR4 DLL download started");
        let progress = |done: u64| {
            let mut download = self.download.borrow_mut();
            download.insert("done".into(), json!(done));
            download.insert("total".into(), json!(dll::RECIPE.packed_size));
        };
        let result = dll::fetch(&self.paths.ffx(), &cancel, &progress).await;
        let unexpected = match result {
            Ok(()) => {
                self.dll_ok.set(true);
                self.download
                    .borrow_mut()
                    .insert("state".into(), json!("done"));
                info!("AMD FSR4 DLL downloaded and verified");
                None
            }
            Err(e) if e.name() == "FetchError" => {
                error!("DLL download failed: {}", e.message());
                let mut download = self.download.borrow_mut();
                download.insert("state".into(), json!("error"));
                download.insert("error".into(), json!(e.message()));
                None
            }
            Err(e) => {
                // anything unexpected: logged by the RPC boundary
                let mut download = self.download.borrow_mut();
                download.insert("state".into(), json!("error"));
                download.insert("error".into(), json!(UNEXPECTED));
                Some(e)
            }
        };
        if let Some(e) = unexpected {
            return Err(e);
        }
        let failed = self.download.borrow()["state"] == "error";
        if failed {
            let why = self.download.borrow()["error"]
                .as_str()
                .unwrap_or("")
                .to_owned();
            return Ok(fail(why, Some(self.state()?)));
        }
        Ok(ok(Some(self.state()?)))
    }

    async fn verify_library(&self) -> Result<Value, Error> {
        let ffx = self.paths.ffx();
        let valid = tokio::task::spawn_blocking(move || dll::is_valid(&ffx)).await;
        self.dll_ok.set(valid.unwrap_or(false));
        self.scan().await?; // a game update can have moved a game's FidelityFX DLL, and our files go next to it
        Ok(ok(Some(self.state()?)))
    }

    async fn enable_game(&self, appid: &Value, launch_options: &Value) -> Result<Value, Error> {
        let _lock = self.lock.lock().await;
        let problem = self.manifest.borrow().problem.clone();
        if !problem.is_empty() {
            return Ok(fail(problem, Some(self.state()?)));
        }
        let key = values::key(appid).ok().flatten(); // `==`, not a dict lookup: a list matches nothing
        let game = self
            .games
            .borrow()
            .iter()
            .find(|g| key.as_deref() == Some(g.appid.to_string().as_str()))
            .cloned();
        let Some(game) = game else {
            return Ok(fail("Game not found; rescan the library.", None));
        };
        if !(self.dll_ok.get() && self.paths.shim().is_file()) {
            return Ok(fail("Download the AMD FSR4 DLL first.", None));
        }
        let gpu = self.gpu.borrow().clone();
        if !values::truthy(&gpu["model"]) {
            return Ok(fail(gpu_unsupported(&gpu), None));
        }
        let (shim, ffx, launch_options) =
            (self.paths.shim(), self.paths.ffx(), launch_options.clone());
        let (auto, watermark) = (
            self.setting("auto_launch_options"),
            self.setting("watermark"),
        );
        let (appid, target_dir) = (game.appid.to_string(), game.target_dir.clone());
        let (key, current) = (appid.clone(), launch_options.clone());
        let before = self.manifest.borrow().entries.get(&key).cloned();
        Self::remove_leftovers(vec![paths::path(&target_dir)]).await;
        let options = self
            .change(move |manifest| {
                let target = install::Target {
                    appid,
                    target_dir: &target_dir,
                };
                install::enable(
                    manifest,
                    &target,
                    &shim,
                    &ffx,
                    &launch_options,
                    &gpu,
                    auto,
                    watermark,
                )
            })
            .await;
        match options {
            Ok(options) => {
                info!(
                    "enabled FSR4 for {} in {}",
                    game.appid,
                    self.tilde(&game.target_dir)
                );
                Ok(with(
                    ok(Some(self.state()?)),
                    &extra("launch_options", options),
                ))
            }
            Err(e) if e.name() == "InstallError" => {
                warn!("enable {}: {}", game.appid, e.message());
                let answer = fail(e.message(), Some(self.state()?));
                // a game that was on and is not any more (its folder moved, then the turn-on failed): our launch
                // option goes as on turning off
                let gone = !self.manifest.borrow().entries.contains_key(&key);
                match before.as_ref().and_then(Value::as_object) {
                    Some(entry) if gone => {
                        let options = install::restored_options(entry, &current)?;
                        Ok(with(answer, &extra("launch_options", options)))
                    }
                    _ => Ok(answer),
                }
            }
            Err(e) => Err(e),
        }
    }

    async fn disable_game(&self, appid: &Value, launch_options: &Value) -> Result<Value, Error> {
        let _lock = self.lock.lock().await;
        let problem = self.manifest.borrow().problem.clone();
        if !problem.is_empty() {
            return Ok(fail(problem, Some(self.state()?)));
        }
        let folder = {
            let manifest = self.manifest.borrow();
            let key = manifest.key(appid).ok().flatten();
            key.and_then(|k| manifest.entries[&k]["target_dir"].as_str().map(paths::path))
        };
        Self::remove_leftovers(folder.into_iter().collect()).await;
        let (appid_, options) = (appid.clone(), launch_options.clone());
        let result = self
            .change(move |manifest| install::disable(manifest, &appid_, &options))
            .await?;
        info!(
            "disabled FSR4 for {}, kept={}",
            values::str_of(appid),
            values::str_of(&result["kept"])
        );
        // a list not saved: still the launch options to give back, with the error shown
        let answer = match result.get("error") {
            Some(error) => fail(error.as_str().unwrap_or_default(), Some(self.state()?)),
            None => ok(Some(self.state()?)),
        };
        Ok(with(answer, &result))
    }

    async fn launch_options_saved(&self, appid: &Value, saved: &Value) -> Result<Value, Error> {
        {
            let _lock = self.lock.lock().await;
            let key = self.manifest.borrow().key(appid)?;
            let saved = values::strip(&values::text(saved, "strip")?).to_owned();
            let applied = key
                .as_ref()
                .map(|k| self.manifest.borrow().entries[k].clone())
                .filter(values::truthy)
                .and_then(|e| e.get("launch_applied").cloned())
                .filter(|a| !a.is_null());
            let Some(applied) = applied.filter(|a| a != &json!(saved)) else {
                return Ok(ok(None));
            };
            warn!(
                "launch options of {}: Steam kept {}, not {}",
                values::str_of(appid),
                self.tilde(&values::quoted(&saved)),
                self.tilde(&values::str_of(&applied))
            );
            let mut manifest = self.manifest.borrow_mut();
            manifest.entries[key.as_deref().expect("found")]["launch_applied"] = json!(saved);
            if let Err(e) = manifest.save() {
                error!("the launch options Steam kept were not saved: {e}");
            }
        }
        let why = "Steam did not keep the new launch options, so FSR4 may not load. Turn the game off and on again, \
                   or add the launch option by hand.";
        Ok(fail(why, Some(self.state()?)))
    }

    fn session_started(&self, appid: &Value) -> Result<Value, Error> {
        let key = self.manifest.borrow().key(appid)?;
        let key = key.filter(|k| install::is_on(&self.manifest.borrow().entries[k]));
        let managed = key.is_some();
        if let Some(key) = key {
            self.sessions.borrow_mut().insert(key, now());
        }
        let watch = managed && self.setting("session_toast");
        Ok(with(
            ok(None),
            &pairs([("managed", json!(managed)), ("watch", json!(watch))]),
        ))
    }

    fn session_check(&self, appid: &Value) -> Result<Value, Error> {
        let manifest = self.manifest.borrow();
        let key = manifest.key(appid)?;
        let status = install::read_status(&manifest, key.as_deref());
        let start = values::key(appid)?.and_then(|k| self.sessions.borrow().get(&k).copied());
        let running = install::running_model(status.as_ref(), start);
        Ok(with(ok(None), &extra("running", json!(running))))
    }

    async fn session_ended(&self, appid: &Value, launch_options: &Value) -> Result<Value, Error> {
        let key = self.manifest.borrow().key(appid)?;
        let entry = key
            .as_ref()
            .map(|k| self.manifest.borrow().entries[k].clone());
        let (Some(key), Some(entry)) = (
            key,
            entry.filter(|e| values::truthy(e) && install::is_on(e)),
        ) else {
            return Ok(with(ok(None), &extra("managed", json!(false))));
        };
        let Some(start) = self.sessions.borrow_mut().remove(&key) else {
            // started before this backend (Decky restarted): an older status file proves nothing
            let reason =
                "The game started before FSR4 Injector was loaded; play again to check FSR4.";
            return Ok(with(
                ok(None),
                &pairs([
                    ("managed", json!(true)),
                    ("verdict", json!("unknown")),
                    ("reason", json!(reason)),
                ]),
            ));
        };
        let status = install::read_status(&self.manifest.borrow(), Some(&key));
        let managed = entry.get("launch_applied").is_some_and(|a| !a.is_null());
        let (mut verdict, mut reason) =
            install::session_verdict(status.as_ref(), start, launch_options, managed)?;
        {
            let _lock = self.lock.lock().await;
            let fingerprint = match verdict {
                "ok" => Some(env::fingerprint(
                    status.as_ref().expect("ok has a status"),
                    &self.paths.os_release,
                )?),
                _ => None,
            };
            let mut manifest = self.manifest.borrow_mut();
            if let Some(Value::Object(entry)) = manifest.entries.get_mut(&key) {
                // one session without our DLL is usually a launcher closed early; twice in a row is worth a warning
                let missed = match verdict {
                    "missed" => plus_one(entry.get("missed"))?,
                    _ => json!(0),
                };
                let twice = missed.as_f64().is_some_and(|n| n >= 2.0);
                entry.insert("missed".into(), missed);
                if verdict == "missed" && twice {
                    verdict = "failed";
                    reason += " It happened twice in a row.";
                }
                match verdict {
                    "failed" => {
                        let failed = json!({"since": start, "reason": reason});
                        entry.insert("failed".into(), failed);
                    }
                    "missed" => {} // proves nothing either way: an earlier failure stays
                    _ => {
                        entry.shift_remove("failed");
                    }
                }
                if let Some(fingerprint) = fingerprint {
                    entry.insert("verified".into(), fingerprint);
                }
            }
            // the session's verdict is shown all the same
            if let Err(e) = manifest.save() {
                error!("the session's result was not saved: {e}");
            }
        }
        if verdict == "failed" {
            warn!(
                "FSR4 not active for {}: {reason} status={}",
                values::str_of(appid),
                status.map_or("None".into(), |s| self
                    .tilde(&values::str_of(&Value::Object(s))))
            );
        }
        Ok(with(
            ok(None),
            &pairs([
                ("managed", json!(true)),
                ("verdict", json!(verdict)),
                ("reason", json!(reason)),
            ]),
        ))
    }

    /// Hashing and copying game files (~85 MB), off the thread that answers the panel, as Python's `asyncio.to_thread`.
    /// The caller holds `lock`, so changes stay one at a time; the others read the list as it was until this ends.
    async fn change<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Manifest) -> T + Send + 'static,
    ) -> T {
        let mut manifest = self.manifest.borrow().clone();
        let done = tokio::task::spawn_blocking(move || {
            let result = work(&mut manifest);
            (manifest, result)
        })
        .await;
        match done {
            Ok((manifest, result)) => {
                *self.manifest.borrow_mut() = manifest;
                result
            }
            // the RPC boundary answers a panic as an unexpected error
            Err(e) => std::panic::resume_unwind(e.into_panic()),
        }
    }

    /// `_unload`: in effect at once; a running download or update is cancelled, nothing waits for the network.
    fn unload(&self) {
        self.cancel.borrow().cancel();
        self.updates.close();
    }
}

/// `entry.get("missed", 0) + 1`.
fn plus_one(missed: Option<&Value>) -> Result<Value, Error> {
    Ok(match missed {
        None => json!(1),
        Some(Value::Bool(b)) => json!(i64::from(*b) + 1),
        Some(Value::Number(n)) if n.is_f64() => json!(n.as_f64().unwrap_or(0.0) + 1.0),
        Some(Value::Number(n)) => match n.as_i64() {
            Some(i) => json!(i + 1),
            None => json!(n.as_u64().unwrap_or(0).saturating_add(1)),
        },
        Some(_) => {
            return Err(Error::new(
                "TypeError",
                "can only concatenate to int, not int",
            ));
        }
    })
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

fn extra(key: &str, value: Value) -> Map<String, Value> {
    pairs([(key, value)])
}

fn pairs<const N: usize>(items: [(&str, Value); N]) -> Map<String, Value> {
    items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect()
}

fn plugin(fsr4: Rc<Fsr4>, ready: Ready) -> Plugin {
    let rpc = Boundary::new(Some(ready.clone()));
    let s = || fsr4.clone();
    let optional_options = [("launch_options", json!(""))];
    let (s1, s2, s3, s4, s5, s6, s7, s8, s9, s10) =
        (s(), s(), s(), s(), s(), s(), s(), s(), s(), s());
    let (s11, s12, s13, s14, s15, s16, s17, s18, s19) =
        (s(), s(), s(), s(), s(), s(), s(), s(), s());
    Plugin::new()
        .rpc(&rpc, "get_state", &[], &[], move |[]| {
            let s = s1.clone();
            async move { Ok(ok(Some(s.state()?))) }
        })
        .rpc(
            &rpc,
            "set_setting",
            &["key", "value"],
            &[],
            move |[key, value]| {
                let s = s2.clone();
                async move { s.set_setting(&key, &value).await }
            },
        )
        .rpc(
            &rpc,
            "apply_watermark",
            &["appid", "launch_options"],
            &[],
            move |[appid, options]| {
                let s = s3.clone();
                async move { s.apply_watermark(&appid, &options).await }
            },
        )
        .rpc(&rpc, "check_for_updates", &[], &[], move |[]| {
            let s = s4.clone();
            async move { Ok(s.updates.check(true).await) }
        })
        .rpc(
            &rpc,
            "perform_update",
            &["expected_version"],
            &[],
            move |[expected]| {
                let s = s5.clone();
                async move { Ok(s.updates.download(&values::str_of(&expected)).await) }
            },
        )
        .rpc(&rpc, "scan_games", &[], &[], move |[]| {
            let s = s6.clone();
            async move { s.scan_games().await }
        })
        .rpc(&rpc, "startup_notice", &[], &[], move |[]| {
            let s = s7.clone();
            async move { s.startup_notice().await }
        })
        .rpc(&rpc, "download_dll", &[], &[], move |[]| {
            let s = s8.clone();
            async move { s.download_dll().await }
        })
        .rpc(&rpc, "download_progress", &[], &[], move |[]| {
            let s = s9.clone();
            async move {
                // what the panel polls during the download: no file is read
                let download = Value::Object(s.download.borrow().clone());
                Ok(with(
                    ok(None),
                    &pairs([("download", download), ("dll_ready", json!(s.dll_ok.get()))]),
                ))
            }
        })
        .rpc(&rpc, "verify_library", &[], &[], move |[]| {
            let s = s10.clone();
            async move { s.verify_library().await }
        })
        .rpc(&rpc, "cancel_download", &[], &[], move |[]| {
            let s = s11.clone();
            async move {
                s.cancel.borrow().cancel();
                info!("download cancel requested");
                Ok(ok(Some(s.state()?)))
            }
        })
        .rpc(
            &rpc,
            "enable_game",
            &["appid", "launch_options"],
            &[],
            move |[appid, options]| {
                let s = s12.clone();
                async move { s.enable_game(&appid, &options).await }
            },
        )
        .rpc(
            &rpc,
            "disable_game",
            &["appid", "launch_options"],
            &[],
            move |[appid, options]| {
                let s = s13.clone();
                async move { s.disable_game(&appid, &options).await }
            },
        )
        .rpc(
            &rpc,
            "launch_options_saved",
            &["appid", "saved"],
            &[],
            move |[appid, saved]| {
                let s = s14.clone();
                async move { s.launch_options_saved(&appid, &saved).await }
            },
        )
        .rpc(&rpc, "session_started", &["appid"], &[], move |[appid]| {
            let s = s15.clone();
            async move { s.session_started(&appid) }
        })
        .rpc(&rpc, "session_check", &["appid"], &[], move |[appid]| {
            let s = s16.clone();
            async move { s.session_check(&appid) }
        })
        .rpc(
            &rpc,
            "session_ended",
            &["appid"],
            &optional_options,
            move |[appid, options]| {
                let s = s17.clone();
                async move { s.session_ended(&appid, &options).await }
            },
        )
        .on_main(move || async move {
            if let Err(e) = s18.start().await {
                error!("start: {e}");
            } else {
                // the first panel open should not wait for a library walk
                s18.startup_scan.send_replace(false);
                let s = s18.clone();
                tokio::task::spawn_local(async move {
                    if let Err(e) = s.scan().await {
                        error!("startup scan: {e}");
                    }
                    // before the scan counts as done, so the first panel already sees clean folders; under the lock,
                    // so a turn-on never loses its temp link to it
                    let _lock = s.lock.lock().await;
                    Fsr4::remove_leftovers(s.game_folders()).await;
                    let finished = s.change(install::finish_pending).await;
                    if finished > 0 {
                        info!(
                            "took out {finished} game(s) whose turn-on or turn-off did not finish"
                        );
                    }
                    s.startup_scan.send_replace(true);
                });
            }
            ready.set(); // also after a failure: the calls then answer instead of hanging
        })
        .on_unload(move || async move { s19.unload() })
        // Decky runs this on every plugin *update* too (an update is uninstall + install), so tearing games down here
        // would switch FSR4 off everywhere on each update. Games stay as they are and the manifest survives in the
        // settings folder; "Turn off FSR4 and restore all games" in the panel is the full cleanup before an uninstall.
        .on_uninstall(move || async move {
            info!(
                "uninstall/update: leaving {} game(s) configured",
                fsr4.manifest.borrow().entries.len()
            );
        })
}

fn main() {
    // without these folders every path would be relative to wherever the process was started
    let folders = (
        dk::user_home(),
        dk::plugin::plugin_dir(),
        dk::plugin::settings_dir(),
        dk::plugin::runtime_dir(),
    );
    let (Ok(home), Some(plugin_dir), Some(settings_dir), Some(data_dir)) = folders else {
        eprintln!(
            "FSR4 Injector cannot start: Decky did not say where the home, plugin, settings and data folders are"
        );
        std::process::exit(1);
    };
    let paths = Paths {
        home,
        plugin_dir,
        settings_dir,
        data_dir,
        os_release: PathBuf::from(env::OS_RELEASE),
        dri: PathBuf::from(gpu::DRI),
        sysfs: PathBuf::from(gpu::SYSFS),
    };
    plugin(Rc::new(Fsr4::new(paths)), Ready::new()).run()
}

#[cfg(test)]
mod tests;
