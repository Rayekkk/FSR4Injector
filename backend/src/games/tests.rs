// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//! Game discovery as 1.4.0 found games (its tests, ported).

use super::*;
use crate::service::tests::TempDir;
use proptest::{collection::vec, prelude::*};

fn write(path: &Path, data: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, data).unwrap();
}

fn library(root: &Path, appid: u64, name: &str, installdir: &str, files: &[&str]) {
    let acf = format!(
        "\"AppState\"\n{{\n\t\"appid\"\t\t\"{appid}\"\n\t\"name\"\t\t\"{name}\"\n\t\"installdir\"\t\t\"{installdir}\"\n}}\n"
    );
    write(
        &root.join(format!("steamapps/appmanifest_{appid}.acf")),
        acf.as_bytes(),
    );
    for rel in files {
        write(
            &root.join("steamapps/common").join(installdir).join(rel),
            b"x",
        );
    }
}

fn ids(games: &[Game]) -> Vec<u64> {
    let mut ids: Vec<u64> = games.iter().map(|g| g.appid).collect();
    ids.sort();
    ids
}

#[test]
fn finds_ffx_games_in_all_libraries() {
    let dir = TempDir::new();
    let (steam, sd) = (dir.join("steam"), dir.join("sd"));
    let vdf = format!(
        "\"libraryfolders\"\n{{\n\"0\"\n{{\n\"path\" \"{}\"\n}}\n\"1\"\n{{\n\"path\" \"{}\"\n}}\n}}\n",
        steam.display(),
        sd.display()
    );
    write(&steam.join("steamapps/libraryfolders.vdf"), vdf.as_bytes());
    library(
        &steam,
        1817070,
        "Spider-Man",
        "SM",
        &["Spider-Man.exe", "amd_fidelityfx_dx12.dll"],
    );
    library(
        &sd,
        1903340,
        "Expedition 33",
        "E33",
        &[
            "Sandfall/Binaries/Win64/SandFall.exe",
            "Sandfall/Binaries/Win64/amd_fidelityfx_upscaler_dx12.dll",
        ],
    );
    library(&sd, 4000, "No FSR", "NoFSR", &["game.exe"]);
    library(
        &steam,
        5000,
        "Online",
        "Online",
        &[
            "amd_fidelityfx_dx12.dll",
            "EasyAntiCheat/EasyAntiCheat_x64.dll",
        ],
    );
    library(
        &steam,
        5001,
        "Korean MMO",
        "KMMO",
        &["amd_fidelityfx_dx12.dll", "XIGNCODE/x3.xem"],
    );
    library(
        &steam,
        1328670,
        "Mass Effect LE",
        "MELE",
        &[
            "amd_fidelityfx_dx12.dll",
            "Game/ME3/SFXCharacterClass_Vanguard.pcc",
        ],
    );
    library(
        &steam,
        6000,
        "Escape",
        "../../outside",
        &["amd_fidelityfx_dx12.dll"],
    );
    // deeper than five folders below the game: not walked
    library(
        &steam,
        6001,
        "Deep",
        "Deep",
        &["a/b/c/d/e/f/amd_fidelityfx_dx12.dll"],
    );

    let games = scan(&steam, &HashSet::new());
    assert_eq!(ids(&games), [5000, 5001, 1328670, 1817070, 1903340]);
    let by = |id: u64| games.iter().find(|g| g.appid == id).unwrap();
    assert!(by(1903340).target_dir.ends_with("Sandfall/Binaries/Win64"));
    assert!(by(5000).anticheat && by(5001).anticheat);
    assert!(!by(1817070).anticheat && !by(1328670).anticheat);
    let names: Vec<&str> = games.iter().map(|g| g.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Expedition 33",
            "Korean MMO",
            "Mass Effect LE",
            "Online",
            "Spider-Man"
        ]
    );
}

fn pe(signer: Option<&[u8]>, pe32_plus: bool) -> Vec<u8> {
    let mut data = vec![0u8; 0x200];
    data[..2].copy_from_slice(b"MZ");
    data[0x3C..0x40].copy_from_slice(&0x80u32.to_le_bytes());
    data[0x80..0x84].copy_from_slice(b"PE\0\0");
    let opt = 0x80 + 24;
    data[opt..opt + 2].copy_from_slice(if pe32_plus { b"\x0b\x02" } else { b"\x0b\x01" });
    if let Some(signer) = signer {
        let mut blob = b"\x30\x82 certificates O=".to_vec();
        blob.extend_from_slice(signer);
        let cert = opt + if pe32_plus { 112 } else { 96 } + 32;
        let at = data.len() as u32;
        data[cert..cert + 4].copy_from_slice(&at.to_le_bytes());
        data[cert + 4..cert + 8].copy_from_slice(&(blob.len() as u32).to_le_bytes());
        data.extend_from_slice(&blob);
    }
    data
}

