// SPDX-License-Identifier: BSD-3-Clause
// Shared from DeckyKit (shared/rust/dk): change it there, then `kit sync`.

//! The plugin's own update (`dk_update.py`): GitHub's latest release, checked, and its ZIP saved to the user's
//! Downloads folder. Nothing is installed or run here: the panel hands the saved ZIP to Decky's installer.
//!
//! Guarantees (those of dk_update, the same texts and answers), plus what a backend in Rust needs:
//! - Only a published stable release tagged `X.Y.Z` or `vX.Y.Z` (parts of at most 6 digits) whose page is this
//!   repository's, with exactly one asset `<folder>-<version>.zip` at this repository's download address, uploaded,
//!   0 < size <= `max_download` (32 MiB), with a sha256 digest; with `uploader` only an asset that account uploaded.
//! - Metadata from api.github.com only, without redirects (1 MiB, 20 s); the ZIP from github.com, redirected only
//!   to GitHub's asset hosts, exactly the size and SHA-256 GitHub states (120 s). `close()` cancels both.
//! - The ZIP is checked before it is kept: at most `max_members` entries; safe names, all inside one folder named
//!   `folder`; files and folders only; no duplicates or file/folder clashes ignoring case; no encryption, only
//!   stored or deflated; every entry read to its end (CRC) and exactly its size, `max_expanded` (128 MiB) in all; the
//!   `required` files present and not empty; plugin.json's name, entry points, version (and `flags`), package.json's
//!   version (and name).
//! - New for a backend in Rust: the required files include `bin/backend-<this processor>`, and every backend the
//!   ZIP's plugin.json names (`decky_reloaded.backend`) is an ELF program for its processor (`e_machine`).
//! - Saved to the user's XDG download folder with dk::fs (atomic, 0644); as root walked from home without following
//!   links, every folder the home owner's, a missing one made 0700 for them, the file theirs. A verified file of the
//!   same name is reused without downloading.
//! - `check()` answers from a cache (60 s, 20 s after an error, 2 s for a click); `download()` checks again and refuses
//!   a release other than the one the user saw; one download at a time; after `close()` nothing new is saved, and
//!   `close()` waits only for a rename in progress.
//! - `on_event(name, fields)` hears "check" and "download" with no path or error text.
//!
//! Deliberately not here: installing (Decky does it), pre-releases, hosts other than GitHub, rendering notes.

use std::cell::Cell;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

use crate::net::{self, Cancel, Redirects};
use crate::{Error, fs};

/// Where release metadata comes from.
pub const API_HOSTS: &[&str] = &["api.github.com"];
/// Where a release ZIP may come from.
pub const ASSET_HOSTS: &[&str] = &[
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
/// Where the release URL may redirect to: GitHub's asset storage, never elsewhere.
pub const REDIRECT_HOSTS: &[&str] = &[
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
];
const MAX_METADATA: usize = 1 << 20;
/// A release body, cut at a line: the panel shows a dozen lines of it.
pub const NOTES_MAX: usize = 2000;
const METADATA_SECONDS: Duration = Duration::from_secs(20);
const DOWNLOAD_SECONDS: Duration = Duration::from_secs(120);
/// The check's cache: after a good answer, after an error, after a click.
pub const CACHE: (Duration, Duration, Duration) = (
    Duration::from_secs(60),
    Duration::from_secs(20),
    Duration::from_secs(2),
);
/// What every plugin ZIP holds (dk_update.REQUIRED); [`Updates::new`] adds `bin/backend-<cpu>`.
pub const REQUIRED: &[&str] = &["main.py", "plugin.json", "package.json", "dist/index.js"];
/// The answer when the plugin stops during an update.
pub const CANCELLED: &str = "The update was cancelled because the plugin is stopping.";
const UPDATE_ERROR: &str = "UpdateError";

fn refusal(message: impl Into<String>) -> Error {
    Error::new(UPDATE_ERROR, message).into_refusal()
}

/// (major, minor, patch) of a stable `X.Y.Z`, parts of at most 6 digits without leading zeros.
pub fn version_tuple(value: &str) -> Result<(u32, u32, u32), Error> {
    let bad = || refusal("The version must be a stable X.Y.Z number.");
    let parts: Vec<&str> = value.split('.').collect();
    let part = |p: &str| -> Option<u32> {
        let ok = !p.is_empty()
            && p.len() <= 6
            && p.bytes().all(|b| b.is_ascii_digit())
            && (p == "0" || !p.starts_with('0'));
        ok.then(|| p.parse().ok()).flatten()
    };
    match parts.as_slice() {
        [a, b, c] => Ok((
            part(a).ok_or_else(bad)?,
            part(b).ok_or_else(bad)?,
            part(c).ok_or_else(bad)?,
        )),
        _ => Err(bad()),
    }
}

/// Python's `str.splitlines()`.
fn splitlines(text: &str) -> Vec<&str> {
    let mut lines = vec![];
    let mut start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        if matches!(
            c,
            '\n' | '\r'
                | '\u{b}'
                | '\u{c}'
                | '\u{1c}'
                | '\u{1d}'
                | '\u{1e}'
                | '\u{85}'
                | '\u{2028}'
                | '\u{2029}'
        ) {
            lines.push(&text[start..i]);
            let mut end = i + c.len_utf8();
            if c == '\r' && chars.peek().map(|p| p.1) == Some('\n') {
                chars.next();
                end += 1;
            }
            start = end;
        }
    }
    if start < text.len() {
        lines.push(&text[start..]);
    }
    lines
}

