// SPDX-License-Identifier: BSD-3-Clause
//! The guarantees of dk::update, ported from shared/tests/test_dk_update.py, with GitHub answered by the test.

use std::io::Write as _;

use sha2::Digest;
use zip::write::SimpleFileOptions;

use super::*;
use crate::TempDir;

const REPO: &str = "Rayekkk/DeckyLS";
const API: &str = "https://api.github.com/repos/Rayekkk/DeckyLS/releases/latest";
const ARCH: &str = std::env::consts::ARCH;

fn block_on<F: std::future::Future>(f: F) -> F::Output {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    tokio::task::LocalSet::new().block_on(&runtime, f)
}

fn elf(machine: u16) -> Vec<u8> {
    let mut data = b"\x7fELF\x02\x01\x01".to_vec();
    data.resize(18, 0);
    data.extend_from_slice(&machine.to_le_bytes());
    data.resize(64, 0);
    data
}

fn machine() -> u16 {
    ELF_MACHINES.iter().find(|m| m.0 == ARCH).unwrap().1
}

/// The files of a good DeckyLS 1.2.0 ZIP: (name, content).
fn files(version: &str) -> Vec<(String, Vec<u8>)> {
    let plugin = json!({"name": "DeckyLS", "version": version, "flags": [],
        "decky_reloaded": {"backend": {ARCH: format!("bin/backend-{ARCH}")}, "protocol": 1}});
    vec![
        ("DeckyLS/".into(), vec![]),
        ("DeckyLS/main.py".into(), b"# shim".to_vec()),
        (
            "DeckyLS/plugin.json".into(),
            plugin.to_string().into_bytes(),
        ),
        (
            "DeckyLS/package.json".into(),
            json!({"name": "deckyls", "version": version})
                .to_string()
                .into_bytes(),
        ),
        ("DeckyLS/dist/".into(), vec![]),
        ("DeckyLS/dist/index.js".into(), b"export{}".to_vec()),
        (format!("DeckyLS/bin/backend-{ARCH}"), elf(machine())),
    ]
}

fn zip_of(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(vec![]));
    for (name, data) in files {
        if name.ends_with('/') {
            writer
                .add_directory(name.as_str(), SimpleFileOptions::default())
                .unwrap();
        } else {
            writer
                .start_file(name.as_str(), SimpleFileOptions::default())
                .unwrap();
            writer.write_all(data).unwrap();
        }
    }
    writer.finish().unwrap().into_inner()
}

fn release(version: &str, zip: &[u8]) -> Value {
    let tag = format!("v{version}");
    let name = format!("DeckyLS-{version}.zip");
    json!({
        "tag_name": tag, "draft": false, "prerelease": false, "body": "## Fixed\n- a thing",
        "html_url": format!("https://github.com/{REPO}/releases/tag/{tag}"),
        "assets": [{"name": name, "state": "uploaded", "size": zip.len(),
            "digest": format!("sha256:{}", fs::hex(&sha2::Sha256::digest(zip))),
            "browser_download_url": format!("https://github.com/{REPO}/releases/download/{tag}/{name}"),
            "uploader": {"login": "github-actions[bot]"}}],
    })
}

