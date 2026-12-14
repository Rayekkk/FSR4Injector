//! Backends in Rust for DeckyReloaded plugins
//! ([guide](https://github.com/DeckyReloaded/decky-reloaded/blob/main/docs/plugins/rust.md)).
//!
//! ```no_run
//! use drl_plugin::{Plugin, json};
//!
//! fn main() {
//!     Plugin::new()
//!         .method("add", |args| async move {
//!             let (a, b) = (args[0].as_i64().unwrap_or(0), args[1].as_i64().unwrap_or(0));
//!             Ok(json!(a + b))
//!         })
//!         .on_unload(|| async { drl_plugin::info!("bye") })
//!         .run()
//! }
//! ```
//!
//! The panel calls the methods with `callable` from `@decky/api`, as it would a Python backend. On DeckyReloaded the loader
//! runs the program itself; on Decky Loader the plugin's `main.py` (`shim/main.py` of this crate) runs it and relays to it.
//! Everything runs on one thread, so handlers need not be `Send`.
//!
//! The protocol, one JSON object per line on the Unix socket `DRL_PLUGIN_SOCKET`:
//! - in `{"id", "method", "args"}`, out `{"type": 1, "id", "res", "success"}`;
//! - out `{"type": 2, "event", "args"}`: [`emit`];
//! - in `{"events": true}`: events go to this connection, else to the first one;
//! - in `{"uninstall": bool, "confirm"?}`: the uninstall step runs at the stop; `{}` back with `confirm`;
//! - in `{"lifecycle": "unload" | "uninstall", "id"?}` (the shim only): that step, then a reply to `id`, or `{}`;
//! - SIGTERM or SIGINT: the unload step, the uninstall step when asked, exit 0. Under the shim the program also ends when
//!   the shim's connection closes; a step it started still ends then, within 10 s.
//!
//! One backend of a plugin runs at a time: a new one waits for the lock of the one before (`/run/drl-plugin/<name>.lock`
//! as root, else in the runtime folder) before its migration step; a stop, or its parent (the shim) ending, meanwhile ends
//! it before any step. With `DRL_PLUGIN_LOG` (the shim) it logs to that file.

#![warn(missing_docs)]
#![cfg_attr(not(unix), allow(dead_code))] // nothing serves the socket there

use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Mutex, OnceLock};

pub use serde_json::{Map, Value, json};
use tokio::sync::mpsc;

/// The version of the protocol this crate speaks; the plugin states it as `decky_reloaded.protocol` in `plugin.json`.
pub const PROTOCOL: u64 = 1;
/// The exit code that asks DeckyReloaded (and the shim) to start the backend again at once.
pub const RESTART_CODE: i32 = 75;

type Boxed<T> = Pin<Box<dyn Future<Output = T>>>;
type Handler = Rc<dyn Fn(Vec<Value>) -> Boxed<Result<Value, String>>>;
type Step = Rc<StepCell>;
type StepFn = Box<dyn FnOnce() -> Boxed<()>>;

/// A plugin's backend: its methods and the steps of its life, what `class Plugin` holds in a Python `main.py`.
#[derive(Clone, Default)]
pub struct Plugin {
    methods: HashMap<String, Handler>,
    main: Step,
    migration: Step,
    unload: Step,
    uninstall: Step,
}

/// A step of the plugin's life and whether it ran.
#[derive(Default)]
struct StepCell {
    f: RefCell<Option<StepFn>>,
    done: tokio::sync::OnceCell<()>,
}

fn step<F, Fut>(f: F) -> Step
where
    F: FnOnce() -> Fut + 'static,
    Fut: Future<Output = ()> + 'static,
{
    Rc::new(StepCell {
        f: RefCell::new(Some(Box::new(move || Box::pin(f()) as Boxed<()>))),
        done: tokio::sync::OnceCell::new(),
    })
}

/// Runs a step once. A call while it runs waits for its end; later calls do nothing.
async fn once(step: &Step) {
    step.done
        .get_or_init(|| async {
            let f = step.f.borrow_mut().take();
            if let Some(f) = f {
                f().await;
            }
        })
        .await;
}

impl Plugin {
    /// A backend with no methods and no steps.
    pub fn new() -> Self {
        Self::default()
    }