/// XDG_DOWNLOAD_DIR from user-dirs.dirs as folder names below home, or `None`.
fn download_parts(text: &str, home: &str) -> Option<Vec<String>> {
    for line in splitlines(text) {
        let Some(path) = line
            .trim()
            .strip_prefix("XDG_DOWNLOAD_DIR=\"")
            .and_then(|rest| rest.strip_suffix('"'))
            .filter(|p| !p.contains(['"', '\r', '\n']))
        else {
            continue;
        };
        let home = home.trim_end_matches('/');
        let rel = match (
            path.strip_prefix("$HOME/"),
            path.strip_prefix(&format!("{home}/")),
        ) {
            (Some(rel), _) | (None, Some(rel)) => rel,
            _ => return None, // outside home: never written to
        };
        let parts: Vec<String> = rel.split('/').map(str::to_owned).collect();
        if rel.contains(['$', '`', '\\', '\0'])
            || parts.iter().any(|p| p.is_empty() || p == "." || p == "..")
        {
            return None;
        }
        return Some(parts);
    }
    None
}

/// The user's download folder: XDG_DOWNLOAD_DIR inside home, else ~/Downloads.
pub fn downloads_dir(home: &Path) -> PathBuf {
    let config = home.join(".config").join("user-dirs.dirs");
    let text = fs::read_bytes(&config, 8192, None)
        .ok()
        .and_then(|d| String::from_utf8(d).ok())
        .unwrap_or_default();
    let parts =
        download_parts(&text, &home.to_string_lossy()).unwrap_or_else(|| vec!["Downloads".into()]);
    parts
        .iter()
        .fold(home.to_owned(), |path, part| path.join(part))
}

/// What the updater knows of the plugin (`dk_update.Updates(...)`'s arguments).
#[derive(Clone)]
pub struct Config {
    /// "owner/name".
    pub repo: String,
    /// The folder inside the ZIP, and its name: `<folder>-<version>.zip`.
    pub folder: String,
    /// plugin.json's name.
    pub plugin_name: String,
    /// The installed version.
    pub current: String,
    /// The user's home folder.
    pub home: PathBuf,
    /// package.json's name, when checked.
    pub package_name: Option<String>,
    /// Files the ZIP must hold, below `folder`.
    pub required: Vec<String>,
    /// The largest ZIP.
    pub max_download: usize,
    /// The most its entries may expand to.
    pub max_expanded: u64,
    /// The most entries.
    pub max_members: usize,
    /// plugin.json's flags must be exactly these (e.g. none: never root).
    pub flags: Option<Vec<String>>,
    /// Only an asset this account uploaded (e.g. "github-actions[bot]").
    pub uploader: Option<String>,
    /// As root: the user home must belong to.
    pub uid: Option<u32>,
}

impl Config {
    /// The defaults of dk_update, with `bin/backend-<this processor>` required.
    pub fn new(repo: &str, folder: &str, plugin_name: &str, current: &str, home: &Path) -> Self {
        let mut required: Vec<String> = REQUIRED.iter().map(|s| (*s).to_owned()).collect();
        required.push(format!("bin/backend-{}", std::env::consts::ARCH));
        Self {
            repo: repo.into(),
            folder: folder.into(),
            plugin_name: plugin_name.into(),
            current: current.into(),
            home: home.into(),
            package_name: None,
            required,
            max_download: 32 << 20,
            max_expanded: 128 << 20,
            max_members: 1024,
            flags: None,
            uploader: None,
            uid: None,
        }
    }
}

/// Hears "check" and "download" with their fields (see the module's guarantees).
pub type OnEvent = Rc<dyn Fn(&str, Map<String, Value>)>;

#[derive(Clone, Debug)]
struct Release {
    version: String,
    name: String,
    url: String,
    size: usize,
    sha256: String,
}

#[derive(Default)]
struct Cache {
    view: Option<Map<String, Value>>,
    at: Option<Instant>,
    release: Option<Release>,
}

/// The updater of one plugin.
pub struct Updates {
    config: Arc<Config>,
    cache: tokio::sync::Mutex<Cache>,
    downloading: Cell<bool>,
    closed: Arc<AtomicBool>,
    cancel: Cancel,
    publishing: Arc<Mutex<()>>,
    on_event: Option<OnEvent>,
    log: crate::rpc::Log,
}

