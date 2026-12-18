// SPDX-License-Identifier: GPL-3.0-or-later
// Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
//! Game discovery as fsr4_games.py found games (its tests, ported).

use super::*;
use crate::tests::TempDir;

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
    let games = scan(&steam, &HashSet::from(["3000000004".to_owned()]));
    assert_eq!(ids(&games), [3000000001, 3000000004]);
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
        b"\"appid\" \"5\"\n\"name\" \"Caf\xe9\"\n\"installdir\" \"Caf\xe9\"\n",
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
    assert_eq!(found, [(5, "Caf\u{FFFD}", installed), (7, "g", added)]);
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
