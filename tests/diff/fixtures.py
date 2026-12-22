# SPDX-License-Identifier: GPL-3.0-or-later
# Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
# Copyright (c) 2026 Rayek

"""Writes the cases of tests/diff (see README.md) into tests/diff/build/: each case's JSON and its home folder.

    python3.14 tests/diff/fixtures.py

The manifest of games set up names absolute paths, so the fixtures name diff.py's sandbox (/tmp/drl-diff-<uid>) of
the user who runs this. The Rust backend gets its plugin folder (plugin.json, bin/amdxc64.dll) through
DECKY_PLUGIN_DIR, inside the sandbox's home: diff.py gives it only the program.
"""

import hashlib
import json
import os
import shutil
import struct
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
BUILD = HERE / "build"
SANDBOX = Path(tempfile.gettempdir()) / f"drl-diff-{os.getuid()}"
HOME = SANDBOX / "home"
NAME = "FSR4 Injector"
STEAM = ".local/share/Steam"
SHIM = (REPO / "bin" / "amdxc64.dll").read_bytes()
GPU = b"5390 150 20\n"
APPLIED = "WINEDLLOVERRIDES=amdxc64=n,b %command% -dx12"
FUTURE, PAST = "2099-01-01T00:00:00Z", "2020-01-01T00:00:00Z"


def sha(data):
    return hashlib.sha256(data).hexdigest()


def write(path, data=b"x", mode=None):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data if isinstance(data, bytes) else data.encode())
    if mode is not None:
        path.chmod(mode)


def pe(signer):
    """A FidelityFX DLL's head: PE32+ with its certificates naming signer."""
    data = bytearray(0x200)
    data[:2], data[0x3C:0x40], data[0x80:0x84] = b"MZ", (0x80).to_bytes(4, "little"), b"PE\0\0"
    opt = 0x80 + 24
    data[opt:opt + 2] = b"\x0b\x02"
    blob = b"\x30\x82 certificates O=" + signer
    cert = opt + 112 + 32
    data[cert:cert + 8] = len(data).to_bytes(4, "little") + len(blob).to_bytes(4, "little")
    return bytes(data + blob)


def acf(steam, appid, name, installdir):
    write(steam / "steamapps" / f"appmanifest_{appid}.acf",
          f'"AppState"\n{{\n\t"appid"\t\t"{appid}"\n\t"name"\t\t"{name}"\n\t"installdir"\t\t"{installdir}"\n}}\n')


def shortcuts(path, entries):
    data = b"\x00shortcuts\0"
    for i, entry in enumerate(entries):
        data += b"\x00" + str(i).encode() + b"\0"
        for key, value in entry.items():
            if key == "appid":
                data += b"\x02appid\0" + struct.pack("<I", value)
            else:
                data += b"\x01" + key.encode() + b"\0" + value.encode() + b"\0"
        data += b"\x08"
    write(path, data + b"\x08\x08")