impl Updates {
    /// An updater for `config`; it logs to drl-plugin's log.
    pub fn new(config: Config) -> Self {
        Self {
            config: Arc::new(config),
            cache: Default::default(),
            downloading: Cell::new(false),
            closed: Arc::default(),
            cancel: Cancel::new(),
            publishing: Arc::default(),
            on_event: None,
            log: Rc::new(drl_plugin::log),
        }
    }

    /// Diagnostics of each check and download.
    pub fn on_event(mut self, on_event: impl Fn(&str, Map<String, Value>) + 'static) -> Self {
        self.on_event = Some(Rc::new(on_event));
        self
    }

    /// Log elsewhere (the plugin's tests).
    pub fn log_to(mut self, log: impl Fn(drl_plugin::Level, &str) + 'static) -> Self {
        self.log = Rc::new(log);
        self
    }

    /// Stop: running requests are cancelled and nothing is saved afterwards. Waits only for a rename in progress.
    pub fn close(&self) {
        let _publishing = self.publishing.lock().unwrap_or_else(|e| e.into_inner());
        self.closed.store(true, Ordering::SeqCst);
        self.cancel.cancel();
    }

    fn log(&self, text: &str, warning: bool) {
        (self.log)(
            if warning {
                drl_plugin::Level::Warning
            } else {
                drl_plugin::Level::Info
            },
            &format!("plugin update: {text}"),
        );
    }

    fn event(&self, name: &str, started: Instant, fields: Value) {
        if let Some(on_event) = &self.on_event {
            let ms = (started.elapsed().as_secs_f64() * 10000.0).round() / 10.0;
            let mut all = Map::new();
            all.insert("duration_ms".into(), json!(ms));
            all.extend(fields.as_object().cloned().unwrap_or_default());
            on_event(name, all); // diagnostics never change an update's answer
        }
    }

    fn alive(&self) -> Result<(), Error> {
        alive(&self.closed)
    }

    // ---- the release ----