fn github(release: &Value, zip: &[u8]) {
    let url = release["assets"][0]["browser_download_url"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    FAKE.with(|f| {
        let mut fake = f.borrow_mut();
        fake.0.clear();
        fake.1.clear();
        fake.0
            .insert(API.into(), Ok(release.to_string().into_bytes()));
        fake.0.insert(url, Ok(zip.to_vec()));
    });
}

fn requests() -> Vec<(String, Vec<String>, Redirects, Duration)> {
    FAKE.with(|f| f.borrow().1.clone())
}

fn updates(home: &Path) -> Updates {
    let mut config = Config::new(REPO, "DeckyLS", "DeckyLS", "1.1.0", home);
    config.package_name = Some("deckyls".into());
    Updates::new(config).log_to(|_, _| {})
}

fn refused(updates: &Updates, files: &[(String, Vec<u8>)]) -> String {
    updates
        .validate(&zip_of(files), "1.2.0")
        .unwrap_err()
        .message()
        .to_owned()
}

#[test]
fn a_stable_release_with_a_verified_zip_can_be_downloaded() {
    let home = TempDir::new();
    let zip = zip_of(&files("1.2.0"));
    github(&release("1.2.0", &zip), &zip);
    let updates = updates(&home.0);
    let view = block_on(updates.check(false));
    assert_eq!(view["update_available"], true);
    assert_eq!(view["download_available"], true);
    assert_eq!(view["latest_version"], "1.2.0");
    assert_eq!(view["asset_name"], "DeckyLS-1.2.0.zip");
    assert_eq!(view["notes"], "## Fixed\n- a thing");
    assert_eq!(view["plugin"], "DeckyLS");
    let keys: Vec<&str> = view
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let python = [
        "ok",
        "current_version",
        "latest_version",
        "update_available",
        "download_available",
        "notes",
        "asset_name",
        "size",
        "url",
        "sha256",
        "plugin",
        "checked_at",
    ];
    assert_eq!(keys, python, "the keys of dk_update's answer, in its order");
    let answer = block_on(updates.download("1.2.0"));
    assert_eq!(answer["ok"], true, "{answer}");
    let path = home.join("Downloads").join("DeckyLS-1.2.0.zip");
    assert_eq!(answer["path"], path.to_string_lossy().as_ref());
    assert_eq!(std::fs::read(&path).unwrap(), zip);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!((mode(&path), mode(&home.join("Downloads"))), (0o644, 0o700));
    }
}

#[test]
fn only_published_stable_x_y_z_releases() {
    let home = TempDir::new();
    let zip = zip_of(&files("1.2.0"));
    for (field, value, error) in [
        (
            "draft",
            json!(true),
            "Only published stable releases can be downloaded.",
        ),
        (
            "prerelease",
            json!(true),
            "Only published stable releases can be downloaded.",
        ),
        (
            "tag_name",
            json!("v1.2"),
            "The version must be a stable X.Y.Z number.",
        ),
        (
            "tag_name",
            json!("1.02.0"),
            "The version must be a stable X.Y.Z number.",
        ),
        ("tag_name", json!(12), "GitHub returned no release tag."),
        (
            "html_url",
            json!("https://github.com/someone/else/releases/tag/v1.2.0"),
            "The release does not belong to this plugin's repository.",
        ),
    ] {
        let mut data = release("1.2.0", &zip);
        data[field] = value;
        github(&data, &zip);
        let view = block_on(updates(&home.0).check(false));
        assert_eq!(
            (view["ok"].clone(), view["error"].clone()),
            (json!(false), json!(error)),
            "{field}"
        );
    }
    assert_eq!(version_tuple("123456.0.1").unwrap(), (123456, 0, 1));
    assert!(version_tuple("1234567.0.0").is_err());
}

#[test]
fn a_newer_release_brings_its_notes_cut_at_a_whole_line() {
    let home = TempDir::new();
    let zip = zip_of(&files("1.2.0"));
    let mut data = release("1.2.0", &zip);
    let line = "x".repeat(99);
    data["body"] = json!(format!("\r\n{}", vec![line.as_str(); 30].join("\r\n")));
    github(&data, &zip);
    let notes = block_on(updates(&home.0).check(false))["notes"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        notes,
        vec![line.as_str(); 20].join("\n"),
        "20 lines of 100 characters fit in 2000"
    );
}