def library(home):
    """A Steam library with games that take FSR 4 and some that do not, and two shortcuts."""
    steam = home / STEAM
    write(steam / "steamapps/libraryfolders.vdf",
          f'"libraryfolders"\n{{\n"0"\n{{\n"path"\t\t"{HOME / STEAM}"\n}}\n"1"\n{{\n"path"\t\t"{HOME / "sd"}"\n}}\n}}\n')
    common = steam / "steamapps/common"
    acf(steam, 100, "Alpha", "Alpha")
    write(common / "Alpha/alpha.exe")
    write(common / "Alpha/bin/amd_fidelityfx_dx12.dll", pe(b"Advanced Micro Devices, Inc."))
    acf(steam, 200, "Beta Online", "Beta")
    write(common / "Beta/AMD_FidelityFX_Upscaler_DX12.dll", pe(b"Advanced Micro Devices, Inc."))
    write(common / "Beta/EasyAntiCheat/EasyAntiCheat_x64.dll")
    acf(steam, 300, "gamma by Ubisoft", "Gamma")
    write(common / "Gamma/amd_fidelityfx_loader_dx12.dll", pe(b"UBISOFT ENTERTAINMENT INC."))
    acf(steam, 400, "Delta", "Delta")
    write(common / "Delta/amd_fidelityfx_dx12.dll")
    write(common / "Delta/amdxc64.dll", b"another tool's amdxc64")
    acf(steam, 600, "Zeta (no FSR 3.1)", "Zeta")
    write(common / "Zeta/zeta.exe")
    acf(steam, 700, "Escape", "../..")
    # a game moved to the SD card's library, and one whose folder is a link to another drive
    acf(home / "sd", 500, "Epsilon", "Epsilon")
    write(home / "sd/steamapps/common/Epsilon/Game/amd_fidelityfx_dx12.dll")
    acf(steam, 800, "Eta", "Eta")
    write(home / "drive/Eta/amd_fidelityfx_dx12.dll")
    (common / "Eta").symlink_to(HOME / "drive/Eta")
    write(home / "drive/Witcher/bin/witcher3.exe")
    write(home / "drive/Witcher/bin/amd_fidelityfx_dx12.dll")
    # an anti-cheat folder below a folder whose name is not UTF-8 (a checkout on a Windows drive stores U+FFFD instead)
    acf(steam, 900, "Theta", "Theta")
    write(common / "Theta/amd_fidelityfx_dx12.dll")
    write(common / "Theta" / os.fsdecode(b"\xffdata") / "EasyAntiCheat/x")
    # a Ubisoft game whose folder Wine wrote with a backslash before a non-ASCII letter
    write(home / "pfx/drive_c/Ubisoft/upc.exe")
    write(home / "pfx/drive_c/Games/\u00e9Kappa/amd_fidelityfx_dx12.dll")
    write(home / "pfx/system.reg", '[Software\\\\Uplay Install 77] 1\n"InstallDir"="C:\\\\Games\\\\\\\u00e9Kappa"\n')
    shortcuts(steam / "userdata/1/config/shortcuts.vdf", [
        {"appid": 3000000001, "AppName": "The Witcher 3", "Exe": f'"{HOME / "drive/Witcher/bin/witcher3.exe"}"',
         "LaunchOptions": "-skip"},
        {"appid": 3000000002, "AppName": "Heroic", "Exe": '"/usr/bin/heroic"'},
        {"appid": 3000000003, "AppName": "Kappa", "Exe": f'"{HOME / "pfx/drive_c/Ubisoft/upc.exe"}"',
         "LaunchOptions": "uplay://launch/77/0"},
    ])
    # the plugin's own files, for the Rust side
    write(home / "plugin/plugin.json", json.dumps({"name": NAME, "version": "2.0.0"}))
    write(home / "plugin/bin/amdxc64.dll", SHIM, 0o644)


def gpu(base):
    """The Legion Go 2's Radeon 890M as sysfs shows it; the render node is a plain file, so the kernel query fails
    and the known table answers (the query itself is tested on the device)."""
    write(base / "dri/renderD128", b"")
    write(base / "drm/renderD128/device/vendor", "0x1002\n")
    write(base / "drm/renderD128/device/device", "0x150e\n")
    write(base / "os-release", 'NAME="SteamOS"\nVERSION_ID=3.9.5\nBUILD_ID="20261023.100"\n')


def status(target, started, **fields):
    write(target / "fsr4injector.status.json", json.dumps({"started": started, **fields}))


def settings(home):
    return home / "homebrew/settings" / NAME


def case(name, home_name, steps, mounts=True, **extra):
    data = {"name": NAME, "home": f"{home_name}/home",
            "env": {"DECKY_PLUGIN_DIR": str(HOME / "plugin")}, "steps": steps,
            "ignore_keys": ["checked_at", "enabled_at"], **extra}
    if mounts:
        data["mounts"] = {"/dev/dri": f"{home_name}/dri", "/sys/class/drm": f"{home_name}/drm",
                          "/etc/os-release": f"{home_name}/os-release"}
    (BUILD / f"{name}.json").write_text(json.dumps(data, indent=1) + "\n")


def call(name, *args):
    return {"call": name, "args": list(args)}