    fn parse(&self, data: &Value) -> Result<(Map<String, Value>, Option<Release>), Error> {
        let c = &self.config;
        let tag = data
            .get("tag_name")
            .and_then(Value::as_str)
            .ok_or_else(|| refusal("GitHub returned no release tag."))?;
        let version = tag.strip_prefix('v').unwrap_or(tag);
        let available = version_tuple(version)? > version_tuple(&c.current)?;
        if data.get("draft") != Some(&json!(false)) || data.get("prerelease") != Some(&json!(false))
        {
            return Err(refusal("Only published stable releases can be downloaded."));
        }
        let base = format!("https://github.com/{}/releases", c.repo);
        if data.get("html_url") != Some(&json!(format!("{base}/tag/{tag}"))) {
            return Err(refusal(
                "The release does not belong to this plugin's repository.",
            ));
        }
        let mut view = Map::new();
        view.insert("ok".into(), json!(true));
        view.insert("current_version".into(), json!(c.current));
        view.insert("latest_version".into(), json!(version));
        view.insert("update_available".into(), json!(available));
        view.insert("download_available".into(), json!(false));
        if let Some(body) = data
            .get("body")
            .and_then(Value::as_str)
            .filter(|b| available && !b.trim().is_empty())
        {
            let (mut lines, mut size) = (vec![], 0);
            for line in splitlines(body.trim()) {
                size += line.chars().count() + 1;
                if size > NOTES_MAX + 1 {
                    break;
                }
                lines.push(line);
            }
            if !lines.is_empty() {
                view.insert("notes".into(), json!(lines.join("\n")));
            }
        }
        let name = format!("{}-{version}.zip", c.folder);
        let assets = data.get("assets").and_then(Value::as_array);
        let assets = assets.ok_or_else(|| refusal("GitHub returned unreadable release assets."))?;
        let matching: Vec<&Value> = assets
            .iter()
            .filter(|a| a.get("name") == Some(&json!(name)))
            .collect();
        let message = |view: &mut Map<String, Value>, text: String| {
            if available {
                view.insert("message".into(), json!(text));
            }
        };
        let [asset] = matching.as_slice() else {
            message(&mut view, format!("The release has no single {name} yet."));
            return Ok((view, None));
        };
        let url = format!("{base}/download/{tag}/{name}");
        let size = asset
            .get("size")
            .filter(|s| s.is_u64() || s.is_i64())
            .and_then(Value::as_i64);
        let digest = asset
            .get("digest")
            .and_then(Value::as_str)
            .and_then(|d| d.strip_prefix("sha256:"));
        let digest = digest.filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()));
        let trusted = asset.get("browser_download_url") == Some(&json!(url))
            && asset.get("state") == Some(&json!("uploaded"))
            && size.is_some_and(|s| 0 < s && s as u64 <= c.max_download as u64)
            && digest.is_some();
        let (Some(size), Some(digest), true) = (size, digest, trusted) else {
            message(
                &mut view,
                "The release ZIP has no trusted size, address or SHA-256 yet.".into(),
            );
            return Ok((view, None));
        };
        let uploader = asset.get("uploader").and_then(|u| u.get("login"));
        if let Some(expected) = &c.uploader
            && uploader != Some(&json!(expected))
        {
            message(
                &mut view,
                "The release ZIP was not uploaded by the release workflow.".into(),
            );
            return Ok((view, None));
        }
        let sha256 = digest.to_ascii_lowercase();
        view.insert("asset_name".into(), json!(name));
        view.insert("size".into(), json!(size));
        view.insert("download_available".into(), json!(available));
        view.insert("url".into(), json!(url));
        view.insert("sha256".into(), json!(sha256));
        view.insert("plugin".into(), json!(c.plugin_name)); // for Decky's badge
        let release = Release {
            version: version.into(),
            name,
            url,
            size: size as usize,
            sha256,
        };
        Ok((view, Some(release)))
    }

    async fn fetch_release(&self) -> Result<Option<Value>, Error> {
        let url = format!(
            "https://api.github.com/repos/{}/releases/latest",
            self.config.repo
        );
        let headers = vec![
            ("Accept".into(), "application/vnd.github+json".into()),
            ("X-GitHub-Api-Version".into(), "2022-11-28".into()),
        ];
        let options = net::Options {
            redirects: Redirects::Never,
            headers,
            deadline: METADATA_SECONDS,
            cancel: Some(self.cancel.clone()),
            limit: MAX_METADATA,
            ..net::Options::hosts(API_HOSTS)
        };
        let raw = match fetch(&url, None, &options).await {
            Ok(raw) => raw,
            Err(e) if e.status == Some(404) => return Ok(None),
            Err(e) => {
                self.alive()?;
                return Err(refusal(match e.status {
                    Some(403 | 429) => {
                        "GitHub's request limit was reached. Try again later.".to_owned()
                    }
                    Some(status) => {
                        format!("GitHub could not check releases (HTTP {status}). Try again later.")
                    }
                    None => {
                        "Could not connect securely to GitHub. Check the connection and try again."
                            .to_owned()
                    }
                }));
            }
        };
        let data = crate::json::parse(&raw, Some(&crate::json::require_object));
        data.map(Some)
            .map_err(|_| refusal("GitHub returned unreadable release data."))
    }

    async fn check_locked(&self, cache: &mut Cache, click: bool) -> Map<String, Value> {
        let good = cache
            .view
            .as_ref()
            .is_some_and(|v| v.get("ok") == Some(&json!(true)));
        let ttl = if click {
            CACHE.2
        } else if good {
            CACHE.0
        } else {
            CACHE.1
        };
        if let (Some(view), Some(at)) = (&cache.view, cache.at)
            && at.elapsed() < ttl
            && !self.closed.load(Ordering::SeqCst)
        {
            return view.clone();
        }
        cache.release = None;
        let started = Instant::now();
        let c = &self.config;
        let result = async {
            self.alive()?;
            version_tuple(&c.current)?;
            match self.fetch_release().await? {
                None => {
                    let mut view = Map::new();
                    view.insert("ok".into(), json!(true));
                    view.insert("current_version".into(), json!(c.current));
                    view.insert("update_available".into(), json!(false));
                    view.insert("download_available".into(), json!(false));
                    view.insert("no_release".into(), json!(true));
                    let text = "No release has been published yet (or the repository is private).";
                    view.insert("message".into(), json!(text));
                    Ok((view, None))
                }
                Some(data) => self.parse(&data),
            }
        };
        let mut view = match result.await {
            Ok((view, release)) => {
                cache.release = release;
                let latest = view.get("latest_version").cloned().unwrap_or(Value::Null);
                let shown = latest.as_str().unwrap_or("none").to_owned();
                self.log(&format!("latest {shown}, installed {}", c.current), false);
                let outcome = if view.contains_key("no_release") {
                    "no_release"
                } else {
                    "ok"
                };
                self.event(
                    "check",
                    started,
                    json!({"outcome": outcome, "latest": latest}),
                );
                view
            }
            Err(e) => {
                self.log(e.message(), true);
                self.event("check", started, json!({"outcome": "failed"}));
                let mut view = Map::new();
                view.insert("ok".into(), json!(false));
                view.insert("current_version".into(), json!(c.current));
                view.insert("update_available".into(), json!(false));
                view.insert("download_available".into(), json!(false));
                view.insert("error".into(), json!(e.message()));
                view
            }
        };
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64();
        view.insert("checked_at".into(), json!(now));
        cache.view = Some(view.clone());
        cache.at = Some(Instant::now());
        view
    }

    /// The latest release as the panel shows it (cached; `click`: the user pressed Check).
    pub async fn check(&self, click: bool) -> Value {
        let mut cache = self.cache.lock().await;
        Value::Object(self.check_locked(&mut cache, click).await)
    }

    // ---- the ZIP ----

    /// An `UpdateError` unless `data` is this plugin's ZIP at `version`, safe to unpack.
    pub fn validate(&self, data: &[u8], version: &str) -> Result<(), Error> {
        validate(&self.config, &self.closed, data, version)
    }

    /// Save the release the user saw (`expected_version`) to Downloads, checked again first.
    pub async fn download(&self, expected_version: &str) -> Value {
        if self.downloading.replace(true) {
            return json!({"ok": false, "error": "A download is already running."});
        }
        let started = Instant::now();
        let stage = Rc::new(Cell::new("release_check"));
        let reused = Rc::new(Cell::new(false));
        let result = self.download_steps(expected_version, &stage, &reused).await;
        self.downloading.set(false);
        match result {
            Ok((path, release)) => {
                self.log(
                    &format!(
                        "{} saved to Downloads ({} bytes)",
                        release.version, release.size
                    ),
                    false,
                );
                let outcome = if reused.get() { "reused" } else { "saved" };
                self.event(
                    "download",
                    started,
                    json!({"outcome": outcome, "version": release.version}),
                );
                json!({"ok": true, "path": path.to_string_lossy(), "version": release.version, "sha256": release.sha256,
                       "plugin": self.config.plugin_name})
            }
            Err(e) => {
                self.log(e.message(), true);
                self.event(
                    "download",
                    started,
                    json!({"outcome": "failed", "stage": stage.get()}),
                );
                json!({"ok": false, "error": e.message()})
            }
        }
    }

    async fn download_steps(
        &self,
        expected: &str,
        stage: &Rc<Cell<&'static str>>,
        reused: &Rc<Cell<bool>>,
    ) -> Result<(PathBuf, Release), Error> {
        version_tuple(expected)?;
        let (view, release) = {
            let mut cache = self.cache.lock().await;
            let view = self.check_locked(&mut cache, true).await;
            (view, cache.release.clone())
        };
        if view.get("ok") != Some(&json!(true)) {
            return Err(refusal(
                view.get("error")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            ));
        }
        if view.get("latest_version") != Some(&json!(expected)) {
            return Err(refusal(
                "The latest release changed. Check for updates again.",
            ));
        }
        let Some(release) =
            release.filter(|_| view.get("download_available") == Some(&json!(true)))
        else {
            let message = view.get("message").and_then(Value::as_str);
            return Err(refusal(
                message.unwrap_or("There is no newer verified release to download."),
            ));
        };
        stage.set("destination");
        let place = self.place(&release).await;
        let place = place.map_err(saving)?;
        if place.verified {
            reused.set(true);
            return Ok((place.path, release));
        }
        stage.set("network");
        let options = net::Options {
            redirects: Redirects::To(REDIRECT_HOSTS.iter().map(|h| (*h).to_owned()).collect()),
            deadline: DOWNLOAD_SECONDS,
            cancel: Some(self.cancel.clone()),
            limit: release.size,
            ..net::Options::hosts(ASSET_HOSTS)
        };
        let data = match fetch(&release.url, Some(&release.sha256), &options).await {
            Ok(data) => data,
            Err(e) => {
                self.alive()?;
                return Err(refusal(format!(
                    "The release ZIP could not be downloaded ({e})."
                )));
            }
        };
        stage.set("verification");
        let (config, closed, version) = (
            self.config.clone(),
            self.closed.clone(),
            release.version.clone(),
        );
        let data =
            blocking(move || validate(&config, &closed, &data, &version).map(|()| data)).await?;
        stage.set("destination");
        let (closed, publishing) = (self.closed.clone(), self.publishing.clone());
        let (name, path) = (release.name.clone(), place.path.clone());
        let saved = blocking(move || place.save(&name, &data, &closed, &publishing)).await;
        saved.map_err(saving)?;
        Ok((path, release))
    }

    /// Where the ZIP goes, and whether the verified release is already there.
    async fn place(&self, release: &Release) -> Result<Place, Error> {
        let (config, closed, release) = (self.config.clone(), self.closed.clone(), release.clone());
        blocking(move || Place::find(&config, &closed, &release)).await
    }
}

