# SPDX-License-Identifier: GPL-3.0-or-later
# Additional terms under GPL section 7: see ADDITIONAL-TERMS.md
# Copyright (c) 2026 Rayek

"""Writes backend/src/golden.rs: what the Python plugin (1.x) computes, for the Rust tests to match exactly.

    git archive 1.4.0 | tar -x -C /tmp/fsr4-1.4.0
    python3.14 tests/golden.py /tmp/fsr4-1.4.0 > backend/src/golden.rs

Launch options (with_token, without_token, has_token, the watermark switch) over a corpus of what users, other tools
and Steam leave in them, and the verdicts of session statuses (verdict, session_verdict, running_model).
"""
import calendar
import itertools
import json
import sys

sys.path.insert(0, sys.argv[1])
import fsr4_install as I  # noqa: E402

OPTIONS = [
    "", "%command%", "-dx12", "%command% -dx12", "PROTON_LOG=1 %command%", "  gamemoderun   %command%  -fullscreen ",
    "WINEDLLOVERRIDES=dxgi=n,b %command%", 'WINEDLLOVERRIDES="dxgi=n,b;d3d12=n" %command% -dx12',
    "WINEDLLOVERRIDES='version=n,b' %command%", "WINEDLLOVERRIDES=amdxc64=n,b %command%",
    "WINEDLLOVERRIDES=dxgi,amdxc64=n,b %command%", "WINEDLLOVERRIDES=AMDXC64=n,b", "WINEDLLOVERRIDES=amdxc64=b",
    "FSR_WATERMARK=1 %command%", 'WINEDLLOVERRIDES=" %command%', "WINEDLLOVERRIDES=;;amdxc64=n,b;;dxgi=n;; %command%",
    "WINEDLLOVERRIDES= %command%", 'WINEDLLOVERRIDES="x"y" %command%', "a\x1cb %command%", "żółw %command% ąę",
    "WINEDLLOVERRIDES=amdxc64=n,b FSR_WATERMARK=1 %command%", "DXVK_HUD=1 WINEDLLOVERRIDES=winmm=n,b %command% -x",
    "WINEDLLOVERRIDES=dxgi=n WINEDLLOVERRIDES=d3d11=n %command%", "%command%%command%", "WINEDLLOVERRIDES==",
    "%COMMAND% WINEDLLOVERRIDES=,,=n,b",
]
STARTED = "2026-10-10T10:10:10Z"
T = calendar.timegm((2026, 10, 10, 10, 10, 10))
STATUSES = [
    None, {}, {"ffx_requested": False}, {"ffx_requested": 1, "active": "INT8_LITE", "provider": "4.1.2"},
    {"ffx_requested": True, "active": "FP8", "provider": " 4.1.2* "}, {"ffx_requested": True, "active": "INT8",
                                                                     "provider": 4.1},
    {"ffx_requested": True, "active": "INT8_NAVI2", "provider": "", "started": STARTED},
    {"ffx_requested": True, "active": "INT8_LITE", "provider": None, "started": STARTED},
    {"ffx_requested": True, "active": "INT8_LITE", "provider": "***", "started": "2026-10-10t10:10:15z"},
    {"ffx_requested": True, "active": "INT8_LITE", "started": "2026-02-30T10:10:10Z"},
    {"ffx_requested": True, "active": "INT8_LITE", "started": "2026-1-1T1:1:1Z"},
    {"ffx_requested": True, "active": "INT8_LITE", "started": "2026-10-10T10:10:61Z"},
    {"ffx_requested": True, "active": "INT8_LITE", "started": 5},
    {"ffx_requested": True, "dll_loaded": False}, {"ffx_requested": True, "dll_loaded": True, "gpu": "1002:1681"},
    {"ffx_requested": True, "dll_loaded": True, "family": 0},
    {"ffx_requested": True, "dll_loaded": True, "family": 150, "last_hr": "0x80070057"},
    {"ffx_requested": True, "dll_loaded": True, "family": 150, "last_hr": "0x80070057", "provider": "4.1"},
    {"ffx_requested": True, "dll_loaded": True, "family": 150, "active": "unknown", "started": STARTED},
    {"ffx_requested": True, "dll_loaded": True, "family": 150, "active": "FSR3"},
    {"ffx_requested": True, "dll_loaded": True, "family": 150, "active": None},
    {"ffx_requested": True, "dll_loaded": True, "family": 150, "active": ["INT8"]},
]


def rust(text):
    out = []
    for c in text:
        if c in '\\"':
            out.append("\\" + c)
        elif 32 <= ord(c) < 127:
            out.append(c)
        else:
            out.append(f"\\u{{{ord(c):x}}}")
    return '"' + "".join(out) + '"'


def main():
    print("// Written by tests/golden.py from FSR4Injector 1.4.0 (Python): do not edit.\n")
    print("/// (options, watermark, with_token)\npub const WITH_TOKEN: &[(&str, bool, &str)] = &[")
    for o, w in itertools.product(OPTIONS, (False, True)):
        print(f"    ({rust(o)}, {str(w).lower()}, {rust(I.with_token(o, w))}),")
    print("];\n\n/// (options, has_token)\npub const HAS_TOKEN: &[(&str, bool)] = &[")
    for o in OPTIONS:
        print(f"    ({rust(o)}, {str(I.has_token(o)).lower()}),")
    print("];\n\n/// (current, original, applied, without_token): after enable, untouched or edited since")
    print("pub const WITHOUT_TOKEN: &[(&str, &str, &str, &str)] = &[")
    for o, w in itertools.product(OPTIONS, (False, True)):
        applied = I.with_token(o, w)
        original = " ".join(I._without_ours((o or "").split()))
        for current in (applied, f" {applied} ", applied + " -extra", o, "", "%command%", "FSR_WATERMARK=1"):
            print(f"    ({rust(current)}, {rust(original)}, {rust(applied)}, "
                  f"{rust(I.without_token(current, original, applied))}),")
    print("];\n\n/// (status as JSON, verdict, reason)\npub const VERDICTS: &[(&str, &str, &str)] = &[")
    for s in STATUSES:
        print(f"    ({rust(json.dumps(s))}, {rust(I.verdict(s)[0])}, {rust(I.verdict(s)[1])}),")
    print("];\n\n/// (status as JSON, session start, options, managed, verdict, reason, running model or \"\")")
    print("pub const SESSIONS: &[(&str, f64, &str, bool, &str, &str, &str)] = &[")
    for s, start, o, managed in itertools.product(STATUSES, (T - 6, T + 4, T + 6), ("", "WINEDLLOVERRIDES=amdxc64=n,b"),
                                                  (False, True)):
        v, reason = I.session_verdict(s, start, o, managed)
        running = I.running_model(s, start) or ""
        print(f"    ({rust(json.dumps(s))}, {float(start)!r}, {rust(o)}, {str(managed).lower()}, {rust(v)}, "
              f"{rust(reason)}, {rust(running)}),")
    print("];")


main()