def main_case():
    """Games set up by 1.4.0 (an old shim to refresh, a hands-off game, a game uninstalled since, a shortcut), every
    method with wrong and extra arguments, sessions judged, games turned off."""
    base = BUILD / "main"
    home = base / "home"
    library(home)
    gpu(base)
    common = home / STEAM / "steamapps/common"
    old_shim, amd = b"amdxc64 of an older plugin", b"AMD's library, a stand-in"
    alpha, beta, witcher = common / "Alpha/bin", common / "Beta", home / "drive/Witcher/bin"
    for name, data in (("amdxc64.dll", old_shim), ("amdxcffx64.dll", amd), ("fsr4injector.gpu", GPU)):
        write(alpha / name, data, 0o644)
    write(beta / "amdxc64.dll", b"edited by the user", 0o644)
    write(beta / "amdxcffx64.dll", amd, 0o644)
    write(witcher / "amdxc64.dll", SHIM, 0o644)
    write(home / "proton/version", "1760000000 proton-11.0-2e\n")
    status(alpha, FUTURE, ffx_requested=True, dll_loaded=True,
           family=150, active="INT8_LITE", provider="4.1.2", compat_tool=str(HOME / "proton"), shim="1.4.0")
    status(beta, PAST, ffx_requested=True)
    status(witcher, PAST, ffx_requested=True)
    alpha_dir = str(HOME / STEAM / "steamapps/common/Alpha/bin")
    manifest = {
        "100": {"target_dir": alpha_dir, "files": {"amdxc64.dll": sha(old_shim), "amdxcffx64.dll": sha(amd),
                                                   "fsr4injector.gpu": sha(GPU)},
                "launch_original": "-dx12", "mode": "native", "launch_applied": APPLIED,
                "enabled_at": "2026-12-01T10:00:00Z"},
        "0200": {"target_dir": str(HOME / STEAM / "steamapps/common/Beta"),
                 "files": {"amdxc64.dll": sha(SHIM), "amdxcffx64.dll": sha(amd)}, "launch_original": "",
                 "enabled_at": "2026-12-01T10:00:00Z", "missed": 0},
        "777": {"target_dir": str(HOME / "gone"), "files": {"amdxc64.dll": sha(SHIM)}, "launch_original": "",
                "launch_applied": "WINEDLLOVERRIDES=amdxc64=n,b %command%"},
        "3000000001": {"target_dir": str(HOME / "drive/Witcher/bin"), "files": {"amdxc64.dll": sha(SHIM)},
                       "launch_original": "-skip", "launch_applied": "WINEDLLOVERRIDES=amdxc64=n,b %command% -skip",
                       "missed": 1},
    }
    write(settings(home) / "manifest.json", json.dumps(manifest, indent=1) + "\n", 0o600)
    write(settings(home) / "settings.json", json.dumps({"watermark": "yes", "session_toast": True}), 0o600)
    write(settings(home) / "env.json", json.dumps({"steamos": "3.9.4 (20261001.1)"}), 0o600)
    with_wm = "WINEDLLOVERRIDES=amdxc64=n,b FSR_WATERMARK=1 %command% -dx12"
    case("main", "main", [
        call("scan_games"),
        call("get_state"),
        {"parallel": [call("get_state"), call("download_progress"), call("get_state")]},
        call("get_state", 1),
        call("set_setting", "nope", True), call("set_setting", "watermark", 1), call("set_setting", ["watermark"], True),
        call("set_setting", "watermark"), call("set_setting", "watermark", True),
        call("startup_notice"), call("startup_notice"),
        call("apply_watermark", 100, APPLIED), call("apply_watermark", 200, "x"), call("apply_watermark", "100", ""),
        call("apply_watermark", [1], ""), call("apply_watermark", 777, ""),
        call("apply_watermark", 999, None),
        call("launch_options_saved", 100, with_wm), call("launch_options_saved", 100, f"  {with_wm} -x  "),
        call("launch_options_saved", 999, "x"), call("launch_options_saved", 100, 5),
        call("launch_options_saved", 200, ""),
        call("session_started", 100), call("session_check", 100), call("session_ended", 100, with_wm),
        call("session_started", 3000000001), call("session_check", 3000000001),
        call("session_ended", 3000000001, "WINEDLLOVERRIDES=amdxc64=n,b %command% -skip"),
        call("session_started", 200), call("session_ended", 200), call("session_check", 200.0),
        call("session_ended", 100), call("session_started", "100"), call("session_ended", 999),
        call("session_started", True), call("session_check", [1]), call("session_ended", 100, "", 1),
        call("enable_game", 100, ""), call("enable_game", 999, ""), call("enable_game"),
        call("enable_game", 1, 2, 3),
        call("verify_library"), call("cancel_download"), call("download_progress"),
        call("get_state"),
        call("disable_game", 200, "my own"), call("disable_game", 777, ""), call("disable_game", 999, 5),
        call("disable_game", [1], ""), call("disable_game", 100, with_wm),
        call("disable_game", 3000000001, "PROTON_LOG=1 WINEDLLOVERRIDES=amdxc64=n,b %command% -skip"),
        call("set_setting", "session_toast", False), call("get_state"),
        call("check_for_updates"), call("perform_update", "1.0.0"), call("perform_update"),
        {"lifecycle": "unload"}, {"lifecycle": "uninstall"},
    ])