#[test]
fn tells_a_fidelityfx_dll_not_signed_by_amd() {
    let dir = TempDir::new();
    let steam = dir.join("steam");
    library(&steam, 1, "AMD", "A", &["a.exe"]);
    write(
        &steam.join("steamapps/common/A/amd_fidelityfx_dx12.dll"),
        &pe(Some(b"Advanced Micro Devices, Inc."), true),
    );
    library(&steam, 2, "Ubisoft", "U", &["u.exe"]);
    write(
        &steam.join("steamapps/common/U/amd_fidelityfx_dx12.dll"),
        &pe(Some(b"UBISOFT"), false),
    );
    library(&steam, 3, "Mixed", "M", &["m.exe"]);
    write(
        &steam.join("steamapps/common/M/amd_fidelityfx_loader_dx12.dll"),
        &pe(Some(b"Advanced Micro Devices"), true),
    );
    write(
        &steam.join("steamapps/common/M/AMD_FidelityFX_Upscaler_DX12.dll"),
        &pe(None, true),
    );
    library(
        &steam,
        4,
        "Broken",
        "B",
        &["b.exe", "amd_fidelityfx_dx12.dll"],
    );
    let games = scan(&steam, &HashSet::new());
    let signed: Vec<(u64, bool)> = games.iter().map(|g| (g.appid, g.ffx_by_amd)).collect();
    assert_eq!(signed, [(1, true), (4, true), (3, false), (2, false)]);
}

#[test]
fn only_the_certificates_of_a_real_dll_name_its_signer() {
    let dir = TempDir::new();
    let file = dir.join("a.dll");
    for at in [0, 0x80] {
        let mut data = pe(Some(b"UBISOFT"), true);
        data[at] = b'x';
        write(&file, &data);
        assert_eq!(amd_signed(&file), None, "no signature at {at:#x}");
    }
    // unsigned (no offset), whatever its size says: AMD's name elsewhere in the file is no signature
    let mut data = pe(None, true);
    data[0x180..][..AMD_SIGNER.len()].copy_from_slice(AMD_SIGNER);
    data[0x12C..0x130].copy_from_slice(&0x200u32.to_le_bytes());
    write(&file, &data);
    assert_eq!(amd_signed(&file), Some(false));
}

fn shortcuts_vdf(steam: &Path, user: &str, entries: &[&[(&str, &str)]]) {
    let mut data = b"\x00shortcuts\0".to_vec();
    for (i, entry) in entries.iter().enumerate() {
        data.extend_from_slice(format!("\x00{i}\0").as_bytes());
        for (key, value) in *entry {
            if *key == "appid" {
                data.extend_from_slice(b"\x02appid\0");
                data.extend_from_slice(&value.parse::<u32>().unwrap().to_le_bytes());
            } else {
                data.extend_from_slice(format!("\x01{key}\0{value}\0").as_bytes());
            }
        }
        data.push(0x08);
    }
    data.extend_from_slice(b"\x08\x08");
    write(
        &steam.join(format!("userdata/{user}/config/shortcuts.vdf")),
        &data,
    );
}