#[test]
fn release_and_asset_must_be_this_repositorys() {
    let home = TempDir::new();
    let zip = zip_of(&files("1.2.0"));
    let message = "The release ZIP has no trusted size, address or SHA-256 yet.";
    for (field, value) in [
        (
            "browser_download_url",
            json!("https://evil.com/DeckyLS-1.2.0.zip"),
        ),
        ("state", json!("starter")),
        ("size", json!(0)),
        ("size", json!(33 << 20)),
        ("size", json!("12")),
        ("digest", json!("sha1:abc")),
    ] {
        let mut data = release("1.2.0", &zip);
        data["assets"][0][field] = value;
        github(&data, &zip);
        let view = block_on(updates(&home.0).check(false));
        assert_eq!(
            (view["download_available"].clone(), view["message"].clone()),
            (json!(false), json!(message)),
            "{field}"
        );
    }
    let mut data = release("1.2.0", &zip);
    data["assets"][0]["name"] = json!("other.zip");
    github(&data, &zip);
    let view = block_on(updates(&home.0).check(false));
    assert_eq!(
        view["message"],
        "The release has no single DeckyLS-1.2.0.zip yet."
    );
}

#[test]
fn with_an_uploader_only_its_asset_is_offered() {
    let home = TempDir::new();
    let zip = zip_of(&files("1.2.0"));
    let mut data = release("1.2.0", &zip);
    data["assets"][0]["uploader"] = json!({"login": "Rayekkk"});
    github(&data, &zip);
    let mut config = Config::new(REPO, "DeckyLS", "DeckyLS", "1.1.0", &home.0);
    config.uploader = Some("github-actions[bot]".into());
    let view = block_on(Updates::new(config).log_to(|_, _| {}).check(false));
    assert_eq!(
        view["message"],
        "The release ZIP was not uploaded by the release workflow."
    );
}

#[test]
fn network_answers_become_messages() {
    let home = TempDir::new();
    for (status, expected) in [
        (
            Some(403),
            "GitHub's request limit was reached. Try again later.",
        ),
        (
            Some(429),
            "GitHub's request limit was reached. Try again later.",
        ),
        (
            Some(500),
            "GitHub could not check releases (HTTP 500). Try again later.",
        ),
        (
            None,
            "Could not connect securely to GitHub. Check the connection and try again.",
        ),
    ] {
        FAKE.with(|f| {
            let error = net::NetError {
                status,
                ..net::NetError::of("NetError", "x")
            };
            f.borrow_mut().0.insert(API.into(), Err(error));
        });
        assert_eq!(block_on(updates(&home.0).check(false))["error"], expected);
    }
    FAKE.with(|f| f.borrow_mut().0.clear()); // 404: no release yet
    let view = block_on(updates(&home.0).check(false));
    assert_eq!(
        view,
        json!({"ok": true, "current_version": "1.1.0", "update_available": false,
        "download_available": false, "no_release": true,
        "message": "No release has been published yet (or the repository is private).",
        "checked_at": view["checked_at"]})
    );
}

#[test]
fn metadata_without_redirects_and_the_zip_only_from_github_hosts() {
    let home = TempDir::new();
    let zip = zip_of(&files("1.2.0"));
    github(&release("1.2.0", &zip), &zip);
    block_on(updates(&home.0).download("1.2.0"));
    let made = requests();
    assert_eq!(
        made[0],
        (
            API.into(),
            vec!["api.github.com".to_owned()],
            Redirects::Never,
            Duration::from_secs(20)
        )
    );
    let redirects = Redirects::To(vec![
        "objects.githubusercontent.com".into(),
        "release-assets.githubusercontent.com".into(),
    ]);
    assert_eq!(
        (made[1].1.len(), made[1].2.clone(), made[1].3),
        (3, redirects, Duration::from_secs(120))
    );
}