/// A request the updater made: (url, hosts, redirects, deadline).
#[cfg(test)]
type Made = (String, Vec<String>, Redirects, Duration);
#[cfg(test)]
type Answers = std::collections::HashMap<String, Result<Vec<u8>, net::NetError>>;

#[cfg(test)]
thread_local! {
    /// Tests answer requests themselves: url -> answer, and every request made.
    static FAKE: std::cell::RefCell<(Answers, Vec<Made>)> = Default::default();
}

async fn fetch(
    url: &str,
    sha256: Option<&str>,
    options: &net::Options<'_>,
) -> Result<Vec<u8>, net::NetError> {
    #[cfg(test)]
    {
        let hosts = options
            .hosts
            .unwrap_or_default()
            .iter()
            .map(|h| (*h).to_owned())
            .collect();
        let answer = FAKE.with(|f| {
            let mut fake = f.borrow_mut();
            fake.1.push((
                url.to_owned(),
                hosts,
                options.redirects.clone(),
                options.deadline,
            ));
            fake.0.get(url).cloned()
        });
        let data = answer.unwrap_or_else(|| {
            Err(net::NetError {
                status: Some(404),
                ..net::NetError::of("NetError", "HTTP 404")
            })
        })?;
        if let Some(sha) = sha256 {
            use sha2::Digest;
            if fs::hex(&sha2::Sha256::digest(&data)) != sha {
                return Err(net::NetError::of(
                    "Mismatch",
                    "not the expected file (SHA-256 differs)",
                ));
            }
        }
        Ok(data)
    }
    #[cfg(not(test))]
    net::get(url, sha256, options).await
}