#[test]
fn finds_windows_games_added_to_steam_and_a_launcher_leaves_them_to_their_own() {
    let dir = TempDir::new();
    let (steam, drive) = (dir.join("steam"), dir.join("drive"));
    for rel in [
        "Witcher/bin/witcher3.exe",
        "Witcher/bin/amd_fidelityfx_dx12.dll",
        "Ubisoft/UbisoftConnect.exe",
        "Ubisoft/games/ACS/ACShadows.exe",
        "Ubisoft/games/ACS/amd_fidelityfx_dx12.dll",
    ] {
        write(&drive.join(rel), b"x");
    }
    let exe = |rel: &str| format!("\"{}\"", drive.join(rel).display());
    let (witcher, connect, acs) = (
        exe("Witcher/bin/witcher3.exe"),
        exe("Ubisoft/UbisoftConnect.exe"),
        exe("Ubisoft/games/ACS/ACShadows.exe"),
    );
    shortcuts_vdf(
        &steam,
        "1",
        &[
            &[
                ("appid", "3000000001"),
                ("AppName", "The Witcher 3"),
                ("Exe", &witcher),
            ],
            &[
                ("appid", "3000000002"),
                ("AppName", "Heroic"),
                ("Exe", "\"/usr/bin/heroic\""),
            ],
            &[
                ("appid", "3000000003"),
                ("AppName", "Same files"),
                ("Exe", &witcher),
            ],
            &[
                ("appid", "3000000004"),
                ("AppName", "Ubisoft Connect"),
                ("Exe", &connect),
            ],
            &[("appid", "3000000005"), ("AppName", ""), ("Exe", &acs)],
        ],
    );
    write(
        &steam.join("userdata/3/config/shortcuts.vdf"),
        b"\x00shortcuts\0\x00broken",
    );
    let games = scan(&steam, &HashSet::new());
    assert_eq!(ids(&games), [3000000001, 3000000005]);
    let acs_game = games.iter().find(|g| g.appid == 3000000005).unwrap();
    assert_eq!(acs_game.name, "ACShadows");
    // FSR 4 already on through the launcher's shortcut: it keeps the game
    let games = scan(&steam, &HashSet::from([3000000004]));
    assert_eq!(ids(&games), [3000000001, 3000000004]);
}

#[test]
fn only_windows_games_with_a_full_path_are_read_from_the_shortcuts() {
    let dir = TempDir::new();
    let exes = ["/g/heroic", "g/a.exe", "/g/.exe", "\"/g/b.c.EXE\""];
    let entries = exes.map(|exe| [("appid", "7"), ("Exe", exe)]);
    shortcuts_vdf(&dir.0, "1", &entries.each_ref().map(|e| &e[..]));
    let found: Vec<_> = shortcuts(&dir.0)
        .into_iter()
        .map(|(_, name, exe, _)| (name, exe))
        .collect();
    let want = [(".exe", "/g/.exe"), ("b.c", "/g/b.c.EXE")];
    assert_eq!(found, want.map(|(n, e)| (n.to_owned(), e.to_owned())));
}

#[test]
fn other_files_beside_the_manifests_and_a_second_game_of_one_id_are_left_out() {
    let dir = TempDir::new();
    let dll = "amd_fidelityfx_dx12.dll";
    library(&dir.0, 1, "Installed", "I", &[dll]);
    library(&dir.0, 2, "Old", "O", &[dll]);
    library(&dir.0, 3, "Copy", "C", &[dll]);
    let apps = dir.join("steamapps");
    for (from, to) in [(2, "appmanifest_2.acf.bak"), (3, "copy_3.acf")] {
        std::fs::rename(apps.join(format!("appmanifest_{from}.acf")), apps.join(to)).unwrap();
    }
    write(&dir.join("games/deep/a").join(dll), b"x");
    write(&dir.join("games/b").join(dll), b"x");
    let (a, b) = (dir.join("games/deep/a/a.exe"), dir.join("games/b/b.exe"));
    let entry = |id, exe| [("appid", id), ("Exe", exe)];
    let (a, b) = (a.to_str().unwrap(), b.to_str().unwrap());
    shortcuts_vdf(&dir.0, "1", &[&entry("1", b), &entry("7", a)]);
    shortcuts_vdf(&dir.0, "2", &[&entry("7", b)]);
    let games = scan(&dir.0, &HashSet::new());
    let found: Vec<_> = games.iter().map(|g| (g.appid, g.name.as_str())).collect();
    assert_eq!(found, [(7, "a"), (1, "Installed")]);
}

#[test]
fn a_ubisoft_folder_must_be_a_folder_on_one_drive() {
    for (folder, want) in [
        ("C:\\Games\\Far\\", Some("/pfx/drive_c/Games/Far")),
        ("d:/Games", Some("/pfx/dosdevices/d:/Games")),
        ("C:", None),
        ("C:/", None),
        ("CD:/Games", None),
        (":/Games", None),
        ("C:/Games/../../x", None),
    ] {
        let installs = HashMap::from([("7".to_owned(), folder.to_owned())]);
        let mut registries = HashMap::from([("/pfx".to_owned(), installs)]);
        let root = shortcut_root(
            "/pfx/drive_c/upc.exe",
            "uplay://launch/7/0",
            &mut registries,
        );
        assert_eq!(root.as_deref(), want, "{folder}");
    }
}