#[test]
fn a_good_zip_passes_and_unsafe_entries_are_refused() {
    let home = TempDir::new();
    let updates = updates(&home.0);
    assert_eq!(updates.validate(&zip_of(&files("1.2.0")), "1.2.0"), Ok(()));
    let unsafe_entry = "The release ZIP contains an unsafe or unsupported entry.";
    for name in [
        "DeckyLS/../x",
        "Other/x",
        "DeckyLS/a\\b",
        "DeckyLS/a:b",
        "loose.txt",
        "DeckyLS//x",
        "DeckyLS/\u{1}",
    ] {
        let mut all = files("1.2.0");
        all.push((name.into(), b"x".to_vec()));
        assert_eq!(refused(&updates, &all), unsafe_entry, "{name}");
    }
    let mut all = files("1.2.0");
    all.push(("DeckyLS/MAIN.PY".into(), b"x".to_vec()));
    assert_eq!(
        refused(&updates, &all),
        unsafe_entry,
        "a duplicate ignoring case"
    );
    let mut all = files("1.2.0");
    all.push(("DeckyLS/main.py/x".into(), b"x".to_vec()));
    assert_eq!(
        refused(&updates, &all),
        "The release ZIP contains a file and a folder of the same name."
    );
    assert!(
        updates
            .validate(b"not a zip", "1.2.0")
            .unwrap_err()
            .message()
            .contains("is not a complete DeckyLS package")
    );
    let link = {
        let mut writer = zip::ZipWriter::new(Cursor::new(vec![]));
        writer
            .add_symlink("DeckyLS/link", "/etc/passwd", SimpleFileOptions::default())
            .unwrap();
        writer.finish().unwrap().into_inner()
    };
    assert_eq!(
        updates.validate(&link, "1.2.0").unwrap_err().message(),
        unsafe_entry
    );
}

#[test]
fn limits_are_kept() {
    let home = TempDir::new();
    let mut config = Config::new(REPO, "DeckyLS", "DeckyLS", "1.1.0", &home.0);
    config.max_members = 3;
    let few = Updates::new(config.clone());
    assert_eq!(
        refused(&few, &files("1.2.0")),
        "The release ZIP is empty or has too many entries."
    );
    config.max_members = 1024;
    config.max_expanded = 100;
    let small = Updates::new(config);
    assert_eq!(
        refused(&small, &files("1.2.0")),
        "The release ZIP expands beyond the size limit."
    );
}

#[test]
fn required_files_and_manifests() {
    let home = TempDir::new();
    let updates = updates(&home.0);
    let without = |name: &str| {
        files("1.2.0")
            .into_iter()
            .filter(|(n, _)| !n.ends_with(name))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        refused(&updates, &without("index.js")),
        "The release ZIP is missing a required plugin file: dist/index.js."
    );
    let backend = format!("backend-{ARCH}");
    let message = format!("The release ZIP is missing a required plugin file: bin/{backend}.");
    assert_eq!(
        refused(&updates, &without(&backend)),
        message,
        "a backend in Rust needs its binary"
    );
    assert_eq!(
        updates
            .validate(&zip_of(&files("1.3.0")), "1.2.0")
            .unwrap_err()
            .message(),
        "The release ZIP's version does not match the release."
    );
    let mut renamed = files("1.2.0");
    renamed[2].1 =
        json!({"name": "Other", "version": "1.2.0", "decky_reloaded": {"backend": {ARCH: "x"}}})
            .to_string()
            .into_bytes();
    assert_eq!(
        refused(&updates, &renamed),
        "The release ZIP contains a different plugin or entry point."
    );
    let mut package = files("1.2.0");
    package[3].1 = json!({"name": "other", "version": "1.2.0"})
        .to_string()
        .into_bytes();
    assert_eq!(
        refused(&updates, &package),
        "The release ZIP contains a different package."
    );
}

#[test]
fn every_backend_is_a_program_for_its_processor() {
    let home = TempDir::new();
    let updates = updates(&home.0);
    let wrong = "The release ZIP has a backend that is not a program for its processor.";
    let mut script = files("1.2.0");
    script[6].1 = b"#!/bin/sh\necho hi\n".to_vec();
    assert_eq!(refused(&updates, &script), wrong);
    let mut other = files("1.2.0");
    other[6].1 = elf(if ARCH == "x86_64" { 183 } else { 62 });
    assert_eq!(refused(&updates, &other), wrong, "another processor's ELF");
    let mut none = files("1.2.0");
    none[2].1 = json!({"name": "DeckyLS", "version": "1.2.0", "flags": []})
        .to_string()
        .into_bytes();
    assert_eq!(
        refused(&updates, &none),
        "The release ZIP has no backend for this device's processor."
    );
    let mut missing_other = files("1.2.0");
    let both = json!({"name": "DeckyLS", "version": "1.2.0",
        "decky_reloaded": {"backend": {ARCH: format!("bin/backend-{ARCH}"), "riscv64": "bin/backend-riscv64"}}});
    missing_other[2].1 = both.to_string().into_bytes();
    assert_eq!(
        refused(&updates, &missing_other),
        wrong,
        "every listed backend"
    );
}