def damaged_case():
    """A manifest that is damaged without a good copy blocks every change; damaged settings give the defaults."""
    base = BUILD / "damaged"
    home = base / "home"
    library(home)
    gpu(base)
    write(settings(home) / "manifest.json", '{"100": {"target_dir": 5}}', 0o600)
    write(settings(home) / "settings.json", "{not json", 0o600)
    write(settings(home) / "env.json", "[]", 0o600)
    case("damaged", "damaged", [
        call("scan_games"), call("get_state"),
        call("enable_game", 100, ""), call("disable_game", 100, ""), call("apply_watermark", 100, ""),
        call("session_started", 100), call("session_ended", 100), call("startup_notice"),
        call("set_setting", "auto_launch_options", False), call("get_state"),
    ], ignore=[r"\d{8}T\d{6}Z-[0-9a-f]{6}"])


def byhand_case():
    """Files edited by hand, still whole: another order and layout, keys no version writes, App IDs with zeros,
    a switch as 0 or 1, a whole number as 1.0, launch options with other spaces. Whatever is not changed stays."""
    base = BUILD / "byhand"
    home = base / "home"
    library(home)
    gpu(base)
    alpha, beta = home / STEAM / "steamapps/common/Alpha/bin", home / STEAM / "steamapps/common/Beta"
    write(alpha / "amdxc64.dll", b"amdxc64 of an older plugin", 0o644)
    write(beta / "amdxc64.dll", SHIM, 0o644)
    status(alpha, FUTURE, ffx_requested=1, dll_loaded=True, family=150, active="INT8", provider=4.1, gpu=5390)
    manifest = {
        "0100": {"note": "mine", "launch_applied": "WINEDLLOVERRIDES=amdxc64=n,b  %command%", "pending": False,
                 "launch_original": " -dx12  -x ", "missed": 1.0, "verified": {"steamos": "3.9.4", "later": [1]},
                 "files": {"amdxc64.dll": sha(b"amdxc64 of an older plugin"), "notes.txt": "0" * 64},
                 "target_dir": str(HOME / STEAM / "steamapps/common/Alpha/bin") + "/"},
        "200": {"target_dir": str(HOME / STEAM / "steamapps/common/Beta"), "files": {"amdxc64.dll": sha(SHIM)},
                "launch_original": "a  b", "launch_applied": None, "later": {"a": 1}},
    }
    write(settings(home) / "manifest.json", json.dumps(manifest), 0o600)
    write(settings(home) / "settings.json",
          '{"later": [1], "watermark": true,\n\n "auto_launch_options": false}', 0o600)
    write(settings(home) / "env.json", '{"later": 1, "steamos": "3.9.4 (1)"}', 0o600)
    case("byhand", "byhand", [
        call("scan_games"), call("get_state"), call("startup_notice"),
        call("set_setting", "session_toast", True),
        call("session_started", 100), call("session_check", 100), call("session_ended", 100, ""),
        call("session_started", 200), call("session_ended", 200, "a  b"),
        call("apply_watermark", 100, "WINEDLLOVERRIDES=amdxc64=n,b  %command%"), call("apply_watermark", 200, "a  b"),
        call("launch_options_saved", 100, "WINEDLLOVERRIDES=amdxc64=n,b FSR_WATERMARK=1 %command%"),
        call("get_state"), call("disable_game", 200, "a  b"), call("get_state"),
    ])


