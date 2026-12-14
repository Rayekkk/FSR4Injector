// SPDX-License-Identifier: BSD-3-Clause
//! The guarantees of dk::fs, ported from shared/tests/test_dk_fs.py (same names where a test is the same).

use std::cell::Cell;

use serde_json::json;

use super::*;
use crate::TempDir;

fn read(path: &Path) -> Vec<u8> {
    std::fs::read(path).unwrap()
}

fn write(path: &Path, data: &[u8]) {
    std::fs::write(path, data).unwrap();
}

fn names(dir: &TempDir) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(&dir.0)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn plain() -> WriteOptions<'static> {
    WriteOptions::default()
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::symlink_metadata(path)
        .unwrap()
        .permissions()
        .mode()
        & 0o7777
}

#[test]
fn write_is_atomic_and_leaves_no_temp_file() {
    let dir = TempDir::new();
    let path = dir.join("a.bin");
    assert!(write_atomic(&path, Content::Bytes(b"one"), &plain()).unwrap());
    assert!(write_atomic(&path, Content::Bytes(b"two"), &plain()).unwrap());
    assert_eq!(read(&path), b"two");
    assert_eq!(names(&dir), ["a.bin"]);
}

#[test]
fn a_reader_is_copied_whole_and_a_writer_cancels_by_failing() {
    let dir = TempDir::new();
    let path = dir.join("a.bin");
    let big = vec![7u8; CHUNK * 2 + 5];
    write_atomic(&path, Content::Reader(&mut big.as_slice()), &plain()).unwrap();
    assert_eq!(read(&path), big);
    let mut fill = |f: &mut File| f.write_all(b"built").map_err(Error::from);
    write_atomic(&path, Content::Writer(&mut fill), &plain()).unwrap();
    assert_eq!(read(&path), b"built");
    let mut cancel = |f: &mut File| {
        f.write_all(b"half").unwrap();
        Err(Error::new("ValueError", "cancelled"))
    };
    let e = write_atomic(&path, Content::Writer(&mut cancel), &plain()).unwrap_err();
    assert_eq!(e.message(), "cancelled");
    assert_eq!(read(&path), b"built", "the old file stays");
    assert_eq!(names(&dir), ["a.bin"], "the temp file is gone");
}

#[test]
fn never_writes_over_anything_but_a_regular_file() {
    let dir = TempDir::new();
    let path = dir.join("settings.json");
    std::fs::create_dir(&path).unwrap();
    let e = write_atomic(&path, Content::Bytes(b"x"), &plain()).unwrap_err();
    assert_eq!(
        (e.name(), e.message()),
        (UNSAFE_PATH, "settings.json is not a regular file")
    );
    let e = write_json(&path, &json!({}), &Json::default()).unwrap_err();
    assert!(
        !e.message().contains(&*dir.0.to_string_lossy()),
        "names the file, never the folders above it"
    );
}

#[test]
fn json_stores_create_a_private_folder_and_write_pythons_bytes() {
    let dir = TempDir::new();
    let path = dir.join("sub").join("settings.json");
    write_json(
        &path,
        &json!({"name": "Ärger", "list": [1, 2.5, true, null], "f": 1e-05}),
        &Json::default(),
    )
    .unwrap();
    // json.dumps(value, ensure_ascii=False, allow_nan=False, indent=1) + "\n", as dk_fs writes it
    let expected = "{\n \"name\": \"Ärger\",\n \"list\": [\n  1,\n  2.5,\n  true,\n  null\n ],\n \"f\": 1e-05\n}\n";
    assert_eq!(String::from_utf8(read(&path)).unwrap(), expected);
    assert_eq!(read(&with_suffix(&path, LAST_GOOD)), expected.as_bytes());
    #[cfg(unix)]
    {
        assert_eq!(mode(&dir.join("sub")), 0o700);
        assert_eq!(
            (mode(&path), mode(&with_suffix(&path, LAST_GOOD))),
            (0o600, 0o600)
        );
    }
}