    /// A method the panel can call. `args` are the panel's arguments; an error is a text, as an exception in Python.
    pub fn method<F, Fut>(mut self, name: &str, f: F) -> Self
    where
        F: Fn(Vec<Value>) -> Fut + 'static,
        Fut: Future<Output = Result<Value, String>> + 'static,
    {
        let handler: Handler = Rc::new(move |args| Box::pin(f(args)));
        self.methods.insert(name.to_owned(), handler);
        self
    }

    /// `_main`: runs once the socket is served, beside the calls.
    pub fn on_main<F: FnOnce() -> Fut + 'static, Fut: Future<Output = ()> + 'static>(
        mut self,
        f: F,
    ) -> Self {
        self.main = step(f);
        self
    }

    /// `_migration`: runs to its end before anything else.
    pub fn on_migration<F: FnOnce() -> Fut + 'static, Fut: Future<Output = ()> + 'static>(
        mut self,
        f: F,
    ) -> Self {
        self.migration = step(f);
        self
    }

    /// `_unload`: the plugin stops. The loader kills it 5 s after asking.
    pub fn on_unload<F: FnOnce() -> Fut + 'static, Fut: Future<Output = ()> + 'static>(
        mut self,
        f: F,
    ) -> Self {
        self.unload = step(f);
        self
    }

    /// `_uninstall`: after the unload step, when the plugin is being uninstalled, and also when it is updated or goes back
    /// to an earlier version (an update is an uninstall and an install, as in Decky Loader). Keep the user's data here.
    pub fn on_uninstall<F: FnOnce() -> Fut + 'static, Fut: Future<Output = ()> + 'static>(
        mut self,
        f: F,
    ) -> Self {
        self.uninstall = step(f);
        self
    }

    /// Calls a method as the panel would, without a loader: for the plugin's own tests.
    ///
    /// ```
    /// use drl_plugin::{Plugin, json};
    ///
    /// let plugin = Plugin::new().method("twice", |args| async move { Ok(json!(args[0].as_i64().unwrap_or(0) * 2)) });
    /// assert_eq!(plugin.call("twice", vec![json!(4)]), Ok(json!(8)));
    /// ```
    ///
    /// # Errors
    ///
    /// The method's own error; the text a Python backend's exception gives when the method does not exist; a
    /// method that panicked; a runtime that could not start.
    ///
    /// # Panics
    ///
    /// When called inside an async runtime (it runs one of its own): call it from a plain `#[test]`.
    pub fn call(&self, method: &str, args: Vec<Value>) -> Result<Value, String> {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let runtime = runtime.map_err(|e| e.to_string())?;
        tokio::task::LocalSet::new().block_on(&runtime, self.answer(method, args))
    }

    async fn answer(&self, method: &str, args: Vec<Value>) -> Result<Value, String> {
        let handler = self.methods.get(method).cloned();
        let handler =
            handler.ok_or_else(|| format!("'Plugin' object has no attribute '{method}'"))?;
        // a panic in one method answers that call and leaves the others running
        let answer = tokio::task::spawn_local(async move { handler(args).await }).await;
        answer.unwrap_or_else(|e| Err(format!("{method} failed: {e}")))
    }

    /// Serves the loader until it stops the plugin, then ends the process: exit code 0 after a stop, 1 when it cannot
    /// serve the socket `DRL_PLUGIN_SOCKET`.
    #[cfg(unix)]
    pub fn run(self) -> ! {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        let code = match runtime {
            Ok(runtime) => tokio::task::LocalSet::new().block_on(&runtime, serve(self)),
            Err(e) => {
                error!("cannot start: {e}");
                1
            }
        };
        std::process::exit(code)
    }

    /// Plugins run on Linux only; elsewhere this says so and ends.
    #[cfg(not(unix))]
    pub fn run(self) -> ! {
        error!("plugins run on Linux only");
        std::process::exit(1)
    }