def recovered_case():
    """A damaged manifest comes back from its last good copy; a second shortcut to the same files is left out."""
    base = BUILD / "recovered"
    home = base / "home"
    library(home)
    gpu(base)
    good = {"100": {"target_dir": str(HOME / STEAM / "steamapps/common/Alpha/bin"), "files": {},
                    "launch_original": "", "launch_applied": None}}
    write(settings(home) / "manifest.json", "{]", 0o600)
    write(settings(home) / "manifest.json.last-good", json.dumps(good, indent=1) + "\n", 0o600)
    case("recovered", "recovered", [
        call("scan_games"), call("get_state"), call("disable_game", 100, "a"), call("get_state"),
    ], ignore=[r"\d{8}T\d{6}Z-[0-9a-f]{6}"])


def leftovers_case():
    """Temp files 1.x left in game folders after an interrupted copy or link: 1.4.0 keeps them, 2.0.0 removes them
    after its startup scan (an intended difference, README.md). Only our own temp names that are regular files go;
    a link or a folder with such a name, and other names, stay."""
    base = BUILD / "leftovers"
    home = base / "home"
    library(home)
    gpu(base)
    common = home / STEAM / "steamapps/common"
    alpha, delta = common / "Alpha/bin", common / "Delta"
    amd = b"AMD's library, a stand-in"
    for name, data in (("amdxc64.dll", SHIM), ("amdxcffx64.dll", amd), ("fsr4injector.gpu", GPU)):
        write(alpha / name, data, 0o644)
    for name in ("amdxcffx64.dll.0123456789ab.fsr4i-tmp", "amdxcffx64.dll.fsr4i-tmp", "amdxc64.dll.fsr4i-tmp",
                 "fsr4injector.gpu.fsr4i-tmp"):
        write(alpha / name, amd, 0o644)
    write(delta / "amdxcffx64.dll.ba9876543210.fsr4i-tmp", amd, 0o644)  # a game found, not set up
    write(delta / "notes.fsr4i-tmp", b"not ours", 0o644)
    write(delta / "amdxcffx64.dll.0123456789AB.fsr4i-tmp", b"not our name", 0o644)
    (delta / "amdxc64.dll.fsr4i-tmp").mkdir()
    (delta / "amdxcffx64.dll.000000000000.fsr4i-tmp").symlink_to(HOME / "drive/Eta/amd_fidelityfx_dx12.dll")
    manifest = {"100": {"target_dir": str(HOME / STEAM / "steamapps/common/Alpha/bin"),
                        "files": {"amdxc64.dll": sha(SHIM), "amdxcffx64.dll": sha(amd), "fsr4injector.gpu": sha(GPU)},
                        "launch_original": "-dx12", "mode": "native", "launch_applied": APPLIED}}
    write(settings(home) / "manifest.json", json.dumps(manifest, indent=1) + "\n", 0o600)
    case("leftovers", "leftovers", [
        call("scan_games"), call("get_state"), call("disable_game", 100, APPLIED), call("get_state"),
    ])


def nogpu_case():
    """No AMD GPU (WSL's own render node) and no SteamOS: the GPU is null and nothing is noticed."""
    base = BUILD / "nogpu"
    library(base / "home")
    case("nogpu", "nogpu", [call("scan_games"), call("get_state"), call("startup_notice")], mounts=False)