/// `The release ZIP could not be saved to Downloads (<strerror or the class>).` for an OSError; others as they are.
fn saving(e: Error) -> Error {
    if !e.is_os() {
        return e;
    }
    let why = match e.errno() {
        Some(n) => crate::strerror(n),
        None => e.name().to_owned(),
    };
    refusal(format!(
        "The release ZIP could not be saved to Downloads ({why})."
    ))
}

fn alive(closed: &AtomicBool) -> Result<(), Error> {
    match closed.load(Ordering::SeqCst) {
        true => Err(refusal(CANCELLED)),
        false => Ok(()),
    }
}

/// File work off the event loop's thread (a slow card must not stall the plugin's other calls).
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, Error> + Send + 'static,
) -> Result<T, Error> {
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|e| Err(Error::new("PanicException", e.to_string())))
}

/// The download folder, found and vetted, and whether the release is already saved there.
struct Place {
    path: PathBuf,
    verified: bool,
    #[cfg(unix)]
    root: Option<(std::os::fd::OwnedFd, (u32, u32))>,
}

impl Place {
    fn find(config: &Config, closed: &AtomicBool, release: &Release) -> Result<Place, Error> {
        #[cfg(unix)]
        if fs::is_root() {
            let (fd, parts, owner) = root::open_downloads(config, closed)?;
            let existing = root::existing(&fd, &release.name, release.size)?;
            let folder = parts
                .iter()
                .fold(config.home.clone(), |path, part| path.join(part));
            let verified = saved(config, closed, existing, release)?;
            return Ok(Place {
                path: folder.join(&release.name),
                verified,
                root: Some((fd, owner)),
            });
        }
        let path = downloads_dir(&config.home).join(&release.name);
        let existing = match fs::read_bytes(&path, release.size + 1, Some(false)) {
            Ok(data) => Some(data),
            Err(e) if e.errno() == Some(2) => None,
            Err(_) => None, // unreadable, too long: never the verified release
        };
        let verified = saved(config, closed, existing, release)?;
        Ok(Place {
            path,
            verified,
            #[cfg(unix)]
            root: None,
        })
    }

    fn save(
        self,
        name: &str,
        data: &[u8],
        closed: &Arc<AtomicBool>,
        publishing: &Arc<Mutex<()>>,
    ) -> Result<(), Error> {
        // the rename that publishes the ZIP, never after close()
        let commit = |rename: &mut dyn FnMut() -> Result<(), Error>| {
            let _publishing = publishing.lock().unwrap_or_else(|e| e.into_inner());
            alive(closed)?;
            rename()
        };
        #[cfg(unix)]
        if let Some((fd, owner)) = &self.root {
            use std::os::fd::AsFd;
            let options = fs::WriteOptions {
                mode: Some(0o644),
                owner: Some(*owner),
                commit: Some(&commit),
                ..Default::default()
            };
            fs::write_atomic_in(fd.as_fd(), name, fs::Content::Bytes(data), &options)?;
            return Ok(());
        }
        let _ = name;
        let options = fs::WriteOptions {
            mode: Some(0o644),
            folder_mode: Some(0o700),
            commit: Some(&commit),
            ..Default::default()
        };
        fs::write_atomic(&self.path, fs::Content::Bytes(data), &options)?;
        Ok(())
    }
}

/// Whether `existing` (`None`: no file) is this verified release already.
fn saved(
    config: &Config,
    closed: &AtomicBool,
    existing: Option<Vec<u8>>,
    release: &Release,
) -> Result<bool, Error> {
    use sha2::Digest;
    let Some(data) = existing else {
        return Ok(false);
    };
    if data.len() != release.size || fs::hex(&sha2::Sha256::digest(&data)) != release.sha256 {
        return Ok(false);
    }
    validate(config, closed, &data, &release.version)?;
    Ok(true)
}

#[cfg(unix)]
mod root {
    use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

    use nix::fcntl::OFlag;
    use nix::sys::stat::Mode;

    use super::*;

    /// The download folder: its descriptor, its parts below home, and home's (uid, gid).
    type Opened = (OwnedFd, Vec<String>, (u32, u32));

    const DIR: OFlag = OFlag::O_RDONLY
        .union(OFlag::O_DIRECTORY)
        .union(OFlag::O_NOFOLLOW)
        .union(OFlag::O_CLOEXEC);

    fn os(e: nix::Error) -> Error {
        Error::os(Some(e as i32), "")
    }