    /// One line in, at most one line out.
    async fn message(&self, line: &str, state: &State) -> Option<String> {
        let data: Value = serde_json::from_str(line).ok()?;
        if let Some(flag) = data.get("uninstall") {
            state.uninstalling.set(flag.as_bool().unwrap_or(false));
            return (data.get("confirm") == Some(&Value::Bool(true))).then(|| "{}".to_owned());
        }
        if let Some(step) = data.get("lifecycle").and_then(Value::as_str) {
            match step {
                "unload" => once(&self.unload).await,
                "uninstall" => {
                    // a stop while it runs waits for its end
                    state.uninstalling.set(true);
                    // never beside the unload step: the shim stops waiting for that after 4 s, it may still run
                    once(&self.unload).await;
                    once(&self.uninstall).await;
                }
                _ => {}
            }
            // with an id the answer is a reply the shim waits for
            let done = json!({"type": 1, "id": data["id"], "res": null, "success": true});
            return Some(if data.get("id").is_some() {
                done.to_string()
            } else {
                "{}".to_owned()
            });
        }
        let id = data.get("id").cloned().unwrap_or(Value::Null);
        let method = data["method"].as_str().unwrap_or_default();
        let result = if data.get("legacy") == Some(&Value::Bool(true)) {
            Err("Legacy methods may not be used on api_version > 0".to_owned())
        } else {
            let args = data["args"].as_array().cloned().unwrap_or_default();
            self.answer(method, args).await
        };
        let (res, success) = match result {
            Ok(value) => (value, true),
            Err(e) => {
                error!("method {method} failed: {e}");
                (Value::String(e), false)
            }
        };
        Some(json!({"type": 1, "res": res, "success": success, "id": id}).to_string())
    }
}

#[derive(Default)]
struct State {
    uninstalling: std::cell::Cell<bool>,
}

#[cfg(unix)]
async fn serve(plugin: Plugin) -> i32 {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    use tokio::signal::unix::{SignalKind, signal};

    let path = std::env::var("DRL_PLUGIN_SOCKET").unwrap_or_default();
    let _ = std::fs::remove_file(&path);
    let listener = match tokio::net::UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(e) => {
            error!("cannot serve {path:?}: {e}");
            return 1;
        }
    };
    let (Ok(mut term), Ok(mut int)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
    ) else {
        error!("cannot wait for the loader's signals");
        return 1;
    };
    // calls wait in the socket's queue meanwhile; a stop meanwhile ends it before any step ran
    let parent = std::os::unix::process::parent_id();
    let orphaned = async {
        // under Decky Loader the shim is the parent: a shim that is gone never reads this backend's answers
        while std::os::unix::process::parent_id() == parent {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    };
    let waited = tokio::select! {
        instance = single_instance() => Some(instance),
        _ = term.recv() => None,
        _ = int.recv() => None,
        () = orphaned => None,
    };
    let Some(instance) = waited else {
        info!("stopped while waiting for the earlier backend");
        remove_socket(Path::new(&path));
        return 0;
    };
    once(&plugin.migration).await;
    let main = plugin.main.clone();
    tokio::task::spawn_local(async move { once(&main).await });
    let state = Rc::new(State::default());
    let (shim_gone, mut gone) = mpsc::unbounded_channel::<()>();
    let mut first = true;
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let Ok((stream, _)) = accepted else { continue };
                let (plugin, state) = (plugin.clone(), state.clone());
                // under Decky Loader the shim's connection is the first and only one: when it closes, the shim is gone
                let shim_gone = (first && !available()).then(|| shim_gone.clone());
                first = false;
                tokio::task::spawn_local(async move {
                    let (read, mut write) = stream.into_split();
                    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
                    take_events(&tx, false);
                    tokio::task::spawn_local(async move {
                        while let Some(line) = rx.recv().await {
                            if write.write_all(format!("{line}\n").as_bytes()).await.is_err() {
                                break;
                            }
                        }
                    });
                    let mut lines = BufReader::new(read).lines();
                    while let Ok(Some(line)) = lines.next_line().await {
                        if line == r#"{"events": true}"# {
                            take_events(&tx, true);
                            continue;
                        }
                        let (plugin, state, tx) = (plugin.clone(), state.clone(), tx.clone());
                        tokio::task::spawn_local(async move {
                            if let Some(answer) = plugin.message(&line, &state).await {
                                let _ = tx.send(answer);
                            }
                        });
                    }
                    if let Some(gone) = shim_gone {
                        let _ = gone.send(());
                    }
                });
            }
            _ = term.recv() => break,
            _ = int.recv() => break,
            _ = gone.recv() => break,
        }
    }
    // steps the shim started finish after it is gone (Decky kills it 5 s after asking), but not for ever
    let finish = async {
        once(&plugin.unload).await;
        if state.uninstalling.get() {
            once(&plugin.uninstall).await;
        }
    };
    if tokio::time::timeout(FINISH, finish).await.is_err() {
        error!("the unload and uninstall steps did not end within {FINISH:?}");
    }
    remove_socket(Path::new(&path));
    if state.uninstalling.get()
        && let Some((_, lock)) = &instance
    {
        // the plugin is gone, so is its lock (Decky Loader keeps the data folder); removed while still held
        let _ = std::fs::remove_file(lock);
    }
    0
}