#[test]
fn a_store_of_another_format_is_written_in_it() {
    let dir = TempDir::new();
    let path = dir.join("safe_settings.json");
    let legion = Format {
        indent: 4,
        mode: 0o644,
        folder_mode: Some(0o755),
    };
    write_json(
        &path,
        &json!({"a": {"b": 1}}),
        &Json {
            format: legion,
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        read(&path),
        b"{\n    \"a\": {\n        \"b\": 1\n    }\n}\n"
    );
    #[cfg(unix)]
    assert_eq!(mode(&path), 0o644);
}

#[test]
fn reads_regular_files_only_and_at_most_limit_bytes() {
    let dir = TempDir::new();
    let path = dir.join("f");
    write(&path, b"12345");
    assert_eq!(read_bytes(&path, 5, None).unwrap(), b"12345");
    let e = read_bytes(&path, 4, None).unwrap_err();
    assert_eq!(
        (e.name(), e.message()),
        (json::DAMAGED, "f is larger than 4 bytes")
    );
    let e = read_bytes(&dir.join("missing"), 4, None).unwrap_err();
    assert_eq!(
        (e.name(), e.shown().as_str()),
        ("FileNotFoundError", "No such file or directory")
    );
}

#[test]
fn missing_or_empty_file_reads_as_default() {
    let dir = TempDir::new();
    let path = dir.join("settings.json");
    let loaded = load_json(&path, json!({"d": 1}), &Json::default()).unwrap();
    assert_eq!(
        loaded,
        Loaded {
            value: json!({"d": 1}),
            status: Status::Missing,
            detail: "".into(),
            kept: "".into()
        }
    );
    write(&path, b"");
    assert_eq!(
        load_json(&path, json!({}), &Json::default())
            .unwrap()
            .status,
        Status::Missing
    );
}

#[test]
fn the_last_good_copy_is_what_was_just_written() {
    let dir = TempDir::new();
    let path = dir.join("settings.json");
    write_json(&path, &json!({"v": 1}), &Json::default()).unwrap();
    write_json(&path, &json!({"v": 2}), &Json::default()).unwrap();
    write(&path, b"{\"v\": 3");
    let loaded = load_json(&path, Value::Null, &Json::default()).unwrap();
    assert_eq!(
        (loaded.value, loaded.status),
        (json!({"v": 2}), Status::Recovered)
    );
}

#[test]
fn an_inherited_file_gets_its_good_copy_on_the_first_read() {
    let dir = TempDir::new();
    let path = dir.join("settings.json");
    write(&path, b"{\"v\": 7}");
    assert_eq!(
        read_json(&path, Value::Null, &Json::default()).unwrap(),
        json!({"v": 7})
    );
    assert_eq!(read(&with_suffix(&path, LAST_GOOD)), b"{\"v\": 7}");
}

#[test]
fn a_damaged_file_is_kept_aside_and_the_good_copy_put_back_in_one_step() {
    let dir = TempDir::new();
    let path = dir.join("settings.json");
    write_json(&path, &json!({"v": 1}), &Json::default()).unwrap();
    write(&path, b"{\"v\": 3");
    let loaded = load_json(&path, Value::Null, &Json::default()).unwrap();
    assert_eq!(
        (loaded.value.clone(), loaded.status),
        (json!({"v": 1}), Status::Recovered)
    );
    assert!(
        loaded.detail.starts_with("settings.json: "),
        "{}",
        loaded.detail
    );
    assert!(
        loaded
            .detail
            .ends_with(&format!(" (kept as {})", loaded.kept))
    );
    let aside: Vec<String> = names(&dir)
        .into_iter()
        .filter(|n| n.contains(".corrupt-"))
        .collect();
    assert_eq!(aside, std::slice::from_ref(&loaded.kept));
    assert_eq!(read(&dir.join(&aside[0])), b"{\"v\": 3");
    // settings.json.corrupt-20261213T101500Z-a1b2c3
    let stamp = aside[0].trim_start_matches("settings.json.corrupt-");
    assert_eq!(
        (stamp.len(), &stamp[8..9], &stamp[15..17]),
        (23, "T", "Z-"),
        "{stamp}"
    );
    assert_eq!(
        load_json(&path, Value::Null, &Json::default())
            .unwrap()
            .status,
        Status::Ok
    );
}

#[test]
fn a_missing_file_beside_a_good_copy_is_restored() {
    let dir = TempDir::new();
    let path = dir.join("settings.json");
    write_json(&path, &json!({"v": 1}), &Json::default()).unwrap();
    std::fs::remove_file(&path).unwrap();
    let loaded = load_json(&path, Value::Null, &Json::default()).unwrap();
    assert_eq!(
        (loaded.value, loaded.status, loaded.detail.as_str()),
        (json!({"v": 1}), Status::Recovered, "the file was missing")
    );
    #[cfg(unix)]
    assert_eq!(mode(&path), 0o600, "restored as private as its copy");
}

#[test]
fn a_damaged_file_without_a_good_copy_stays_and_is_reported_lost() {
    let dir = TempDir::new();
    let path = dir.join("settings.json");
    write(&path, b"{\"v\": 3");
    let mut loaded = load_json(&path, json!({"d": 1}), &Json::default()).unwrap();
    for _ in 0..2 {
        loaded = load_json(&path, json!({"d": 1}), &Json::default()).unwrap();
        assert_eq!(
            (loaded.value.clone(), loaded.status),
            (json!({"d": 1}), Status::Lost)
        );
        assert!(loaded.detail.contains("settings.json"));
        assert!(loaded.detail.contains("no last-good copy"));
    }
    assert_eq!(read(&path), b"{\"v\": 3");
    let aside: Vec<String> = names(&dir)
        .into_iter()
        .filter(|n| n.contains(".corrupt-"))
        .collect();
    assert_eq!(aside, std::slice::from_ref(&loaded.kept), "saved once");
    write_json(&path, &json!({"d": 1}), &Json::default()).unwrap();
    assert_eq!(
        read(&dir.join(&loaded.kept)),
        b"{\"v\": 3",
        "the damaged bytes survive"
    );
}

#[test]
fn a_missing_file_beside_a_damaged_copy_is_lost_not_a_first_install() {
    let dir = TempDir::new();
    let path = dir.join("settings.json");
    write(&with_suffix(&path, LAST_GOOD), b"null");
    let options = Json {
        validate: Some(&json::require_object),
        ..Default::default()
    };
    let loaded = load_json(&path, json!({"d": 1}), &options).unwrap();
    let detail = "the file was missing; last-good copy: the root is not a JSON object";
    assert_eq!(
        (loaded.status, loaded.detail.as_str()),
        (Status::Lost, detail)
    );
    write(&path, b"");
    assert_eq!(
        load_json(&path, Value::Null, &options).unwrap().status,
        Status::Lost
    );
    assert_eq!(
        read(&with_suffix(&path, LAST_GOOD)),
        b"null",
        "the damaged copy stays"
    );
}

#[test]
fn content_validate_refuses_starts_a_recovery() {
    let dir = TempDir::new();
    let path = dir.join("settings.json");
    let options = Json {
        validate: Some(&json::require_object),
        ..Default::default()
    };
    write_json(&path, &json!({"v": 1}), &options).unwrap();
    write(&path, b"[1, 2]");
    let loaded = load_json(&path, Value::Null, &options).unwrap();
    assert_eq!(
        (loaded.value, loaded.status),
        (json!({"v": 1}), Status::Recovered)
    );
    assert_eq!(
        write_json(&path, &json!([1]), &options).unwrap_err().name(),
        json::DAMAGED
    );
}

#[test]
fn values_its_own_reader_would_refuse_are_never_written() {
    let dir = TempDir::new();
    let path = dir.join("settings.json");
    write_json(&path, &json!({"v": 1}), &Json::default()).unwrap();
    let before = names(&dir);
    let mut deep = json!([]);
    for _ in 0..70 {
        deep = json!([deep]);
    }
    let options = Json {
        limit: 1024,
        ..Default::default()
    };
    let e = write_json(&path, &json!({"v": "x".repeat(2048)}), &options).unwrap_err();
    assert_eq!(
        (e.name(), e.message()),
        (
            "ValueError",
            "settings.json would be larger than 1024 bytes"
        )
    );
    assert_eq!(
        write_json(&path, &deep, &options).unwrap_err().name(),
        json::DAMAGED
    );
    assert_eq!(names(&dir), before);
}

#[test]
fn an_empty_file_can_be_lost_intent_instead_of_a_first_install() {
    let dir = TempDir::new();
    let path = dir.join("settings.json");
    write(&path, b"");
    let options = Json {
        empty_is_missing: false,
        ..Default::default()
    };
    let loaded = load_json(&path, json!({"d": 1}), &options).unwrap();
    let detail = "settings.json: the file is empty; no last-good copy";
    assert_eq!(
        (loaded.status, loaded.detail.as_str()),
        (Status::Lost, detail)
    );
    write_json(&path, &json!({"v": 1}), &options).unwrap();
    write(&path, b"  \n");
    assert_eq!(
        load_json(&path, Value::Null, &options).unwrap().status,
        Status::Recovered
    );
}

#[test]
fn an_unusable_last_good_copy_is_an_error_not_a_copy_left_stale() {
    let dir = TempDir::new();
    let path = dir.join("settings.json");
    write_json(&path, &json!({"v": 1}), &Json::default()).unwrap();
    let copy = with_suffix(&path, LAST_GOOD);
    std::fs::remove_file(&copy).unwrap();
    std::fs::create_dir(&copy).unwrap();
    assert_eq!(
        load_json(&path, Value::Null, &Json::default())
            .unwrap_err()
            .name(),
        UNSAFE_PATH
    );
    let e = write_json(&path, &json!({"v": 2}), &Json::default()).unwrap_err();
    assert_eq!(e.message(), "settings.json.last-good is not a regular file");
    assert!(
        String::from_utf8(read(&path)).unwrap().contains("\"v\": 1"),
        "refused before any write"
    );
}

#[test]
fn removed_json_does_not_come_back_from_its_copy() {
    let dir = TempDir::new();
    let path = dir.join("settings.json");
    write_json(&path, &json!({"v": 1}), &Json::default()).unwrap();
    remove_json(&path, false).unwrap();
    remove_json(&path, false).unwrap();
    assert_eq!(
        load_json(&path, Value::Null, &Json::default())
            .unwrap()
            .status,
        Status::Missing
    );
    assert!(names(&dir).is_empty());
}

#[test]
fn only_the_rename_runs_in_commit_and_it_can_cancel_the_write() {
    let dir = TempDir::new();
    let path = dir.join("a.zip");
    let ran = Cell::new(0);
    let counting = |rename: &mut dyn FnMut() -> Result<(), Error>| {
        ran.set(ran.get() + 1);
        rename()
    };
    write_atomic(
        &path,
        Content::Bytes(b"1"),
        &WriteOptions {
            commit: Some(&counting),
            ..plain()
        },
    )
    .unwrap();
    assert_eq!((ran.get(), read(&path)), (1, b"1".to_vec()));
    let closed = |_: &mut dyn FnMut() -> Result<(), Error>| Err(Error::refusal("closed"));
    let e = write_atomic(
        &path,
        Content::Bytes(b"2"),
        &WriteOptions {
            commit: Some(&closed),
            ..plain()
        },
    )
    .unwrap_err();
    assert_eq!(e.message(), "closed");
    assert_eq!(read(&path), b"1");
    assert_eq!(names(&dir), ["a.zip"]);
}

#[test]
fn sha256_file_reads_in_blocks() {
    let dir = TempDir::new();
    let path = dir.join("f");
    write(&path, b"abc");
    assert_eq!(
        sha256_file(&path).unwrap(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

#[test]
fn a_secret_is_never_left_in_copies() {
    let dir = TempDir::new();
    let path = dir.join("account.json");
    let secret = Json {
        secret: true,
        ..Default::default()
    };
    write_json(&path, &json!({"token": "a"}), &secret).unwrap();
    write(&path, b"{\"token\": ");
    let loaded = load_json(&path, Value::Null, &secret).unwrap();
    assert_eq!(
        (loaded.status, loaded.kept.as_str()),
        (Status::Recovered, "")
    );
    write(&dir.join(".account.json.1.x.tmp"), b"t");
    write(&dir.join("account.json.corrupt-old"), b"t");
    remove_json(&path, true).unwrap();
    assert!(names(&dir).is_empty(), "{:?}", names(&dir));
}

#[cfg(unix)]
mod posix {
    use std::os::unix::fs::{PermissionsExt, symlink};

    use super::*;

    #[test]
    fn a_replaced_file_keeps_its_mode_and_a_new_one_gets_0644() {
        let dir = TempDir::new();
        let path = dir.join("f");
        write_atomic(&path, Content::Bytes(b"1"), &plain()).unwrap();
        assert_eq!(mode(&path), 0o644);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        write_atomic(&path, Content::Bytes(b"2"), &plain()).unwrap();
        assert_eq!(mode(&path), 0o640);
        write_atomic(
            &path,
            Content::Bytes(b"3"),
            &WriteOptions {
                mode: Some(0o600),
                ..plain()
            },
        )
        .unwrap();
        assert_eq!(mode(&path), 0o600);
    }

    #[test]
    fn a_link_to_a_missing_file_is_written_through_as_realpath_resolves_it() {
        // dk_fs: os.path.realpath without strict; the target's folder is made, the link stays
        let dir = TempDir::new();
        std::fs::create_dir(dir.join("cfg")).unwrap();
        symlink("../dotfiles/lsfg/conf.toml", dir.join("cfg/conf.toml")).unwrap();
        let user = WriteOptions {
            no_links: Some(false),
            ..plain()
        };
        write_atomic(&dir.join("cfg/conf.toml"), Content::Bytes(b"new"), &user).unwrap();
        assert!(dir.join("cfg/conf.toml").is_symlink(), "the link stays");
        assert_eq!(read(&dir.join("dotfiles/lsfg/conf.toml")), b"new");
        // a link to a link to a missing file, and a loop, which stops on the link's own name
        symlink(dir.join("cfg/conf.toml.bak"), dir.join("bak")).unwrap();
        symlink("missing.bak", dir.join("cfg/conf.toml.bak")).unwrap();
        write_atomic(&dir.join("bak"), Content::Bytes(b"copy"), &user).unwrap();
        assert_eq!(read(&dir.join("cfg/missing.bak")), b"copy");
        symlink("loop", dir.join("loop")).unwrap();
        let e = write_atomic(&dir.join("loop"), Content::Bytes(b"x"), &user).unwrap_err();
        assert_eq!(
            (e.name(), e.message()),
            (UNSAFE_PATH, "loop is not a regular file")
        );
        assert_eq!(realpath(&dir.join("loop")), dir.join("loop"));
        // the strict mode still refuses the link
        let strict = WriteOptions {
            no_links: Some(true),
            ..plain()
        };
        assert!(write_atomic(&dir.join("cfg/conf.toml"), Content::Bytes(b"x"), &strict).is_err());
    }

    #[test]
    fn a_symlinked_file_is_refused_with_no_links_and_written_through_for_a_user() {
        let dir = TempDir::new();
        let (target, link) = (dir.join("target"), dir.join("link"));
        write(&target, b"old");
        symlink(&target, &link).unwrap();
        let strict = WriteOptions {
            no_links: Some(true),
            ..plain()
        };
        let e = write_atomic(&link, Content::Bytes(b"new"), &strict).unwrap_err();
        assert_eq!(
            (e.name(), e.message()),
            (UNSAFE_PATH, "link is not a regular file")
        );
        assert_eq!(
            read_bytes(&link, 10, Some(true)).unwrap_err().message(),
            "link is a symbolic link"
        );
        write_atomic(
            &link,
            Content::Bytes(b"new"),
            &WriteOptions {
                no_links: Some(false),
                ..plain()
            },
        )
        .unwrap();
        assert!(link.is_symlink(), "the link stays");
        assert_eq!(read(&target), b"new");
    }

    #[test]
    fn a_symlinked_folder_is_refused_with_no_links_for_reads_and_writes() {
        let dir = TempDir::new();
        std::fs::create_dir(dir.join("real")).unwrap();
        symlink(dir.join("real"), dir.join("folder")).unwrap();
        let path = dir.join("folder").join("f");
        let strict = WriteOptions {
            no_links: Some(true),
            ..plain()
        };
        let e = write_atomic(&path, Content::Bytes(b"x"), &strict).unwrap_err();
        assert_eq!(e.message(), "folder is a symbolic link");
        write(&dir.join("real").join("f"), b"x");
        assert_eq!(
            read_bytes(&path, 10, Some(true)).unwrap_err().message(),
            "folder is a symbolic link"
        );
        assert_eq!(read_bytes(&path, 10, Some(false)).unwrap(), b"x");
    }

    #[test]
    fn a_fifo_is_refused_for_writing_and_reading_without_blocking() {
        let dir = TempDir::new();
        let path = dir.join("fifo");
        nix::unistd::mkfifo(&path, nix::sys::stat::Mode::from_bits_truncate(0o600)).unwrap();
        assert_eq!(
            read_bytes(&path, 10, None).unwrap_err().message(),
            "fifo is not a regular file"
        );
        assert_eq!(
            write_atomic(&path, Content::Bytes(b"x"), &plain())
                .unwrap_err()
                .name(),
            UNSAFE_PATH
        );
    }

    #[test]
    fn temp_files_of_a_killed_write_are_removed_by_the_next_write() {
        let dir = TempDir::new();
        let path = dir.join("f");
        let (old, fresh) = (
            dir.join(".f.1.aaaaaaaaaaaa.tmp"),
            dir.join(".f.2.bbbbbbbbbbbb.tmp"),
        );
        write(&old, b"x");
        write(&fresh, b"x");
        let hour_ago = SystemTime::now() - Duration::from_secs(3600);
        File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(hour_ago)
            .unwrap();
        write_atomic(&path, Content::Bytes(b"1"), &plain()).unwrap();
        assert!(!old.exists(), "an old one goes");
        assert!(fresh.exists(), "a live write's stays");
    }

    #[test]
    fn a_write_into_an_opened_folder_stays_in_it_and_leaves_the_fd_open() {
        use std::os::fd::AsFd;
        let dir = TempDir::new();
        let fd = open_directory(
            &[],
            Some(std::fs::File::open(&dir.0).unwrap().into()),
            None,
            None,
        )
        .unwrap();
        write_atomic_in(fd.as_fd(), "a.zip", Content::Bytes(b"z"), &plain()).unwrap();
        write_atomic_in(fd.as_fd(), "b.zip", Content::Bytes(b"z"), &plain()).unwrap();
        assert_eq!(names(&dir), ["a.zip", "b.zip"]);
        assert_eq!(
            write_atomic_in(fd.as_fd(), "../x", Content::Bytes(b"z"), &plain())
                .unwrap_err()
                .name(),
            "ValueError"
        );
    }

    #[test]
    fn open_directory_walks_without_symlinks_and_creates_folders() {
        let dir = TempDir::new();
        let start = || Some(std::fs::File::open(&dir.0).unwrap().into());
        let uid = nix::unistd::geteuid().as_raw();
        let gid = nix::unistd::getegid().as_raw();
        let create = |_: &str| (0o700, uid, gid);
        open_directory(&["a", "b"], start(), Some(&create), None).unwrap();
        assert_eq!(mode(&dir.join("a").join("b")), 0o700);
        symlink(dir.join("a"), dir.join("link")).unwrap();
        let e = open_directory(&["link"], start(), None, None).unwrap_err();
        assert!(matches!(e.errno(), Some(20 | 40)), "{e}"); // O_DIRECTORY|O_NOFOLLOW on a link: ENOTDIR
        let refuse = |_: std::os::fd::BorrowedFd| Err(Error::refusal("not theirs"));
        assert_eq!(
            open_directory(&["a"], start(), None, Some(&refuse))
                .unwrap_err()
                .message(),
            "not theirs"
        );
    }

    #[test]
    fn mode_makes_an_existing_store_and_its_copy_private() {
        let dir = TempDir::new();
        let path = dir.join("settings.json");
        let open = Json {
            format: Format {
                mode: 0o644,
                ..Format::DK_FS
            },
            ..Default::default()
        };
        write_json(&path, &json!({"v": 1}), &open).unwrap();
        let private = Json {
            mode: Some(0o600),
            ..Default::default()
        };
        assert_eq!(
            load_json(&path, Value::Null, &private).unwrap().status,
            Status::Ok
        );
        assert_eq!(
            (mode(&path), mode(&with_suffix(&path, LAST_GOOD))),
            (0o600, 0o600)
        );
    }

    #[test]
    fn json_stores_are_private_and_recovery_keeps_the_mode() {
        let dir = TempDir::new();
        let path = dir.join("settings.json");
        write_json(&path, &json!({"v": 1}), &Json::default()).unwrap();
        write(&path, b"{\"v\": 3");
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        load_json(&path, Value::Null, &Json::default()).unwrap();
        assert_eq!(mode(&path), 0o640);
    }

    #[test]
    fn a_secret_store_makes_its_existing_folder_private() {
        let dir = TempDir::new();
        let folder = dir.join("data");
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
        let secret = Json {
            secret: true,
            ..Default::default()
        };
        load_json(&folder.join("account.json"), Value::Null, &secret).unwrap();
        assert_eq!(mode(&folder), 0o700);
    }

    /// Needs root: `--ignored owners` as root (shared/build/check-rust.sh).
    #[test]
    #[ignore]
    fn owners_new_files_get_the_folders_owner_and_a_given_owner_wins() {
        use std::os::unix::fs::MetadataExt;
        let dir = TempDir::new();
        let user: u32 = std::env::var("UNPRIVILEGED_UID")
            .ok()
            .and_then(|u| u.parse().ok())
            .unwrap_or(1000);
        nix::unistd::chown(
            &dir.0,
            Some(nix::unistd::Uid::from_raw(user)),
            Some(nix::unistd::Gid::from_raw(user)),
        )
        .unwrap();
        let path = dir.join("f");
        write_atomic(&path, Content::Bytes(b"1"), &plain()).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().uid(),
            user,
            "the folder's owner"
        );
        let root = WriteOptions {
            owner: Some((0, 0)),
            ..plain()
        };
        write_atomic(&path, Content::Bytes(b"2"), &root).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().uid(),
            0,
            "a given owner wins"
        );
        write_atomic(&path, Content::Bytes(b"3"), &plain()).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().uid(),
            0,
            "a replaced file keeps its owner"
        );
        // as root a secret store refuses another user's folder
        let theirs = dir.join("theirs");
        std::fs::create_dir(&theirs).unwrap();
        nix::unistd::chown(&theirs, Some(nix::unistd::Uid::from_raw(user)), None).unwrap();
        let secret = Json {
            secret: true,
            ..Default::default()
        };
        let e = write_json(&theirs.join("a.json"), &json!({}), &secret).unwrap_err();
        assert_eq!(e.message(), "theirs belongs to another user");
    }
}