    fn open_home(config: &Config) -> Result<(OwnedFd, u32, u32), Error> {
        // links above home are the system's (/home -> /var/home)
        let home = std::fs::canonicalize(&config.home)?;
        let fd = nix::fcntl::open(&home, DIR, Mode::empty()).map_err(os)?;
        let owner = nix::sys::stat::fstat(&fd).map_err(os)?;
        if owner.st_uid == 0 || config.uid.is_some_and(|uid| uid != owner.st_uid) {
            return Err(refusal("The user's home folder could not be verified."));
        }
        Ok((fd, owner.st_uid, owner.st_gid))
    }

    /// (fd, parts, owner) of the download folder, walked from home without following links; every folder the home
    /// owner's, a missing one made 0700 for them.
    pub(super) fn open_downloads(config: &Config, closed: &AtomicBool) -> Result<Opened, Error> {
        let (home, uid, gid) = open_home(config)?;
        let text = user_dirs(home.as_fd(), uid);
        let parts = download_parts(&text, &config.home.to_string_lossy())
            .unwrap_or_else(|| vec!["Downloads".into()]);
        let refs: Vec<&str> = parts.iter().map(String::as_str).collect();
        let create = |_: &str| (0o700, uid, gid);
        let owned = |fd: BorrowedFd| -> Result<(), Error> {
            if nix::sys::stat::fstat(fd).map_err(os)?.st_uid != uid {
                return Err(refusal("The Downloads folder does not belong to the user."));
            }
            alive(closed)
        };
        let fd = fs::open_directory(&refs, Some(home), Some(&create), Some(&owned))?;
        Ok((fd, parts, (uid, gid)))
    }

    /// user-dirs.dirs read through home's descriptor, never through a link, and only when the user owns both.
    fn user_dirs(home: BorrowedFd, uid: u32) -> String {
        let read = || -> Option<String> {
            let config = nix::fcntl::openat(home, ".config", DIR, Mode::empty()).ok()?;
            if nix::sys::stat::fstat(&config).ok()?.st_uid != uid {
                return None;
            }
            let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC;
            let file = nix::fcntl::openat(&config, "user-dirs.dirs", flags, Mode::empty()).ok()?;
            let info = nix::sys::stat::fstat(&file).ok()?;
            let regular = info.st_mode & nix::sys::stat::SFlag::S_IFMT.bits()
                == nix::sys::stat::SFlag::S_IFREG.bits();
            if !regular || info.st_uid != uid {
                return None;
            }
            let mut data = vec![];
            std::fs::File::from(file)
                .take(8193)
                .read_to_end(&mut data)
                .ok()?;
            (data.len() <= 8192)
                .then(|| String::from_utf8(data).ok())
                .flatten()
        };
        read().unwrap_or_default()
    }

    /// The bytes of the file `name` in the folder (at most size + 1), `None` when there is none or it is not a file.
    pub(super) fn existing(
        folder: &OwnedFd,
        name: &str,
        size: usize,
    ) -> Result<Option<Vec<u8>>, Error> {
        let flags = OFlag::O_RDONLY | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC;
        let file = match nix::fcntl::openat(folder, name, flags, Mode::empty()) {
            Ok(file) => file,
            Err(nix::Error::ENOENT) => return Ok(None),
            Err(_) => return Ok(None), // a link or worse: never the verified release; the write replaces it
        };
        let info = nix::sys::stat::fstat(&file).map_err(os)?;
        if info.st_mode & nix::sys::stat::SFlag::S_IFMT.bits()
            != nix::sys::stat::SFlag::S_IFREG.bits()
        {
            return Ok(None);
        }
        let mut data = vec![];
        std::fs::File::from(file)
            .take(size as u64 + 1)
            .read_to_end(&mut data)?;
        Ok(Some(data))
    }
}

const ELF_MACHINES: &[(&str, u16)] = &[("x86_64", 62), ("aarch64", 183)];