/// Removes the socket, and the folder drl-plugin's `main.py` made for it on Decky Loader (`drl-plugin-*`, nobody else
/// removes it); a folder of anything else stays, and so does one not empty.
fn remove_socket(path: &Path) {
    let _ = std::fs::remove_file(path);
    if let Some(folder) = path.parent()
        && folder
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with("drl-plugin-"))
    {
        let _ = std::fs::remove_dir(folder);
    }
}

/// How long the unload and uninstall steps may take after the loader stopped the plugin.
const FINISH: std::time::Duration = std::time::Duration::from_secs(10);

/// The lock that keeps one backend of a plugin at a time: a new one (an update, a reload, after Decky killed the shim)
/// waits until the old one ended its steps. It never goes on without the lock while another backend holds it.
#[cfg(unix)]
fn lock_path() -> io::Result<Option<PathBuf>> {
    use std::os::unix::fs::{DirBuilderExt as _, MetadataExt as _};
    let name: String = std::env::var("DECKY_PLUGIN_NAME")
        .unwrap_or_default()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if name.is_empty() {
        return Ok(None); // not under a loader: the plugin's own tests
    }
    if std::fs::metadata("/proc/self")?.uid() != 0 {
        return Ok(runtime_dir().map(|dir| dir.join(".drl-backend.lock")));
    }
    // a root backend trusts no folder the user can write to, so not the runtime folder
    let dir = Path::new("/run/drl-plugin");
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
        return Err(io::Error::other(format!(
            "{dir:?} is not root's own folder"
        )));
    }
    Ok(Some(dir.join(format!("{name}.lock"))))
}

#[cfg(unix)]
async fn single_instance() -> Option<(std::fs::File, PathBuf)> {
    match lock_path() {
        Ok(path) => {
            let path = path?;
            Some((wait_for_lock(&path).await?, path))
        }
        Err(e) => {
            error!("no lock against a second backend: {e}");
            None
        }
    }
}

#[cfg(unix)]
async fn wait_for_lock(path: &Path) -> Option<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(path);
    let file = match file {
        Ok(file) => file,
        Err(e) => {
            error!("no lock against a second backend, {path:?}: {e}");
            return None;
        }
    };
    let mut tries = 0u32;
    loop {
        match file.try_lock() {
            Ok(()) => {
                if tries > 0 {
                    info!("the earlier backend ended; starting");
                }
                return Some(file);
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                if tries.is_multiple_of(50) {
                    warn!("waiting for the earlier backend of this plugin to end");
                }
                tries += 1;
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            }
            Err(std::fs::TryLockError::Error(e)) => {
                error!("no lock against a second backend, {path:?}: {e}");
                return None;
            }
        }
    }
}

// ---- events for the panel ----

/// Where `emit` sends, and whether a connection asked for the events.
static EVENTS: Mutex<Option<(mpsc::UnboundedSender<String>, bool)>> = Mutex::new(None);

fn take_events(tx: &mpsc::UnboundedSender<String>, asked: bool) {
    let mut events = EVENTS.lock().unwrap_or_else(|e| e.into_inner());
    if asked
        || events
            .as_ref()
            .is_none_or(|(old, taken)| !taken && old.is_closed())
    {
        *events = Some((tx.clone(), asked));
    }
}

/// `decky.emit(event, *args)`: an event for the plugin's panel (`addEventListener` of `@decky/api`). Dropped while no loader
/// is connected.
pub fn emit(event: &str, args: Vec<Value>) {
    let line = json!({"type": 2, "event": event, "args": args}).to_string();
    if let Some((tx, _)) = EVENTS.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        let _ = tx.send(line);
    }
}

// ---- where the plugin runs ----

/// The plugin runs on DeckyReloaded, which gives it the features in [`features`].
pub fn available() -> bool {
    std::env::var_os("DRL_VERSION").is_some()
}

/// DeckyReloaded's version without a leading `v`; `None` on Decky Loader.
pub fn version() -> Option<String> {
    std::env::var("DRL_VERSION").ok()
}

