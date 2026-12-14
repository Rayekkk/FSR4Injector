# Backend comparison with FSR4 Injector 1.4.0

Each case gives the Python backend of 1.4.0 and the Rust backend the same calls in the same sandbox and compares
their answers, the files they write (bytes and modes, the game folders included) and the programs they run (none).
Run in WSL or Linux, Python 3.14, with DeckyReloaded's `tests/compat/diff.py`:

```sh
git archive 1.4.0 | tar -x -C ~/fsr4-1.4.0   # the version in plugin.json set to the Rust build's (2.0.0)
python3.14 tests/diff/fixtures.py            # writes the cases into tests/diff/build/
python3.14 diff.py tests/diff/build/main.json --python ~/fsr4-1.4.0 --rust bin/backend-x86_64
```

`fixtures.py` is where the cases are written down. The list of games set up names absolute paths, so the cases name
diff.py's sandbox for the user who runs `fixtures.py` (`/tmp/drl-diff-<uid>`). diff.py gives the Rust side only its
program, so the case points `DECKY_PLUGIN_DIR` at a copy of the plugin's `plugin.json` and `bin/amdxc64.dll` in the
sandbox's home. `/dev/dri`, `/sys/class/drm` and `/etc/os-release` are stand-ins for the Legion Go 2's Radeon 890M and
SteamOS 3.9.5; the render node is a plain file, so the kernel query fails and the GPU comes from the known table on
both sides (the query itself is checked on the device).

- `main`: games set up by 1.4.0 (an older shim to refresh at start, a hands-off game whose shim the user edited, a game
  uninstalled since, a non-Steam shortcut), every method with default, missing and extra arguments and wrong types,
  settings, the SteamOS notice, the watermark, launch options Steam did not keep, sessions judged (FSR 4 ran, missed
  twice in a row, no launch option, started before the backend), refusals, games turned off, update checks, unload.
- `damaged`: a damaged list of games set up without a good copy (every change refused), damaged settings and notice.
- `recovered`: the list comes back from its last good copy.
- `nogpu`: no AMD GPU and no SteamOS (WSL as it is).
- `leftovers`: temp files 1.x left after an interrupted copy or link (`<dll>.fsr4i-tmp` and
  `amdxcffx64.dll.<12 hex>.fsr4i-tmp`) in a game set up and in a game found, next to a link and a folder with such a
  name and to names that only look alike; a game turned off. An intended difference: 1.4.0 keeps the temp files,
  2.0.0 removes them (regular files with exactly those names, never a link or a folder) after its startup scan and
  when a game is turned on or off, so diff.py reports them as missing on the Rust side. Every other file is the same.
- `download`: the real download of AMD's library from drivers.amd.com (needs the network, ~43 MiB per side): cancelled
  once, then whole; every game turned on (launch options managed or left to the user, the watermark, another tool's
  overrides, a foreign `amdxc64.dll`, a game on the SD card, a game folder that is a link, a shortcut) and off again.
- `enabled`: the same without turning the games off, so the files left in the game folders are compared. The list of
  games set up holds the time each was turned on: there files are compared by their text with that time left out, and
  the DLLs by the plugin itself (each game is turned on again, which refuses a file whose SHA is not the one recorded).

`checked_at` (the time of the update check), `enabled_at`, the bytes done when a download is cancelled and the name of
a `.corrupt-*` copy are left out. The first state before the startup scan ends depends on timing, so each case scans
first. Real games, the shim's status from a running game and the kernel query are checked on the device.

The library in every case also holds a folder whose name is not UTF-8 (with an anti-cheat folder below it) and a
Ubisoft game whose folder Wine wrote with a backslash before a non-ASCII letter. A checkout on a Windows drive (WSL's
`/mnt/c`) stores that name as U+FFFD; the Rust unit tests walk the real bytes.

Known differences from 1.4.0, not in the cases:

- A FidelityFX DLL in a folder whose path is not UTF-8: 1.4.0 listed the game with `\udcXX` escapes in its folder
  and then failed to save the list of games set up when it was turned on; the Rust backend leaves the game out (JSON
  cannot carry such a name). Folders with such names are still walked, so an anti-cheat folder below them is seen as
  before.
- A library walk that fails keeps the games found before and answers `scan_games` as an unexpected error, as 1.4.0;
  the error is `PanicException` (a bug in the walk) instead of Python's own exception class.
