// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
// Copyright (c) 2026 Rayek

//! What the panel's calls do: the state it shows, turning games on and off, the download and the sessions.

use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use dk::net::Cancel;
use dk::plugin::{error, info, warn};
use dk::rpc::{fail, ok, with};
use dk::update::{Channel, Config, Updates};
use dk::{Error, json};
use serde::Serialize;
use serde_json::{Map, Value};

use crate::env::{self, Fingerprint};
use crate::gpu::{self, Gpu};
use crate::install::{self, Sources};
use crate::manifest::{Entry, Failure, Manifest};
use crate::{dll, games, paths};

const REPOSITORY: &str = "Rayekkk/FSR4Injector";
/// Turning many games off asks for them one after another: a game that a walk of the library this recent did not find is
/// not looked for again.
const JUST_WALKED: Duration = Duration::from_secs(10);

/// The switches in the panel.
#[derive(Clone, Serialize)]
struct Settings {
    /// Turning a game on also adds the launch option.
    auto_launch_options: bool,
    /// AMD's FSR 4 watermark with it.
    watermark: bool,
    /// A toast during the game once FSR 4 runs.
    session_toast: bool,
    /// What else the file has, kept as it is.
    #[serde(skip)]
    other: Map<String, Value>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            auto_launch_options: true,
            watermark: false,
            session_toast: false,
            other: Map::new(),
        }
    }
}

impl Settings {
    /// The switch the panel calls `key`.
    fn switch(&mut self, key: &str) -> Option<&mut bool> {
        match key {
            "auto_launch_options" => Some(&mut self.auto_launch_options),
            "watermark" => Some(&mut self.watermark),
            "session_toast" => Some(&mut self.session_toast),
            _ => None,
        }
    }

    /// Key by key: a switch with a value of a wrong kind has its default.
    fn read(saved: Value) -> Self {
        let mut settings = Self::default();
        for (key, value) in saved.as_object().cloned().unwrap_or_default() {
            match (settings.switch(&key), value.as_bool()) {
                (Some(switch), Some(on)) => *switch = on,
                (Some(_), None) => {}
                (None, _) => {
                    settings.other.insert(key, value);
                }
            }
        }
        settings
    }

    /// A damaged or unreadable file gives the defaults (it is replaced on the next change).
    fn load(path: &Path) -> Self {
        Self::read(read_object(path).unwrap_or_else(|e| {
            warn!("settings could not be read ({}); using defaults", e.shown());
            json!({})
        }))
    }

    fn save(&self, path: &Path) -> Result<(), Error> {
        let file = add(json!(self), json!(self.other));
        dk::fs::write_json(path, &file, &Default::default())?;
        Ok(())
    }
}

/// A JSON file of the plugin's own; `{}` when there is none.
fn read_object(path: &Path) -> Result<Value, Error> {
    let options = dk::fs::Json {
        validate: Some(&dk::json::require_object),
        ..Default::default()
    };
    dk::fs::read_json(path, json!({}), &options)
}

/// `answer` with these fields too.
fn add(answer: Value, fields: Value) -> Value {
    with(answer, fields.as_object().unwrap_or(&Map::new()))
}

/// Where the plugin reads and writes; a test points them elsewhere.
pub struct Paths {
    pub home: PathBuf,
    pub plugin_dir: PathBuf,
    pub settings_dir: PathBuf,
    pub data_dir: PathBuf,
    pub os_release: PathBuf,
    pub dri: PathBuf,
    pub sysfs: PathBuf,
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

    fn manifest(&self) -> PathBuf {
        self.settings_dir.join("manifest.json")
    }

    fn settings(&self) -> PathBuf {
        self.settings_dir.join("settings.json")
    }
}

fn gpu_unsupported(gpu: &Gpu) -> String {
    format!(
        "AMD's FSR 4 has no model for this GPU (PCI 1002:{:04x}, family {}, revision {}), so games would stay on \
         FSR 3.",
        gpu.device, gpu.family, gpu.rev
    )
}

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
enum Phase {
    Idle,
    Running,
    Done,
    Error,
}