/// DeckyReloaded's features, such as `updates`; a name is only ever added. Empty on Decky Loader.
pub fn features() -> Vec<String> {
    let all = std::env::var("DRL_FEATURES").unwrap_or_default();
    all.split(',')
        .filter(|f| !f.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Ends the backend so the loader starts it again at once; the unload step does not run. A second restart within 10 s
/// counts as a crash.
pub fn restart() -> ! {
    std::process::exit(RESTART_CODE)
}

/// The folder in that variable; `None` when it is not set or empty (not under a loader, as in the plugin's tests).
fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// `DECKY_PLUGIN_SETTINGS_DIR`: the plugin's settings. Each folder function gives `None` outside a loader.
pub fn settings_dir() -> Option<PathBuf> {
    env_dir("DECKY_PLUGIN_SETTINGS_DIR")
}

/// `DECKY_PLUGIN_RUNTIME_DIR`: the plugin's data.
pub fn runtime_dir() -> Option<PathBuf> {
    env_dir("DECKY_PLUGIN_RUNTIME_DIR")
}

/// `DECKY_PLUGIN_LOG_DIR`: where its log is written.
pub fn log_dir() -> Option<PathBuf> {
    env_dir("DECKY_PLUGIN_LOG_DIR")
}

/// `DECKY_PLUGIN_DIR`: its installed files.
pub fn plugin_dir() -> Option<PathBuf> {
    env_dir("DECKY_PLUGIN_DIR")
}

/// `DECKY_USER_HOME`: the home of the device's user, also for a plugin that runs as root.
pub fn user_home() -> Option<PathBuf> {
    env_dir("DECKY_USER_HOME")
}

/// `DECKY_HOME`: `~/homebrew`.
pub fn homebrew_dir() -> Option<PathBuf> {
    env_dir("DECKY_HOME")
}

// ---- settings ----

/// A JSON file of settings in [`settings_dir`], written as Decky's `SettingsManager` writes it, so a plugin moved from
/// Python keeps its users' settings. Unlike it, a write never leaves half a file: it goes to a new file that then
/// takes the old one's place.
#[derive(Debug)]
pub struct Settings {
    path: PathBuf,
    values: Map<String, Value>,
}

impl Settings {
    /// `<settings dir>/<name>.json`; a missing or broken file gives empty settings, as in Decky. Outside a loader (the
    /// plugin's tests) the file is in the current folder.
    pub fn open(name: &str) -> Self {
        Self::open_in(&settings_dir().unwrap_or_default(), name)
    }

    fn open_in(dir: &Path, name: &str) -> Self {
        let path = dir.join(format!("{name}.json"));
        let read = std::fs::read(&path).ok();
        let values = read.and_then(|bytes| serde_json::from_slice(&bytes).ok());
        Self {
            path,
            values: values.unwrap_or_default(),
        }
    }

    /// The value under `key`, if any.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.values.get(key)
    }

    /// Sets the value and writes the whole file.
    ///
    /// # Errors
    ///
    /// The folder or the file cannot be written; the value is set all the same.
    pub fn set(&mut self, key: &str, value: impl Into<Value>) -> io::Result<()> {
        self.values.insert(key.to_owned(), value.into());
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Python's json.dump(indent=4, ensure_ascii=False)
        let mut text = vec![];
        let formatter = serde_json::ser::PrettyFormatter::with_indent(b"    ");
        let mut writer = serde_json::Serializer::with_formatter(&mut text, formatter);
        serde::Serialize::serialize(&self.values, &mut writer).map_err(io::Error::other)?;
        let new = self.path.with_extension("json.new");
        let mut file = std::fs::File::create(&new)?;
        file.write_all(&text)?;
        file.sync_all()?;
        std::fs::rename(&new, &self.path)
    }

    /// All values, in the file's order.
    pub fn values(&self) -> &Map<String, Value> {
        &self.values
    }
}

// ---- the plugin's log, as decky.logger writes it ----

static LOG: OnceLock<Mutex<Option<std::fs::File>>> = OnceLock::new();

fn log_file() -> &'static Mutex<Option<std::fs::File>> {
    LOG.get_or_init(|| {
        // under Decky Loader the shim passes the log decky.py opened for this start: one file, not two
        if let Some(path) = std::env::var_os("DRL_PLUGIN_LOG") {
            return Mutex::new(append(Path::new(&path)).ok());
        }
        let Some(dir) = log_dir().filter(|dir| std::fs::create_dir_all(dir).is_ok()) else {
            return Mutex::new(None);
        };
        // as decky.py: the newest 4 logs stay, this one is the fifth
        let mut logs: Vec<_> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".log"))
            .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
            .collect();
        logs.sort_by_key(|log| std::cmp::Reverse(log.0));
        for (_, old) in logs.into_iter().skip(4) {
            let _ = std::fs::remove_file(old);
        }
        let (y, mo, d, h, mi, s, _) = local_now();
        let name = format!("{y}-{mo:02}-{d:02} {h:02}.{mi:02}.{s:02}.log");
        Mutex::new(append(&dir.join(name)).ok())
    })
}