#[test]
fn a_ubisoft_game_is_found_by_its_id_in_the_prefix() {
    let dir = TempDir::new();
    let steam = dir.join("steam");
    let prefix = dir.join("pfx");
    let launcher = prefix.join("drive_c/Program Files (x86)/Ubisoft/Ubisoft Game Launcher");
    write(&launcher.join("upc.exe"), b"x");
    write(
        &launcher.join("games/Assassin\u{2019}s Creed Shadows/amd_fidelityfx_dx12.dll"),
        b"x",
    );
    write(&launcher.join("games/Other/amd_fidelityfx_dx12.dll"), b"x");
    write(
        &prefix.join("dosdevices/d:/Games/Far/amd_fidelityfx_dx12.dll"),
        b"x",
    );
    let games = "Program Files (x86)/Ubisoft/Ubisoft Game Launcher/games";
    let reg = format!(
        "WINE REGISTRY Version 2\n[Software\\\\Wow6432Node\\\\Ubisoft\\\\Launcher\\\\Installs\\\\3923] 1700000000\n\
         \"InstallDir\"=\"C:/{games}/Assassin\\x2019s Creed Shadows/\"\n\n\
         [Software\\\\Wow6432Node\\\\Microsoft\\\\Windows\\\\Uninstall\\\\Uplay Install 55] 1\n\
         \"InstallLocation\"=\"C:\\\\{}\\\\Other\"\n\n[Software\\\\Uplay Install 56] 1\n\"InstallDir\"=\"D:\\\\Games\\\\Far\"\n\
         [Software\\\\Uplay Install 57] 1\n\"InstallDir\"=\"C:/../x\"\n",
        games.replace('/', "\\\\")
    );
    write(&prefix.join("system.reg"), reg.as_bytes());
    let upc = format!("\"{}\"", launcher.join("upc.exe").display());
    shortcuts_vdf(
        &steam,
        "1",
        &[
            &[
                ("appid", "3000000001"),
                ("AppName", "Ubisoft Connect"),
                ("Exe", &upc),
            ],
            &[
                ("appid", "3000000002"),
                ("AppName", "ACS"),
                ("Exe", &upc),
                ("LaunchOptions", "uplay://launch/3923/0"),
            ],
            &[
                ("appid", "3000000003"),
                ("AppName", "Other"),
                ("Exe", &upc),
                ("LaunchOptions", "uplay://launch/55/0"),
            ],
            &[
                ("appid", "3000000004"),
                ("AppName", "Far"),
                ("Exe", &upc),
                ("LaunchOptions", "uplay://launch/56/0"),
            ],
            &[
                ("appid", "3000000005"),
                ("AppName", "Out"),
                ("Exe", &upc),
                ("LaunchOptions", "uplay://launch/57/0"),
            ],
            &[
                ("appid", "3000000006"),
                ("AppName", "None"),
                ("Exe", &upc),
                ("LaunchOptions", "uplay://launch/99/0"),
            ],
        ],
    );
    let found = scan(&steam, &HashSet::new());
    let by = |id: u64| {
        found
            .iter()
            .find(|g| g.appid == id)
            .map(|g| g.target_dir.clone())
    };
    assert!(
        by(3000000002)
            .unwrap()
            .ends_with("games/Assassin\u{2019}s Creed Shadows")
    );
    assert!(by(3000000003).unwrap().ends_with("games/Other"));
    assert!(by(3000000004).unwrap().ends_with("dosdevices/d:/Games/Far"));
    assert_eq!(by(3000000005), None);
    assert_eq!(by(3000000006), None);
    // the launcher's own shortcut finds nothing that is not already some game's
    assert_eq!(by(3000000001), None);
}

#[test]
fn a_game_steam_named_only_by_its_number_has_its_folders_name() {
    let dir = TempDir::new();
    let steam = dir.join("steam");
    let files = ["amd_fidelityfx_dx12.dll"];
    library(&steam, 588650, "appid_588650", "Dead Cells", &files);
    library(&steam, 7, "appid_588650", "Other", &files);
    library(&steam, 8, "Hades", "Hades Folder", &files);
    let games = scan(&steam, &HashSet::new());
    let names: Vec<_> = games.iter().map(|g| (g.appid, g.name.as_str())).collect();
    assert_eq!(
        names,
        [(7, "appid_588650"), (588650, "Dead Cells"), (8, "Hades")]
    );
}