def download_case(name="download", turn_off=True):
    """The real download from AMD (cancelled once, then whole), every game turned on in its own way and off again;
    `enabled` stops before turning them off, so the files left in the game folders are compared too."""
    base = BUILD / name
    home = base / "home"
    library(home)
    gpu(base)
    write(home / STEAM / "steamapps/common/Alpha/bin/fsr4injector.status.json", "{}")
    steps = [
        call("scan_games"),
        call("enable_game", 100, "-dx12"),
        {"parallel": [call("download_dll"), call("cancel_download")]},
        call("download_dll"),
        call("download_progress"),
        call("enable_game", 100, "-dx12"), call("launch_options_saved", 100, "WINEDLLOVERRIDES=amdxc64=n,b %command% -dx12"),
        call("enable_game", 100, "WINEDLLOVERRIDES=amdxc64=n,b %command% -dx12"),
        call("enable_game", 400, ""),
        call("set_setting", "watermark", True),
        call("enable_game", 200, 'WINEDLLOVERRIDES="dxgi=n,b;d3d12=n" %command%'),
        call("enable_game", 300, ""),
        call("set_setting", "auto_launch_options", False),
        call("enable_game", 500, "  -x  "), call("enable_game", 800, ""),
        call("set_setting", "auto_launch_options", True),
        call("enable_game", 3000000001, "-skip"),
        call("apply_watermark", 100, "WINEDLLOVERRIDES=amdxc64=n,b %command% -dx12"),
        call("verify_library"), call("get_state"),
    ]
    off = [
        call("disable_game", 100, "WINEDLLOVERRIDES=amdxc64=n,b FSR_WATERMARK=1 %command% -dx12"),
        call("disable_game", 200, 'WINEDLLOVERRIDES="dxgi=n,b;d3d12=n;amdxc64=n,b" FSR_WATERMARK=1 %command%'),
        call("disable_game", 500, "-x"), call("disable_game", 800, ""),
        call("disable_game", 3000000001, "WINEDLLOVERRIDES=amdxc64=n,b FSR_WATERMARK=1 %command% -skip"),
        call("get_state"),
    ]
    if turn_off:
        case(name, name, steps + off, ignore_keys=["checked_at", "enabled_at", "done"])
        return
    # The manifest holds the time each game was turned on, so here files are compared by their text with that time
    # left out, and the DLLs (no text) by the plugin itself: turning a game on again refuses a file whose SHA is not
    # the one recorded, which the manifest's text shows.
    again = [call("enable_game", appid, "") for appid in (100, 200, 500, 800, 3000000001)]
    case(name, name, steps + again + [call("get_state")], ignore=[r"\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ"],
         ignore_keys=["checked_at", "enabled_at", "done", "sha256"])


def fixes_case():
    """The 1.4.0 bugs 2.0.0 fixes (README.md): quoted WINEDLLOVERRIDES with a space turned on and off, an unclosed
    quote, a turn-on that fails halfway (a dangling link where the GPU file goes) in a game folder, two app ids over
    one folder, the user's own copy of a file we write, an emptied WINEDLLOVERRIDES turned off after an edit, and a
    command list before %command%."""
    base = BUILD / "fixes"
    home = base / "home"
    library(home)
    gpu(base)
    (home / "drive/Eta/fsr4injector.gpu").symlink_to(HOME / "nowhere")
    steam = home / STEAM
    common = steam / "steamapps/common"
    for appid, name, folder in ((120, "Iota", "Iota"), (121, "Iota Demo", "Iota"), (130, "Lambda", "Lambda"),
                                (140, "Mu", "Mu")):
        acf(steam, appid, name, folder)
        write(common / folder / "amd_fidelityfx_dx12.dll", pe(b"Advanced Micro Devices, Inc."))
    status(common / "Iota", PAST, ffx_requested=True)
    write(common / "Lambda/amdxc64.dll", SHIM, 0o644)  # the user's own copy of the shim
    case("fixes", "fixes", [
        call("scan_games"), call("download_dll"), call("download_progress"),
        call("enable_game", 100, 'WINEDLLOVERRIDES="dxgi=n,b; d3d11=n,b" %command%'),
        call("enable_game", 500, 'WINEDLLOVERRIDES="dxgi=n,b %command%'),
        call("disable_game", 100, 'WINEDLLOVERRIDES="dxgi=n,b; d3d11=n,b;amdxc64=n,b" %command% -x'),
        call("enable_game", 800, ""),
        call("enable_game", 120, ""), call("enable_game", 121, ""),
        call("disable_game", 120, "WINEDLLOVERRIDES=amdxc64=n,b %command%"),
        call("enable_game", 130, ""), call("disable_game", 130, "WINEDLLOVERRIDES=amdxc64=n,b %command%"),
        call("enable_game", 100, "WINEDLLOVERRIDES= %command%"),
        call("disable_game", 100, "WINEDLLOVERRIDES=amdxc64=n,b %command% -x"),
        call("enable_game", 100, "cd /tmp && %command%"),
        call("enable_game", 140, "cd /tmp && gamemoderun %command%"),
        call("get_state"),
    ], ignore_keys=["checked_at", "enabled_at", "done"])


def main():
    shutil.rmtree(BUILD, ignore_errors=True)
    BUILD.mkdir()
    for make in (main_case, damaged_case, byhand_case, recovered_case, nogpu_case, leftovers_case, download_case):
        make()
    download_case("enabled", turn_off=False)
    fixes_case()
    print(f"cases in {BUILD} for the sandbox {SANDBOX}")


main()