/// Opens a log to add to; never through a link, as a root backend writes in the user's folder.
fn append(path: &Path) -> io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NOFOLLOW);
    options.open(path)
}

/// Seconds east of UTC, from `date +%z` once.
/// shortcut: no time zone database, so a change of summer time during a run is not seen; enough for log stamps
fn utc_offset() -> i64 {
    static OFFSET: OnceLock<i64> = OnceLock::new();
    *OFFSET.get_or_init(|| {
        let out = std::process::Command::new("date").arg("+%z").output();
        let zone = out
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
            .unwrap_or_default();
        let digits: String = zone.chars().filter(char::is_ascii_digit).collect();
        let part = |range: std::ops::Range<usize>| {
            digits
                .get(range)
                .and_then(|p| p.parse::<i64>().ok())
                .unwrap_or(0)
        };
        let sign = if zone.starts_with('-') { -1 } else { 1 };
        sign * (part(0..2) * 3600 + part(2..4) * 60)
    })
}

/// The local time: year, month, day, hour, minute, second, millisecond.
fn local_now() -> (i64, i64, i64, i64, i64, i64, u32) {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let secs = i64::try_from(now.as_secs()).unwrap_or(0) + utc_offset();
    let (days, rest) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // the civil date from days since 1970-01-01 (Howard Hinnant's algorithm)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (
        year,
        month,
        day,
        rest / 3600,
        rest % 3600 / 60,
        rest % 60,
        now.subsec_millis(),
    )
}

/// The level of a line in the plugin's log, as `decky.logger` names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Level {
    /// `INFO`
    Info,
    /// `WARNING`
    Warning,
    /// `ERROR`
    Error,
}

impl Level {
    /// The name in the log: `INFO`, `WARNING` or `ERROR`.
    pub fn as_str(self) -> &'static str {
        match self {
            Level::Info => "INFO",
            Level::Warning => "WARNING",
            Level::Error => "ERROR",
        }
    }
}

impl std::fmt::Display for Level {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One line of the plugin's log, `[2026-12-13 02:35:12,345][INFO]: text`, also on stderr (the loader's journal). A log
/// or a stderr that cannot be written loses the line, nothing more.
///
/// ```
/// drl_plugin::log(drl_plugin::Level::Warning, "the fan is at 100 %");
/// ```
pub fn log(level: Level, message: &str) {
    let (y, mo, d, h, mi, s, ms) = local_now();
    if let Some(file) = log_file()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_mut()
    {
        let _ = writeln!(
            file,
            "[{y}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02},{ms:03}][{level}]: {message}"
        );
    }
    // eprintln! panics when stderr fails; the tests keep it, as libtest captures only the print macros
    #[cfg(not(test))]
    let _ = writeln!(io::stderr(), "[{level}] {message}");
    #[cfg(test)]
    eprintln!("[{level}] {message}");
}