#[test]
fn escaped_quotes_and_backslashes_in_steams_files_are_read() {
    let dir = TempDir::new();
    let (steam, sd) = (dir.join("steam"), dir.join("s\"d\\\\x"));
    let path = sd
        .to_str()
        .unwrap()
        .replace('\\', r"\\")
        .replace('"', r#"\""#);
    write(
        &steam.join("steamapps/libraryfolders.vdf"),
        format!("\"1\"\n{{\n\"label\" \"my \\\"SD\\\"\"\n\"path\" \"{path}\"\n}}\n").as_bytes(),
    );
    let dll = ["amd_fidelityfx_dx12.dll"];
    library(&steam, 1, r#"Game \"Quote\" Edition"#, "Quote", &dll);
    library(&sd, 2, r"Left\\Right\\", "Slash", &dll);
    let games = scan(&steam, &HashSet::new());
    let found: Vec<_> = games.iter().map(|g| (g.appid, g.name.as_str())).collect();
    assert_eq!(found, [(1, "Game \"Quote\" Edition"), (2, r"Left\Right\")]);
    // decoded once: two backslashes in the folder's name stay two
    assert_eq!(libraries(&steam)[1], sd.to_str().unwrap());
}

#[test]
fn a_backslash_before_a_non_ascii_character_keeps_the_character() {
    let dir = TempDir::new();
    let reg = "[Software\\\\Uplay Install 7] 1\n\"InstallDir\"=\"C:\\\\G\\é\\x2019\\x\"\n";
    let prefix = dir.join("pfx");
    write(&prefix.join("system.reg"), reg.as_bytes());
    let found = ubisoft_installs(prefix.to_str().unwrap());
    assert_eq!(found["7"], "C:\\Gé\u{2019}x");
}

#[test]
fn a_ubisoft_folder_cannot_hide_the_way_out_of_its_prefix() {
    let dir = TempDir::new();
    // `..` with each dot written the way paths.rs keeps a byte
    let reg = br#"[Software\\Uplay Install 7] 1
"InstallDir"="C:/\x0\xf72e\x0\xf72e/x"
"#;
    write(&dir.join("system.reg"), reg);
    let exe = format!("{}/drive_c/upc.exe", dir.0.display());
    let root = shortcut_root(&exe, "uplay://launch/7/0", &mut HashMap::new()).unwrap();
    let root = paths::path(&root);
    assert!(!root.iter().any(|part| part == ".."), "{root:?}");
}

#[test]
fn a_dangling_link_is_no_fidelityfx_dll() {
    let dir = TempDir::new();
    let bin = "bin/amd_fidelityfx_upscaler_dx12.dll";
    library(&dir.0, 70, "Both", "Both", &["game.exe", bin]);
    library(&dir.0, 71, "Link", "Link", &["game.exe"]);
    library(&dir.0, 72, "Mod", "Mod", &["game.exe", "mods/real.dll"]);
    let common = dir.join("steamapps/common");
    let link = |game: &str, to: &Path| {
        let dll = common.join(game).join("amd_fidelityfx_dx12.dll");
        std::os::unix::fs::symlink(to, dll).unwrap();
    };
    link("Both", &dir.join("nowhere"));
    link("Link", &dir.join("nowhere"));
    link("Mod", &common.join("Mod/mods/real.dll")); // a mod manager's, with its file there
    let games = scan(&dir.0, &HashSet::new());
    let found: Vec<(u64, &str)> = games
        .iter()
        .map(|g| (g.appid, g.target_dir.as_str()))
        .collect();
    let (both, linked) = (common.join("Both/bin"), common.join("Mod"));
    assert_eq!(
        found,
        [(70, both.to_str().unwrap()), (72, linked.to_str().unwrap())]
    );
}

#[test]
fn folders_whose_names_are_not_utf8_are_walked() {
    use std::os::unix::ffi::OsStrExt;
    let dir = TempDir::new();
    let odd = std::ffi::OsStr::from_bytes(b"\xffdata");
    // a marker below an odd folder is seen, and so is a DLL
    write(&dir.join("A").join(odd).join("EasyAntiCheat/x"), b"x");
    write(&dir.join("A/amd_fidelityfx_dx12.dll"), b"x");
    write(
        &dir.join("B").join(odd).join("amd_fidelityfx_dx12.dll"),
        b"x",
    );
    let a = dir.join("A");
    let (found, anticheat) = find_ffx(a.to_str().unwrap());
    assert_eq!(
        found,
        Some((
            a.to_str().unwrap().to_owned(),
            "amd_fidelityfx_dx12.dll".into()
        ))
    );
    assert!(anticheat);
    let b = dir.join("B");
    let (found, _) = find_ffx(b.to_str().unwrap());
    assert_eq!(paths::path(&found.unwrap().0), b.join(odd));
}

#[test]
fn games_in_folders_whose_names_are_not_utf8_are_found_and_named() {
    use std::os::unix::ffi::OsStrExt;
    let dir = TempDir::new();
    let steam = dir.join("steam");
    let odd = |name: &[u8]| std::ffi::OsStr::from_bytes(name).to_owned();
    let installed = steam.join("steamapps/common").join(odd(b"Caf\xe9"));
    write(&installed.join("amd_fidelityfx_dx12.dll"), b"x");
    write(
        &steam.join("steamapps/appmanifest_5.acf"),
        b"\"appid\" \"5\"\n\"name\" \"Caf\xe9 \xef\x9f\xa9\"\n\"installdir\" \"Caf\xe9\"\n",
    );
    let added = dir.join("games").join(odd(b"J\xfcrgen"));
    write(&added.join("amd_fidelityfx_dx12.dll"), b"x");
    let mut data = b"\x00shortcuts\0\x000\0\x02appid\0\x07\0\0\0\x01exe\0\"".to_vec();
    data.extend_from_slice(added.join("g.exe").as_os_str().as_bytes());
    data.extend_from_slice(b"\"\0\x01appname\0\0\x08\x08\x08");
    write(&steam.join("userdata/1/config/shortcuts.vdf"), &data);
    let games = scan(&steam, &HashSet::new());
    let found: Vec<_> = games
        .iter()
        .map(|g| (g.appid, g.name.as_str(), paths::path(&g.target_dir)))
        .collect();
    assert_eq!(
        found,
        [(5, "Caf\u{FFFD} \u{F7E9}", installed), (7, "g", added)]
    );
}

#[test]
fn a_field_of_another_type_or_a_missing_end_does_not_hide_the_shortcuts() {
    let mut data = b"\x00shortcuts\0\x000\0\x07time\0\x01\x02\x03\x04\x05\x06\x07\x08".to_vec();
    data.extend_from_slice(b"\x03f\0\x08\x08\x08\x08\x02appid\0\x07\0\0\0\x01exe\0/g/a.exe\0\x08");
    let (map, _) = binary_map(&data, 0, 0).unwrap();
    assert_eq!(
        map["shortcuts"]["0"],
        json!({"appid": 7, "exe": "/g/a.exe"})
    );
}

/// A map of a binary VDF; null stands for a field of a type that is skipped.
fn vdf_map() -> impl Strategy<Value = Map<String, Value>> {
    let map = |value| prop::collection::btree_map("[a-z0-9_ ]{0,6}", value, 0..5);
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<u32>().prop_map(|n| json!(n)),
        "\\PC{0,12}".prop_map(|s| json!(s)),
    ];
    let value = leaf.prop_recursive(4, 24, 5, move |value| {
        map(value).prop_map(|m| json!(m)).boxed()
    });
    map(value.boxed()).prop_map(|m| m.into_iter().collect())
}

/// The map as Steam writes it, its end included, and what is read back from it.
fn vdf(map: &Map<String, Value>) -> (Vec<u8>, Map<String, Value>) {
    let (mut data, mut read) = (vec![], Map::new());
    for (i, (key, value)) in map.iter().enumerate() {
        let (kind, bytes, value) = match value {
            Value::Object(m) => {
                let (bytes, m) = vdf(m);
                (0, bytes, Some(json!(m)))
            }
            Value::String(s) => (1, [s.as_bytes(), b"\0"].concat(), Some(json!(s))),
            Value::Number(n) => {
                let n = n.as_u64().unwrap() as u32;
                (2, n.to_le_bytes().to_vec(), Some(json!(n)))
            }
            _ => [(3, vec![8; 4], None), (7, vec![0; 8], None)][i % 2].clone(),
        };
        data.push(kind);
        data.extend(key.to_uppercase().bytes());
        data.push(0);
        data.extend(bytes);
        read.extend(value.map(|v| (key.clone(), v)));
    }
    data.push(8);
    (data, read)
}

#[test]
fn a_shortcuts_file_nested_too_deep_is_refused() {
    let nested = |n: usize| b"\0a\0".repeat(n);
    assert!(binary_map(&nested(900), 0, 0).is_some());
    assert!(binary_map(&nested(901), 0, 0).is_none());
    assert!(binary_map(&nested(200_000), 0, 0).is_none());
}

proptest! {
    #[test]
    fn binary_vdf_reads_back_and_never_panics_when_cut(
        map in vdf_map(), cut in any::<prop::sample::Index>(), any in vec(any::<u8>(), 0..200),
    ) {
        let (data, want) = vdf(&map);
        prop_assert_eq!(binary_map(&data, 0, 0), Some((want, data.len())));
        let _ = binary_map(&data[..cut.index(data.len())], 0, 0);
        let _ = binary_map(&any, 0, 0);
    }

    #[test]
    fn text_values_read_back(
        pairs in vec(("(?i:name|path|appid|other)", any::<String>()), 0..6), any in "[\"\\\\a \n{}é]{0,40}",
    ) {
        let mut text = "\"AppState\"\n{\n".to_owned();
        for (key, value) in &pairs {
            let value = value.replace('\\', r"\\").replace('"', r#"\""#);
            text += &format!("\t\"{key}\"\t\t\"{value}\"\n");
        }
        let want: Vec<_> =
            pairs.iter().filter(|(k, _)| k.to_lowercase() == "name").map(|(_, v)| v.clone()).collect();
        prop_assert_eq!(values(&(text + "}\n"), "name"), want);
        let _ = values(&any, "a");
    }

    /// The registry is written by whatever runs in the prefix.
    #[test]
    fn a_ubisoft_folder_never_leads_out_of_its_prefix(
        drive in "([a-zA-Z]:|\\PC{0,3})",
        parts in vec(prop_oneof![Just("..".to_owned()), Just(".".to_owned()), "\\PC{0,6}"], 0..6),
        slash in prop::sample::select(vec!["/", "\\"]),
        any in any::<String>(),
    ) {
        let folder = format!("{drive}{slash}{}", parts.join(slash));
        let installs = HashMap::from([("7".to_owned(), folder)]);
        let mut registries = HashMap::from([("/pfx".to_owned(), installs)]);
        let root = shortcut_root("/pfx/drive_c/upc.exe", "uplay://launch/7/0", &mut registries);
        if let Some(root) = root {
            prop_assert!(root.starts_with("/pfx/drive_c") || root.starts_with("/pfx/dosdevices/"), "{}", root);
            prop_assert!(!root.split('/').any(|p| p == ".."), "{}", root);
        }
        let _ = shortcut_root(&any, "", &mut registries);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn a_strange_shortcut_does_not_hide_the_good_ones(
        strange in prop_oneof![
            vdf_map().prop_map(|m| [b"\0y\0", &vdf(&m).0[..]].concat()),
            Just(b"\x01y\0text\0".to_vec()),
            Just(b"\x02y\0\x01\0\0\0".to_vec()),
        ],
        at in 0usize..3, junk in vec(any::<u8>(), 0..60),
        folder in vec(1u8.., 0..12), name in "\\PC{1,12}",
    ) {
        let exe = [b"/g/", &folder[..], b"/a.exe"].concat();
        let good = |id: u8| {
            [b"\0x\0\x02appid\0", &[id, 0, 0, 0][..], b"\x01Exe\0\"", &exe, b"\"\0\x01AppName\0", name.as_bytes(), b"\0\x08"]
                .concat()
        };
        let mut entries = vec![good(1), good(2)];
        entries.insert(at, strange);
        // each entry under a key of its own, as Steam numbers them
        for (i, entry) in entries.iter_mut().enumerate() {
            entry[1] = b'0' + i as u8;
        }
        let data = [b"\0shortcuts\0", &entries.concat()[..], b"\x08\x08"].concat();
        let dir = TempDir::new();
        write(&dir.join("userdata/1/config/shortcuts.vdf"), &junk);
        write(&dir.join("userdata/2/config/shortcuts.vdf"), &data);
        let good = |id| (id, name.clone(), paths::decode(&exe), String::new());
        prop_assert_eq!(shortcuts(&dir.0), [good(1), good(2)]);
    }

    #[test]
    fn damaged_files_of_steam_do_not_hide_a_good_game(
        junk in vec(any::<u8>(), 0..80), cut in any::<prop::sample::Index>(),
    ) {
        let dir = TempDir::new();
        library(&dir.0, 1, "Good", "G", &["amd_fidelityfx_dx12.dll"]);
        let acf = std::fs::read(dir.join("steamapps/appmanifest_1.acf")).unwrap();
        // cut before its installdir, so never a second entry of the same game
        write(&dir.join("steamapps/appmanifest_2.acf"), &acf[..cut.index(acf.len() - 8)]);
        write(&dir.join("steamapps/appmanifest_3.acf"), &junk);
        write(&dir.join("steamapps/libraryfolders.vdf"), &junk);
        write(&dir.join("userdata/1/config/shortcuts.vdf"), &junk);
        prop_assert_eq!(ids(&scan(&dir.0, &HashSet::new())), [1]);
    }

    #[test]
    fn the_signer_is_read_and_a_damaged_dll_never_panics(
        amd in any::<bool>(), (before, after) in (vec(any::<u8>(), 0..40), vec(any::<u8>(), 0..40)),
        pe32_plus in any::<bool>(),
        damage in vec((any::<prop::sample::Index>(), any::<u8>()), 1..6),
        cut in any::<prop::sample::Index>(),
    ) {
        let signer = [&before[..], if amd { AMD_SIGNER } else { b"UBISOFT" }, &after].concat();
        let mut data = pe(Some(&signer), pe32_plus);
        let dir = TempDir::new();
        let file = dir.join("a.dll");
        write(&file, &data);
        prop_assert_eq!(amd_signed(&file), Some(amd));
        write(&file, &data[..cut.index(data.len())]);
        let _ = amd_signed(&file);
        // the fields the reader follows: the PE offset, the magic and the certificates' place
        let fields: Vec<usize> = (0..2).chain(0x3C..0x40).chain(0x80..0x84).chain(0x98..0x9A).chain(0xF8..0x130).collect();
        for (at, byte) in &damage {
            data[fields[at.index(fields.len())]] = *byte;
        }
        write(&file, &data);
        let _ = amd_signed(&file);
    }

    #[test]
    fn lines_read_back_whatever_ends_them(
        want in vec(vec(any::<u8>().prop_filter("a line end", |b| !b"\r\n".contains(b)), 0..12), 0..8),
        end in prop::sample::select(vec!["\n", "\r\n", "\r"]),
    ) {
        let data: Vec<u8> = want.iter().flat_map(|l| [l, end.as_bytes()].concat()).collect();
        let want: Vec<String> = want.iter().map(|l| paths::decode(l)).collect();
        prop_assert_eq!(lines(&data), want);
    }

    #[test]
    fn ubisoft_folders_read_back_between_strange_lines(
        games in prop::collection::hash_map("[0-9]{1,5}", "[^\\pC\"\\x{10000}-\\x{10FFFF}]{0,16}", 0..5),
        junk in vec(any::<u8>(), 0..60),
    ) {
        let mut reg = junk.clone();
        for (id, folder) in &games {
            // as Wine writes it
            let folder: String = folder
                .chars()
                .map(|c| match c {
                    '\\' => r"\\".to_owned(),
                    c if c.is_ascii() => c.to_string(),
                    c => format!("\\x{:04x}", c as u32),
                })
                .collect();
            let game = format!(
                "\n[Software\\\\Ubisoft\\\\Launcher\\\\Installs\\\\{id}] 17\n#time=1\n\"InstallDir\"=\"{folder}\"\n"
            );
            reg.extend(game.bytes());
            reg.extend(&junk);
        }
        let dir = TempDir::new();
        write(&dir.join("system.reg"), &reg);
        prop_assert_eq!(ubisoft_installs(dir.0.to_str().unwrap()), games);
    }
}

#[test]
fn a_file_with_every_kind_of_line_end_has_all_its_lines() {
    assert_eq!(lines(b"a\r\nb\rc\n\xff"), ["a", "b", "c", "\0\u{f7ff}"]);
}