/// The download of AMD's library, as the panel shows it.
#[derive(Serialize)]
struct Download {
    state: Phase,
    done: u64,
    total: u64,
    error: String,
}

impl Download {
    fn new(state: Phase) -> Self {
        Self {
            state,
            done: 0,
            total: dll::RECIPE.packed_size,
            error: String::new(),
        }
    }
}

/// The plugin's state between calls.
pub struct Fsr4 {
    paths: Paths,
    version: String,
    updates: Updates,
    manifest: RefCell<Manifest>,
    settings: RefCell<Settings>,
    games: RefCell<Vec<games::Game>>,
    download: RefCell<Download>,
    dll_ok: Cell<bool>,
    gpu: RefCell<Option<Gpu>>,
    lock: tokio::sync::Mutex<()>,
    cancel: RefCell<Cancel>,
    /// appid -> session start (epoch s)
    sessions: RefCell<HashMap<u64, f64>>,
    /// when the last walk of the library ended
    scanned: Cell<Option<Instant>>,
    /// false while the startup scan runs: a panel opened meanwhile waits for it instead of walking the library twice
    startup_scan: tokio::sync::watch::Sender<bool>,
}

impl Fsr4 {
    pub fn new(paths: Paths) -> Self {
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
            manifest: RefCell::new(Manifest::open(paths.manifest())),
            settings: RefCell::default(),
            games: RefCell::default(),
            download: RefCell::new(Download::new(Phase::Idle)),
            dll_ok: Cell::new(false),
            gpu: RefCell::default(),
            lock: tokio::sync::Mutex::new(()),
            cancel: RefCell::default(),
            sessions: RefCell::default(),
            scanned: Cell::new(None),
            startup_scan: tokio::sync::watch::Sender::new(true),
            updates: Updates::new(config),
            version,
            paths,
        }
    }

    /// `on_main`, up to the startup scan; everything the calls read exists before anything that can fail.
    pub async fn start(&self) {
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
        *self.settings.borrow_mut() = Settings::load(&self.paths.settings());
        self.check_library().await;
        let gpu = gpu::detect(&self.paths.dri, &self.paths.sysfs);
        info!("GPU: {}", json!(gpu));
        *self.gpu.borrow_mut() = gpu;
        let refreshed = install::refresh_shim(&mut self.manifest.borrow_mut(), &self.paths.shim());
        if refreshed > 0 {
            info!("updated amdxc64.dll in {refreshed} configured game(s)");
        }
    }

    /// The rest of the start, once the calls answer: the first panel open should not wait for a library walk.
    pub fn start_scan(self: &Rc<Self>) {
        self.startup_scan.send_replace(false);
        let s = self.clone();
        tokio::task::spawn_local(async move {
            // a task of its own: scan_games waits for its end, also when it panics
            let scan = tokio::task::spawn_local(s.clone().scan_and_clean());
            if scan.await.is_err() {
                error!("startup scan: {}", dk::panicked());
            }
            s.startup_scan.send_replace(true);
        });
    }

    async fn scan_and_clean(self: Rc<Self>) {
        if let Err(e) = self.scan().await {
            error!("startup scan: {e}");
        }
        // before the scan counts as done, so the first panel already sees clean folders; under the lock, so a turn-on
        // never loses its temp link to it
        let _lock = self.lock.lock().await;
        remove_leftovers(self.game_folders()).await;
        self.follow_moved().await;
        match self.change(|m| Ok(install::finish_pending(m))).await {
            Ok(0) => {}
            Ok(finished) => {
                info!("took out {finished} game(s) whose turn-on or turn-off did not finish");
            }
            Err(e) => error!("unfinished turn-ons and turn-offs: {e}"),
        }
    }

    /// Whether AMD's library is there and whole. Hashing 82 MB takes a moment: off the thread that answers the panel.
    async fn check_library(&self) {
        let ffx = self.paths.ffx();
        let valid = dk::blocking(move || Ok(dll::is_valid(&ffx))).await;
        self.dll_ok.set(valid.unwrap_or(false));
    }

    /// `game` as the panel shows it, with how it is set up and what its last session said.
    fn game_view(&self, appid: u64, game: Value) -> Value {
        let manifest = self.manifest.borrow();
        let entry = manifest.entries.get(&appid);
        let status = entry.and_then(install::read_status);
        let (mut verdict, mut reason) = install::verdict(status.as_ref());
        if let Some(entry) = entry {
            if let Some(why) = install::remembered_failure(entry, status.as_ref()) {
                (verdict, reason) = ("failed", why.to_owned());
            }
            let verified = entry.verified.as_ref().filter(|_| verdict == "ok");
            let changed = verified.map(|v| v.changes(&self.paths.os_release));
            if let Some(changed) = changed.filter(|c| !c.is_empty()) {
                verdict = "changed";
                reason = format!(
                    "Updated since FSR4 was last confirmed: {}. Play once to re-check.",
                    changed.join(", ")
                );
            }
        }
        add(
            game,
            json!({"enabled": entry.is_some_and(|e| !e.pending), "verdict": verdict, "reason": reason,
                   "managed_options": entry.is_some_and(|e| e.launch_applied.is_some()),
                   "watermark": entry.is_some_and(install::our_watermark)}),
        )
    }

    /// Text for the log, with the home folder as `~`.
    fn tilde(&self, text: &str) -> String {
        text.replace(&*self.paths.home.to_string_lossy(), "~")
    }

    /// The panel's state; reads each set-up game's status file.
    fn state(&self) -> Value {
        let found = self.games.borrow();
        let mut games: Vec<Value> = found
            .iter()
            .map(|g| self.game_view(g.appid, json!(g)))
            .collect();
        for (appid, entry) in &self.manifest.borrow().entries {
            // off and not found: only waiting for its drive (finish_pending), nothing to switch
            if !entry.pending && !found.iter().any(|g| g.appid == *appid) {
                let game = json!({"appid": appid, "name": format!("App {appid}"),
                                  "target_dir": entry.target_dir, "anticheat": false, "ffx_by_amd": true});
                let mut game = self.game_view(*appid, game);
                if self.scanned.get().is_some() {
                    game["missing"] = json!(true);
                    game["reason"] = json!(
                        "Not found: it is uninstalled, its drive is not connected, or it no longer has an FSR 3.1 DLL. \
                        Turn it off if you no longer have the game."
                    );
                }
                games.push(game);
            }
        }
        let recipe = &dll::RECIPE;
        json!({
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
            "scanned": self.scanned.get().is_some(),
            "error": self.manifest.borrow().problem, // stays on screen: no game can be changed while it is set
            "games": games,
        })
    }

    pub async fn get_state(self: Rc<Self>, (): ()) -> Result<Value, Error> {
        Ok(ok(Some(self.state())))
    }

    pub async fn set_setting(self: Rc<Self>, (key, on): (String, bool)) -> Result<Value, Error> {
        {
            let _lock = self.lock.lock().await; // two quick changes would both start from the same old settings
            let mut new = self.settings.borrow().clone();
            let Some(switch) = new.switch(&key) else {
                return Ok(fail("Unknown setting.", Some(self.state())));
            };
            *switch = on;
            match new.save(&self.paths.settings()) {
                Ok(()) => *self.settings.borrow_mut() = new,
                Err(e) if e.is_os() => {
                    // the switch stays as it was, in memory too
                    error!("settings not saved: {e}");
                    let why = format!("The setting could not be saved ({}).", e.shown());
                    return Ok(fail(why, Some(self.state())));
                }
                Err(e) => return Err(e),
            }
        }
        info!("setting {key} = {on}");
        Ok(ok(Some(self.state())))
    }

    pub async fn apply_watermark(
        self: Rc<Self>,
        (appid, options): (u64, String),
    ) -> Result<Value, Error> {
        let on = self.settings.borrow().watermark;
        let new = {
            let _lock = self.lock.lock().await;
            install::set_watermark(&mut self.manifest.borrow_mut(), appid, &options, on)
        };
        let refused = match new {
            Ok(Some(new)) => {
                info!("watermark {} for {appid}", if on { "on" } else { "off" });
                return Ok(add(ok(None), json!({"launch_options": new})));
            }
            Ok(None) => fail(
                "FSR4 Injector does not manage this game's launch options.",
                None,
            ),
            Err(e) if e.is_refusal() => fail(e.message(), None),
            Err(e) => return Err(e),
        };
        Ok(add(refused, json!({"launch_options": options})))
    }

    pub async fn check_for_updates(self: Rc<Self>, (channel,): (Channel,)) -> Result<Value, Error> {
        Ok(self.updates.check_in(channel, true).await)
    }

    pub async fn perform_update(
        self: Rc<Self>,
        (expected, channel): (String, Channel),
    ) -> Result<Value, Error> {
        Ok(self.updates.download_from(channel, &expected).await)
    }

    pub async fn scan_games(self: Rc<Self>, (): ()) -> Result<Value, Error> {
        let mut done = self.startup_scan.subscribe();
        if !*done.borrow() {
            let _ = done.wait_for(|finished| *finished).await;
            if self.scanned.get().is_none() {
                return Err(Error::other("the startup scan failed"));
            }
            return Ok(ok(Some(self.state())));
        }
        self.scan_and_follow().await?;
        Ok(ok(Some(self.state())))
    }

    /// A failed walk keeps the games found before.
    async fn scan(&self) -> Result<(), Error> {
        let root = self.paths.steam_root();
        let keep: HashSet<u64> = self.manifest.borrow().entries.keys().copied().collect();
        // walking the library takes a while: off the thread that answers the panel
        let found = dk::blocking(move || Ok(games::scan(&root, &keep))).await?;
        *self.games.borrow_mut() = found;
        self.scanned.set(Some(Instant::now()));
        Ok(())
    }

    /// After a scan the panel asked for. Not in `scan` itself: turning a game on or off calls that with `lock` held.
    async fn scan_and_follow(&self) -> Result<(), Error> {
        self.scan().await?;
        let _lock = self.lock.lock().await;
        self.follow_moved().await;
        Ok(())
    }

    /// Points the games set up at the folders the last scan found them in, so their session status is read there and
    /// they get the bundled DLL the start could not bring to the old folder. The caller holds `lock`.
    async fn follow_moved(&self) {
        let moved: Vec<(u64, String)> = {
            let (manifest, games) = (self.manifest.borrow(), self.games.borrow());
            let elsewhere = |g: &&games::Game| {
                let entry = manifest.entries.get(&g.appid);
                entry.is_some_and(|e| e.target_dir != g.target_dir)
            };
            let moved = games.iter().filter(elsewhere);
            moved.map(|g| (g.appid, g.target_dir.clone())).collect()
        };
        if moved.is_empty() {
            return;
        }
        let shim = self.paths.shim();
        let follow = move |m: &mut Manifest| {
            for (appid, folder) in &moved {
                install::follow(m, *appid, folder);
            }
            Ok(install::refresh_shim(m, &shim))
        };
        match self.change(follow).await {
            Ok(0) => {}
            Ok(refreshed) => info!("updated amdxc64.dll in {refreshed} moved game(s)"),
            Err(e) => error!("games that moved: {e}"),
        }
    }

    /// Where the last scan found the game.
    fn found_in(&self, appid: u64) -> Option<String> {
        let games = self.games.borrow();
        let game = games.iter().find(|g| g.appid == appid);
        game.map(|g| g.target_dir.clone())
    }

    /// The same, while its FidelityFX DLL is there: Steam can have moved or removed the game since, and what is left of
    /// its folder (mods, saves) is no place for our files.
    fn still_in(&self, appid: u64) -> Option<String> {
        let games = self.games.borrow();
        let game = games.iter().find(|g| g.appid == appid)?;
        let dll = paths::path(&game.target_dir).join(&game.ffx_dll);
        // a folder that cannot be looked into is not gone: the turn-on says what is wrong with it
        dll.try_exists()
            .unwrap_or(true)
            .then(|| game.target_dir.clone())
    }

    /// Every folder the plugin puts its DLLs in: the games found and the ones set up (also those not found now).
    fn game_folders(&self) -> Vec<PathBuf> {
        let (manifest, games) = (self.manifest.borrow(), self.games.borrow());
        let set_up = manifest.entries.values().map(|e| &e.target_dir);
        let found = games.iter().map(|g| &g.target_dir);
        let folders: BTreeSet<&String> = set_up.chain(found).collect();
        folders.into_iter().map(|f| paths::path(f)).collect()
    }

    pub async fn startup_notice(self: Rc<Self>, (): ()) -> Result<Value, Error> {
        let path = self.paths.settings_dir.join("env.json");
        let now = env::steamos_build(&self.paths.os_release);
        let mut saved = read_object(&path).unwrap_or_else(|_| json!({}));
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
            saved["steamos"] = json!(now);
            // the message is still shown; it may come once more next time
            if let Err(e) = dk::fs::write_json(&path, &saved, &Default::default()) {
                if !e.is_os() {
                    return Err(e);
                }
                warn!("env.json not saved: {e}");
            }
        }
        Ok(add(ok(None), json!({"message": message})))
    }

    pub async fn download_dll(self: Rc<Self>, (): ()) -> Result<Value, Error> {
        self.download_by(dll::fetch).await
    }

    async fn download_by<F>(self: Rc<Self>, fetch: F) -> Result<Value, Error>
    where
        F: AsyncFnOnce(&Path, &Cancel, &dyn Fn(u64)) -> Result<(), Error> + 'static,
    {
        if self.download.borrow().state == Phase::Running {
            return Ok(fail("The download is already running.", Some(self.state())));
        }
        *self.download.borrow_mut() = Download::new(Phase::Running);
        let cancel = Cancel::new();
        *self.cancel.borrow_mut() = cancel.clone();
        let cancelled = cancel.clone();
        info!("AMD FSR4 DLL download started");
        let s = self.clone();
        // a task of its own: a panic in it must not leave the download "running" for good
        let result = tokio::task::spawn_local(async move {
            let progress = |done: u64| s.download.borrow_mut().done = done;
            fetch(&s.paths.ffx(), &cancel, &progress).await
        });
        let result = result.await.unwrap_or_else(|_| Err(dk::panicked()));
        let why = match &result {
            Ok(()) => {
                self.dll_ok.set(true);
                self.download.borrow_mut().state = Phase::Done;
                info!("AMD FSR4 DLL downloaded and verified");
                return Ok(ok(Some(self.state())));
            }
            Err(e) if e.is_refusal() => e.message(),
            Err(_) => dk::rpc::UNEXPECTED,
        };
        if cancelled.is_cancelled() {
            // the user's own choice, not a failure to show; what else went wrong at that moment is in the log
            *self.download.borrow_mut() = Download::new(Phase::Idle);
            if let Err(e) = result {
                warn!("AMD FSR4 DLL download stopped after Cancel: {e}");
            }
            return Ok(ok(Some(self.state())));
        }
        {
            let mut download = self.download.borrow_mut();
            download.state = Phase::Error;
            download.error = why.to_owned();
        }
        match result {
            Err(e) if !e.is_refusal() => Err(e), // logged by the RPC boundary
            _ => {
                error!("DLL download failed: {why}");
                Ok(fail(why, Some(self.state())))
            }
        }
    }

    /// What the panel polls during the download: no file is read.
    pub async fn download_progress(self: Rc<Self>, (): ()) -> Result<Value, Error> {
        Ok(add(
            ok(None),
            json!({"download": *self.download.borrow(), "dll_ready": self.dll_ok.get()}),
        ))
    }

    pub async fn cancel_download(self: Rc<Self>, (): ()) -> Result<Value, Error> {
        self.cancel.borrow().cancel();
        info!("download cancel requested");
        Ok(ok(Some(self.state())))
    }

    pub async fn verify_library(self: Rc<Self>, (): ()) -> Result<Value, Error> {
        self.check_library().await;
        self.scan_and_follow().await?; // a game update can have moved a game's FidelityFX DLL, and our files go next to it
        Ok(ok(Some(self.state())))
    }

    pub async fn enable_game(
        self: Rc<Self>,
        (appid, current): (u64, String),
    ) -> Result<Value, Error> {
        let _lock = self.lock.lock().await;
        let problem = self.manifest.borrow().problem.clone();
        if !problem.is_empty() {
            return Ok(fail(problem, Some(self.state())));
        }
        const NOT_FOUND: &str = "Game not found; rescan the library.";
        if self.found_in(appid).is_none() {
            return Ok(fail(NOT_FOUND, None));
        }
        if !(self.dll_ok.get() && self.paths.shim().is_file()) {
            return Ok(fail("Download the AMD FSR4 DLL first.", None));
        }
        let Some(gpu) = self.gpu.borrow().clone() else {
            let why = "No AMD GPU was found, or its details could not be read.";
            return Ok(fail(why, None));
        };
        if gpu.model.is_none() {
            return Ok(fail(gpu_unsupported(&gpu), None));
        }
        let mut folder = self.still_in(appid);
        if folder.is_none() {
            self.scan().await?; // it renews the whole list, so turning on many games walks the library once
            folder = self.still_in(appid);
        }
        let Some(folder) = folder else {
            return Ok(fail(NOT_FOUND, Some(self.state())));
        };
        let sources = Sources {
            shim: self.paths.shim(),
            ffx: self.paths.ffx(),
            gpu,
        };
        let (auto, watermark) = {
            let settings = self.settings.borrow();
            (settings.auto_launch_options, settings.watermark)
        };
        let before = self.manifest.borrow().entries.get(&appid).cloned();
        remove_leftovers(vec![paths::path(&folder)]).await;
        let (target, options) = (folder.clone(), current.clone());
        let options = self
            .change(move |manifest| {
                install::enable(
                    manifest, appid, &target, &sources, &options, auto, watermark,
                )
            })
            .await;
        match options {
            Ok(options) => {
                let folder = paths::shown(&folder);
                info!("enabled FSR4 for {appid} in {}", self.tilde(&folder));
                let answer = ok(Some(self.state()));
                Ok(add(answer, json!({"launch_options": options})))
            }
            Err(e) if e.is_refusal() => {
                warn!("enable {appid}: {}", e.message());
                let answer = fail(e.message(), Some(self.state()));
                // a game that was on and is not any more (its folder moved, then the turn-on failed): our launch
                // option goes as on turning off
                let gone = !self.manifest.borrow().entries.contains_key(&appid);
                Ok(match before.filter(|_| gone) {
                    Some(entry) => {
                        let options = install::restored_options(&entry, &current);
                        add(answer, json!({"launch_options": options}))
                    }
                    None => answer,
                })
            }
            Err(e) => Err(e),
        }
    }

    pub async fn disable_game(
        self: Rc<Self>,
        (appid, options): (u64, String),
    ) -> Result<Value, Error> {
        let _lock = self.lock.lock().await;
        let problem = self.manifest.borrow().problem.clone();
        if !problem.is_empty() {
            return Ok(fail(problem, Some(self.state())));
        }
        let before = self.manifest.borrow().entries.get(&appid).cloned();
        let folder = before.as_ref().map(|e| paths::path(&e.target_dir));
        remove_leftovers(folder.into_iter().collect()).await;
        // the game can have moved since the last scan
        let walked = self.scanned.get();
        let just_walked = walked.is_some_and(|at| at.elapsed() < JUST_WALKED);
        if before.is_some()
            && self.still_in(appid).is_none()
            && !(just_walked && self.found_in(appid).is_none())
            && let Err(e) = self.scan().await
        {
            warn!("disable {appid}: the game was not looked for again: {e}");
        }
        let (found, current) = (self.found_in(appid), options.clone());
        let off = self
            .change(move |manifest| {
                if let Some(found) = found {
                    install::follow(manifest, appid, &found);
                }
                Ok(install::disable(manifest, appid, &current))
            })
            .await;
        let off = match (off, before) {
            (Ok(off), _) => off,
            (Err(e), Some(before)) if self.entry_on(appid).is_none() => {
                // it got far enough to be off, and only `before` still knows the options to give back
                error!("disable {appid}: {e}");
                let restored = install::restored_options(&before, &options);
                let answer = fail(dk::rpc::UNEXPECTED, Some(self.state()));
                return Ok(add(answer, json!({"launch_options": restored})));
            }
            (Err(e), _) => return Err(e),
        };
        info!("disabled FSR4 for {appid}, kept={:?}", off.kept);
        // a list not saved: still the launch options to give back, with the error shown
        let answer = match &off.error {
            Some(error) => fail(error, Some(self.state())),
            None => ok(Some(self.state())),
        };
        Ok(add(answer, json!(off)))
    }

    pub async fn launch_options_saved(
        self: Rc<Self>,
        (appid, saved): (u64, String),
    ) -> Result<Value, Error> {
        {
            let _lock = self.lock.lock().await;
            let mut manifest = self.manifest.borrow_mut();
            let entry = manifest.entries.get_mut(&appid);
            let saved = install::strip(&saved);
            let Some(applied) = entry
                .and_then(|e| e.launch_applied.as_mut())
                .filter(|applied| *applied != saved)
            else {
                return Ok(ok(None));
            };
            warn!(
                "launch options of {appid}: Steam kept {}, not {}",
                self.tilde(&format!("{saved:?}")),
                self.tilde(&format!("{applied:?}"))
            );
            *applied = saved.to_owned();
            if let Err(e) = manifest.save() {
                error!("the launch options Steam kept were not saved: {e}");
            }
        }
        let why = "Steam did not keep the new launch options, so FSR4 may not load. Turn the game off and on again, \
                   or add the launch option by hand.";
        Ok(fail(why, Some(self.state())))
    }

    /// The game's entry when FSR 4 is on for it.
    fn entry_on(&self, appid: u64) -> Option<Entry> {
        let manifest = self.manifest.borrow();
        manifest.entries.get(&appid).filter(|e| !e.pending).cloned()
    }

    pub async fn session_started(self: Rc<Self>, (appid,): (u64,)) -> Result<Value, Error> {
        let entry = self.entry_on(appid);
        let managed = entry.is_some();
        if let Some(entry) = entry {
            self.sessions.borrow_mut().insert(appid, now());
            // the game can have moved since the last scan, and its status would be read in the old folder
            let ours = paths::path(&entry.target_dir).join(install::SHIM);
            if ours.try_exists().is_ok_and(|there| !there)
                && let Err(e) = self.clone().scan_games(()).await
            {
                warn!("session of {appid}: the game was not looked for again: {e}");
            }
        }
        let watch = managed && self.settings.borrow().session_toast;
        Ok(add(ok(None), json!({"managed": managed, "watch": watch})))
    }

    pub async fn session_check(self: Rc<Self>, (appid,): (u64,)) -> Result<Value, Error> {
        let manifest = self.manifest.borrow();
        let status = manifest.entries.get(&appid).and_then(install::read_status);
        let start = self.sessions.borrow().get(&appid).copied();
        let running = install::running_model(status.as_ref(), start);
        Ok(add(ok(None), json!({"running": running})))
    }

    pub async fn session_ended(
        self: Rc<Self>,
        (appid, launch_options): (u64, Option<String>),
    ) -> Result<Value, Error> {
        let Some(entry) = self.entry_on(appid) else {
            return Ok(add(ok(None), json!({"managed": false})));
        };
        let answer = |verdict: &str, reason: &str| {
            let fields = json!({"managed": true, "verdict": verdict, "reason": reason});
            Ok(add(ok(None), fields))
        };
        let Some(start) = self.sessions.borrow_mut().remove(&appid) else {
            // started before this backend (Decky restarted): an older status file proves nothing
            return answer(
                "unknown",
                "The game started before FSR4 Injector was loaded; play again to check FSR4.",
            );
        };
        let status = install::read_status(&entry);
        let managed = entry.launch_applied.is_some();
        let (mut verdict, mut reason) =
            install::session_verdict(status.as_ref(), start, launch_options.as_deref(), managed);
        {
            let _lock = self.lock.lock().await;
            let mut manifest = self.manifest.borrow_mut();
            if let Some(entry) = manifest.entries.get_mut(&appid) {
                // one session without our DLL is usually a launcher closed early; twice in a row is worth a warning
                let missed = match verdict {
                    "missed" => entry.missed.unwrap_or(0).saturating_add(1),
                    _ => 0,
                };
                entry.missed = Some(missed);
                if missed >= 2 {
                    verdict = "failed";
                    reason += " It happened twice in a row.";
                }
                match verdict {
                    "failed" => {
                        let reason = reason.clone();
                        let since = start;
                        entry.failed = Some(Failure { since, reason });
                    }
                    "missed" => {} // proves nothing either way: an earlier failure stays
                    _ => entry.failed = None,
                }
                if let Some(status) = status.as_ref().filter(|_| verdict == "ok") {
                    entry.verified = Some(Fingerprint::of(status, &self.paths.os_release));
                }
            }
            // the session's verdict is shown all the same
            if let Err(e) = manifest.save() {
                error!("the session's result was not saved: {e}");
            }
        }
        if verdict == "failed" {
            let status = status.map_or("none".into(), |s| self.tilde(s.raw.trim()));
            warn!("FSR4 not active for {appid}: {reason} status={status}");
        }
        answer(verdict, &reason)
    }

    /// Hashing and copying game files (~85 MB), off the thread that answers the panel. The caller holds `lock`, so
    /// changes stay one at a time; the others read the list as it was until this ends. A panic keeps the list
    /// as the work left it: what was done until then is recorded there, and the file may be older (a failed save).
    async fn change<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Manifest) -> Result<T, Error> + Send + 'static,
    ) -> Result<T, Error> {
        let mut manifest = self.manifest.borrow().clone();
        #[cfg(test)]
        let work = tests::on_trial(work);
        let (manifest, result) = dk::blocking(move || {
            let result = dk::caught(|| work(&mut manifest));
            Ok((manifest, result))
        })
        .await?;
        *self.manifest.borrow_mut() = manifest;
        result
    }

    /// How many games stay set up when Decky uninstalls the plugin.
    pub fn games_set_up(&self) -> usize {
        self.manifest.borrow().entries.len()
    }

    /// `on_unload`: in effect at once; a running download or update is cancelled, nothing waits for the network.
    pub fn unload(&self) {
        self.cancel.borrow().cancel();
        self.updates.close();
    }
}

/// Removes the temp files an interrupted copy or link left in these game folders, off the panel's thread.
async fn remove_leftovers(folders: Vec<PathBuf>) {
    let work = move || {
        Ok(install::remove_leftovers(
            folders.iter().map(PathBuf::as_path),
        ))
    };
    let removed = dk::blocking(work).await.unwrap_or(0);
    if removed > 0 {
        info!("removed {removed} leftover temp file(s) from game folders");
    }
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs_f64()
}

#[cfg(test)]
pub(crate) mod tests;