/// Logs a line at INFO, with `format!` arguments.
#[macro_export]
macro_rules! info { ($($t:tt)*) => { $crate::log($crate::Level::Info, &::std::format!($($t)*)) } }
/// Logs a line at WARNING, with `format!` arguments.
#[macro_export]
macro_rules! warn { ($($t:tt)*) => { $crate::log($crate::Level::Warning, &::std::format!($($t)*)) } }
/// Logs a line at ERROR, with `format!` arguments.
#[macro_export]
macro_rules! error { ($($t:tt)*) => { $crate::log($crate::Level::Error, &::std::format!($($t)*)) } }

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn plugin() -> (Plugin, Rc<Cell<u32>>) {
        let steps = Rc::new(Cell::new(0));
        let (unloads, uninstalls) = (steps.clone(), steps.clone());
        let plugin = Plugin::new()
            .method("add", |args| async move {
                Ok(json!(
                    args[0].as_i64().unwrap_or(0) + args[1].as_i64().unwrap_or(0)
                ))
            })
            .method("fail", |_| async { Err("no".to_owned()) })
            .method("panic", |_| async { panic!("a plugin's mistake") })
            .on_unload(move || async move { unloads.set(unloads.get() + 1) })
            .on_uninstall(move || async move { uninstalls.set(uninstalls.get() + 10) });
        (plugin, steps)
    }

    fn lines(plugin: &Plugin, lines: &[&str]) -> Vec<Option<Value>> {
        let state = State::default();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        tokio::task::LocalSet::new().block_on(&runtime, async {
            let mut out = vec![];
            for line in lines {
                let answer = plugin.message(line, &state).await;
                out.push(answer.map(|a| serde_json::from_str(&a).unwrap()));
            }
            out
        })
    }

    #[test]
    fn answers_as_a_python_backend_does() {
        let (plugin, steps) = plugin();
        let out = lines(
            &plugin,
            &[
                r#"{"id": "7", "method": "add", "args": [2, 3]}"#,
                r#"{"id": 8, "method": "fail", "args": []}"#,
                r#"{"id": 9, "method": "nothing", "args": []}"#,
                r#"{"id": 10, "method": "panic", "args": []}"#,
                r#"{"id": 11, "method": "add", "args": {"a": 1}, "legacy": true}"#,
                r#"{"uninstall": true}"#,
                r#"{"uninstall": false, "confirm": true}"#,
                r#"{"lifecycle": "unload"}"#,
                r#"{"lifecycle": "unload"}"#,
                r#"{"lifecycle": "uninstall", "id": "u"}"#,
                "not json",
            ],
        );
        assert_eq!(
            out[0],
            Some(json!({"type": 1, "res": 5, "success": true, "id": "7"}))
        );
        assert_eq!(
            out[1],
            Some(json!({"type": 1, "res": "no", "success": false, "id": 8}))
        );
        assert_eq!(
            out[2].as_ref().unwrap()["res"],
            "'Plugin' object has no attribute 'nothing'"
        );
        assert_eq!(
            out[3].as_ref().unwrap()["success"],
            false,
            "a panic answers too"
        );
        assert_eq!(
            out[4].as_ref().unwrap()["res"],
            "Legacy methods may not be used on api_version > 0"
        );
        assert_eq!(out[5], None);
        assert_eq!(out[6], Some(json!({})));
        assert_eq!(
            out[9],
            Some(json!({"type": 1, "id": "u", "res": null, "success": true}))
        );
        assert_eq!(out[10], None);
        assert_eq!(steps.get(), 11, "unload once, uninstall once");
    }

    fn block_on<F: Future>(f: F) -> F::Output {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        tokio::task::LocalSet::new().block_on(&runtime, f)
    }

    #[test]
    fn a_stop_waits_for_the_step_the_shim_started() {
        let ran = Rc::new(Cell::new(0));
        let (unloads, uninstalls) = (ran.clone(), ran.clone());
        let plugin = Plugin::new()
            .on_unload(move || async move {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                unloads.set(unloads.get() + 1);
            })
            .on_uninstall(move || async move { uninstalls.set(uninstalls.get() + 10) });
        let state = Rc::new(State::default());
        block_on(async {
            let (p, st) = (plugin.clone(), state.clone());
            // the shim asks for the unload step, then is gone while it runs
            tokio::task::spawn_local(async move {
                p.message(r#"{"lifecycle": "unload", "id": "1"}"#, &st)
                    .await
            });
            tokio::task::yield_now().await;
            once(&plugin.unload).await;
            assert_eq!(ran.get(), 1, "the stop waited for the unload step's end");
            let (p, st) = (plugin.clone(), state.clone());
            tokio::task::spawn_local(async move {
                p.message(r#"{"lifecycle": "uninstall", "id": "2"}"#, &st)
                    .await
            });
            tokio::task::yield_now().await;
            assert!(
                state.uninstalling.get(),
                "an uninstall the shim began counts"
            );
            once(&plugin.uninstall).await;
            once(&plugin.unload).await;
        });
        assert_eq!(ran.get(), 11, "each step once");
    }

    #[test]
    fn the_uninstall_step_waits_for_the_unload_step() {
        let order = Rc::new(RefCell::new(vec![]));
        let (unloads, uninstalls) = (order.clone(), order.clone());
        let plugin = Plugin::new()
            .on_unload(move || async move {
                tokio::time::sleep(std::time::Duration::from_millis(200)).await;
                unloads.borrow_mut().push("unload");
            })
            .on_uninstall(move || async move { uninstalls.borrow_mut().push("uninstall") });
        let state = Rc::new(State::default());
        block_on(async {
            let (p, st) = (plugin.clone(), state.clone());
            tokio::task::spawn_local(async move {
                p.message(r#"{"lifecycle": "unload", "id": "1"}"#, &st)
                    .await
            });
            tokio::task::yield_now().await;
            // the shim gave up waiting for the unload step and asks for the uninstall step
            plugin
                .message(r#"{"lifecycle": "uninstall", "id": "2"}"#, &state)
                .await;
        });
        assert_eq!(*order.borrow(), ["unload", "uninstall"]);
    }

    #[test]
    fn the_socket_goes_and_so_does_the_folder_main_py_made_for_it() {
        let base = std::env::temp_dir().join(format!("drl-socket-test-{}", std::process::id()));
        let shim = base.join("drl-plugin-abc");
        let core = base.join("sockets");
        let full = base.join("drl-plugin-full");
        for folder in [&shim, &core, &full] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("backend.sock"), "").unwrap();
        }
        std::fs::write(full.join("other"), "").unwrap();
        remove_socket(&shim.join("backend.sock"));
        remove_socket(&core.join("backend.sock"));
        remove_socket(&full.join("backend.sock"));
        assert!(!shim.exists(), "main.py's folder is removed");
        assert!(
            core.exists() && !core.join("backend.sock").exists(),
            "the loader's folder stays"
        );
        assert!(full.join("other").exists(), "a folder not empty stays");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_second_backend_waits_for_the_first() {
        let dir = std::env::temp_dir().join(format!("drl-plugin-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("p.lock");
        block_on(async {
            let first = wait_for_lock(&path)
                .await
                .expect("the first takes the lock");
            let path2 = path.clone();
            let second = tokio::task::spawn_local(async move { wait_for_lock(&path2).await });
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            assert!(
                !second.is_finished(),
                "never goes on while the first holds it"
            );
            drop(first);
            let second = tokio::time::timeout(std::time::Duration::from_secs(2), second).await;
            assert!(
                second.unwrap().unwrap().is_some(),
                "goes on once the first ended"
            );
        });
        std::os::unix::fs::symlink(dir.join("elsewhere"), dir.join("link.lock")).unwrap();
        assert!(
            block_on(wait_for_lock(&dir.join("link.lock"))).is_none(),
            "not through a link"
        );
        std::os::unix::fs::symlink(dir.join("elsewhere.log"), dir.join("link.log")).unwrap();
        assert!(
            append(&dir.join("link.log")).is_err(),
            "a log not through a link"
        );
        assert!(!dir.join("elsewhere.log").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn calls_a_method_without_a_loader() {
        let (plugin, _) = plugin();
        assert_eq!(plugin.call("add", vec![json!(1), json!(2)]), Ok(json!(3)));
        assert!(plugin.call("nothing", vec![]).is_err());
    }

    #[test]
    fn settings_are_written_as_settingsmanager_writes_them() {
        let dir = std::env::temp_dir().join(format!("drl-plugin-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut settings = Settings::open_in(&dir, "s");
        assert_eq!(settings.get("a"), None);
        settings.set("zeta", "ł").unwrap();
        settings.set("a", json!({"b": [1, 2]})).unwrap();
        let text = std::fs::read_to_string(dir.join("s.json")).unwrap();
        // what Python's json.dump(indent=4, ensure_ascii=False) writes, keys in the order they came
        assert_eq!(
            text,
            "{\n    \"zeta\": \"ł\",\n    \"a\": {\n        \"b\": [\n            1,\n            2\n        ]\n    }\n}"
        );
        assert_eq!(Settings::open_in(&dir, "s").get("zeta"), Some(&json!("ł")));
        std::fs::write(dir.join("broken.json"), "{").unwrap();
        assert!(Settings::open_in(&dir, "broken").values().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