fn validate(config: &Config, closed: &AtomicBool, data: &[u8], version: &str) -> Result<(), Error> {
    let incomplete = || {
        refusal(format!(
            "The release ZIP is not a complete {} package.",
            config.plugin_name
        ))
    };
    let mut archive = zip::ZipArchive::new(Cursor::new(data)).map_err(|_| incomplete())?;
    let unsafe_entry = || refusal("The release ZIP contains an unsafe or unsupported entry.");
    let count = archive.len();
    if count == 0 || count > config.max_members {
        return Err(refusal("The release ZIP is empty or has too many entries."));
    }
    let (mut seen, mut files, mut sizes, mut total) = (vec![], vec![], vec![], 0u64);
    for i in 0..count {
        let entry = archive.by_index_raw(i).map_err(|_| incomplete())?;
        let name = entry.name().map_err(|_| unsafe_entry())?.into_owned();
        let is_dir = name.ends_with('/');
        let mode = entry.external_attributes() >> 16;
        let kind = mode & 0o170000;
        let parts: Vec<&str> = name.trim_end_matches('/').split('/').collect();
        let folded = name.to_lowercase().trim_end_matches('/').to_owned(); // shortcut: lower case, not Python's casefold
        let bad = name.is_empty()
            || name.chars().count() > 1024
            || name.contains(['\\', ':'])
            || name.chars().any(|c| (c as u32) < 32 || c as u32 == 127)
            || parts
                .iter()
                .any(|p| p.is_empty() || *p == "." || *p == "..")
            || parts[0] != config.folder
            || (parts.len() == 1 && !is_dir)
            || seen.contains(&folded)
            || entry.encrypted()
            || (kind != 0 && kind != 0o100000 && kind != 0o040000)
            || !matches!(
                entry.compression(),
                zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
            );
        if bad {
            return Err(unsafe_entry());
        }
        seen.push(folded.clone());
        if !is_dir {
            files.push(folded);
        }
        sizes.push((name, entry.size(), is_dir));
        total += entry.size();
        if total > config.max_expanded {
            return Err(refusal("The release ZIP expands beyond the size limit."));
        }
    }
    for name in &seen {
        let parts: Vec<&str> = name.split('/').collect();
        if (1..parts.len()).any(|i| files.contains(&parts[..i].join("/"))) {
            return Err(refusal(
                "The release ZIP contains a file and a folder of the same name.",
            ));
        }
    }
    let mut contents = std::collections::HashMap::new();
    for (i, (name, size, _)) in sizes.iter().enumerate() {
        // every byte read once: the CRC and the real size, nothing written anywhere
        let mut entry = archive.by_index(i).map_err(|_| incomplete())?;
        let mut kept = vec![];
        let mut buf = vec![0u8; 1 << 16];
        let mut read = 0u64;
        loop {
            alive(closed)?;
            let n = entry.read(&mut buf).map_err(|_| incomplete())?;
            if n == 0 {
                break;
            }
            read += n as u64;
            if read > *size {
                break;
            }
            if kept.len() < 65537 {
                kept.extend_from_slice(&buf[..n]);
            }
        }
        if read != *size {
            return Err(refusal("The release ZIP has an entry of the wrong size."));
        }
        contents.insert(name.clone(), kept);
    }
    let find = |rel: &str| {
        sizes
            .iter()
            .find(|(n, _, _)| *n == format!("{}/{rel}", config.folder))
    };
    for required in &config.required {
        if !matches!(find(required), Some((_, size, false)) if *size > 0) {
            return Err(refusal(format!(
                "The release ZIP is missing a required plugin file: {required}."
            )));
        }
    }
    for manifest in ["plugin.json", "package.json"] {
        let (name, size, _) = find(manifest).ok_or_else(incomplete)?;
        if *size > 65536 {
            return Err(refusal("The release manifest is too large."));
        }
        let value = crate::json::parse(&contents[name], Some(&crate::json::require_object))
            .map_err(|_| incomplete())?;
        if value.get("version") != Some(&json!(version)) {
            return Err(refusal(
                "The release ZIP's version does not match the release.",
            ));
        }
        let field =
            |key: &str, default: &str| value.get(key).cloned().unwrap_or_else(|| json!(default));
        if manifest == "plugin.json" {
            let flags_differ = config.flags.as_ref().is_some_and(|flags| {
                value.get("flags").cloned().unwrap_or(json!([])) != json!(flags)
            });
            if value.get("name") != Some(&json!(config.plugin_name))
                || field("main", "main.py") != json!("main.py")
                || field("bin", "dist/index.js") != json!("dist/index.js")
                || flags_differ
            {
                return Err(refusal(
                    "The release ZIP contains a different plugin or entry point.",
                ));
            }
            check_backends(&value, &|rel| {
                find(rel).map(|(name, _, _)| contents[name].as_slice())
            })?;
        }
        if manifest == "package.json"
            && let Some(package) = &config.package_name
            && value.get("name") != Some(&json!(package))
        {
            return Err(refusal("The release ZIP contains a different package."));
        }
    }
    Ok(())
}

/// Every backend plugin.json names is an ELF program for its processor, and this processor has one.
fn check_backends<'a>(
    manifest: &Value,
    file: &dyn Fn(&str) -> Option<&'a [u8]>,
) -> Result<(), Error> {
    let wrong =
        || refusal("The release ZIP has a backend that is not a program for its processor.");
    let backends = manifest
        .pointer("/decky_reloaded/backend")
        .and_then(Value::as_object);
    let Some(backends) = backends else {
        return Err(refusal(
            "The release ZIP has no backend for this device's processor.",
        ));
    };
    if !backends.contains_key(std::env::consts::ARCH) {
        return Err(refusal(
            "The release ZIP has no backend for this device's processor.",
        ));
    }
    for (cpu, path) in backends {
        let machine = ELF_MACHINES
            .iter()
            .find(|(name, _)| name == cpu)
            .map(|m| m.1)
            .ok_or_else(wrong)?;
        let data = path.as_str().and_then(file).ok_or_else(wrong)?;
        if data.len() < 20
            || &data[..4] != b"\x7fELF"
            || u16::from_le_bytes([data[18], data[19]]) != machine
        {
            return Err(wrong());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