#[test]
fn a_release_asking_for_other_flags_is_refused() {
    let home = TempDir::new();
    let mut config = Config::new(REPO, "DeckyLS", "DeckyLS", "1.1.0", &home.0);
    config.flags = Some(vec![]);
    let updates = Updates::new(config);
    let mut root = files("1.2.0");
    let plugin = json!({"name": "DeckyLS", "version": "1.2.0", "flags": ["root"],
        "decky_reloaded": {"backend": {ARCH: format!("bin/backend-{ARCH}")}}});
    root[2].1 = plugin.to_string().into_bytes();
    assert_eq!(
        refused(&updates, &root),
        "The release ZIP contains a different plugin or entry point."
    );
}

#[test]
fn the_xdg_download_folder_inside_home_only() {
    let home = "/home/deck";
    assert_eq!(
        download_parts("XDG_DOWNLOAD_DIR=\"$HOME/Pobrane\"\n", home),
        Some(vec!["Pobrane".into()])
    );
    assert_eq!(
        download_parts("  XDG_DOWNLOAD_DIR=\"/home/deck/a/b\"  ", home),
        Some(vec!["a".into(), "b".into()])
    );
    for outside in [
        "XDG_DOWNLOAD_DIR=\"/tmp\"",
        "XDG_DOWNLOAD_DIR=\"$HOME/../x\"",
        "XDG_DOWNLOAD_DIR=\"$HOME/$X\"",
    ] {
        assert_eq!(download_parts(outside, home), None, "{outside}");
    }
    let dir = TempDir::new();
    std::fs::create_dir_all(dir.join(".config")).unwrap();
    std::fs::write(
        dir.join(".config").join("user-dirs.dirs"),
        "XDG_DOWNLOAD_DIR=\"$HOME/Pobrane\"\n",
    )
    .unwrap();
    assert_eq!(downloads_dir(&dir.0), dir.join("Pobrane"));
}

#[test]
fn nothing_is_kept_when_the_zip_is_bad_or_the_hash_differs() {
    let home = TempDir::new();
    let bad = zip_of(&files("1.3.0")); // the wrong version inside
    github(&release("1.2.0", &bad), &bad);
    let answer = block_on(updates(&home.0).download("1.2.0"));
    assert_eq!(
        answer,
        json!({"ok": false, "error": "The release ZIP's version does not match the release."})
    );
    let good = zip_of(&files("1.2.0"));
    github(&release("1.2.0", &good), &bad);
    let answer = block_on(updates(&home.0).download("1.2.0"));
    let error =
        "The release ZIP could not be downloaded (not the expected file (SHA-256 differs)).";
    assert_eq!(answer["error"], error);
    assert!(!home.join("Downloads").join("DeckyLS-1.2.0.zip").exists());
}

#[test]
fn a_verified_file_is_reused_and_another_one_replaced() {
    let home = TempDir::new();
    let zip = zip_of(&files("1.2.0"));
    github(&release("1.2.0", &zip), &zip);
    let events = Rc::new(std::cell::RefCell::new(vec![]));
    let heard = events.clone();
    let updates = updates(&home.0)
        .on_event(move |name, fields| heard.borrow_mut().push((name.to_owned(), fields)));
    let path = home.join("Downloads").join("DeckyLS-1.2.0.zip");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"someone else's").unwrap();
    assert_eq!(block_on(updates.download("1.2.0"))["ok"], true);
    assert_eq!(std::fs::read(&path).unwrap(), zip);
    assert_eq!(block_on(updates.download("1.2.0"))["ok"], true);
    let outcomes: Vec<Value> = events
        .borrow()
        .iter()
        .filter(|e| e.0 == "download")
        .map(|e| e.1["outcome"].clone())
        .collect();
    assert_eq!(outcomes, [json!("saved"), json!("reused")]);
    let fields: Vec<String> = events.borrow()[0].1.keys().cloned().collect();
    assert_eq!(
        fields,
        ["duration_ms", "outcome", "latest"],
        "no path or error text"
    );
}

#[test]
fn check_is_cached_and_download_refuses_a_release_that_changed() {
    let home = TempDir::new();
    let zip = zip_of(&files("1.2.0"));
    github(&release("1.2.0", &zip), &zip);
    let updates = updates(&home.0);
    block_on(updates.check(false));
    block_on(updates.check(false));
    assert_eq!(requests().len(), 1, "the second check came from the cache");
    let answer = block_on(updates.download("1.1.5"));
    assert_eq!(
        answer["error"],
        "The latest release changed. Check for updates again."
    );
}

#[test]
fn after_close_nothing_new_is_saved() {
    let home = TempDir::new();
    let zip = zip_of(&files("1.2.0"));
    github(&release("1.2.0", &zip), &zip);
    let updates = updates(&home.0);
    updates.close();
    let answer = block_on(updates.download("1.2.0"));
    assert_eq!(answer, json!({"ok": false, "error": CANCELLED}));
    assert!(!home.join("Downloads").join("DeckyLS-1.2.0.zip").exists());
}

#[test]
fn a_disk_error_is_a_message_without_the_path() {
    let home = TempDir::new();
    let zip = zip_of(&files("1.2.0"));
    github(&release("1.2.0", &zip), &zip);
    std::fs::write(home.join("Downloads"), b"a file where the folder goes").unwrap();
    let answer = block_on(updates(&home.0).download("1.2.0"));
    let error = answer["error"].as_str().unwrap();
    assert!(
        error.starts_with("The release ZIP could not be saved to Downloads ("),
        "{error}"
    );
    assert!(!error.contains(&*home.0.to_string_lossy()));
}

#[cfg(unix)]
mod root {
    use std::os::unix::fs::{MetadataExt, symlink};

    use super::*;

    fn user() -> u32 {
        std::env::var("UNPRIVILEGED_UID")
            .ok()
            .and_then(|u| u.parse().ok())
            .unwrap_or(1000)
    }

    fn chown(path: &Path, uid: u32) {
        nix::unistd::chown(
            path,
            Some(nix::unistd::Uid::from_raw(uid)),
            Some(nix::unistd::Gid::from_raw(uid)),
        )
        .unwrap();
    }

    /// Needs root: `--ignored owners` as root (shared/build/check-rust.sh).
    #[test]
    #[ignore]
    fn owners_as_root_the_way_to_downloads_never_follows_a_link_and_the_zip_is_the_users() {
        let home = TempDir::new();
        let zip = zip_of(&files("1.2.0"));
        chown(&home.0, user());
        github(&release("1.2.0", &zip), &zip);
        let answer = block_on(updates(&home.0).download("1.2.0"));
        assert_eq!(answer["ok"], true, "{answer}");
        let path = home.join("Downloads").join("DeckyLS-1.2.0.zip");
        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(
            (
                meta.uid(),
                std::fs::metadata(home.join("Downloads")).unwrap().uid()
            ),
            (user(), user())
        );
        // a linked Downloads folder is never followed
        let elsewhere = TempDir::new();
        std::fs::remove_dir_all(home.join("Downloads")).unwrap();
        symlink(&elsewhere.0, home.join("Downloads")).unwrap();
        let answer = block_on(updates(&home.0).download("1.2.0"));
        assert_eq!(answer["ok"], false, "{answer}");
        assert!(std::fs::read_dir(&elsewhere.0).unwrap().next().is_none());
        // home must not be root's
        let roots = TempDir::new();
        let answer = block_on(updates(&roots.0).download("1.2.0"));
        assert_eq!(
            answer["error"],
            "The user's home folder could not be verified."
        );
    }
}
