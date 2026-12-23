# Backend comparison with FSR4 Injector 1.4.0

Each case gives the Python backend of 1.4.0 and the Rust backend the same calls in the same sandbox and compares
their answers, the files they write (bytes and modes, the game folders included) and the programs they run (none).
Run in WSL or Linux, Python 3.14, with `tools/compare/diff.py` of a
DeckyKit-RS checkout next to this repository:

```sh
git archive 1.4.0 | tar -x -C ~/fsr4-1.4.0   # the version in plugin.json set to the Rust build's (2.0.0)
python3.14 tests/diff/fixtures.py            # writes the cases into tests/diff/build/
python3.14 ../DeckyKit-RS/tools/compare/diff.py tests/diff/build/main.json --python ~/fsr4-1.4.0 --rust bin/backend-x86_64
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
  An intended difference: after a session in which our DLL did not load (missed twice in a row, no launch option),
  1.4.0 kept showing the status file of an older session in `get_state`; 2.0.0 answers `failed` with that session's
  reason and keeps it in the game's entry in `manifest.json` (`failed`: `since`, `reason`) until a newer status, a
  session judged without a failure, a turn-off or a turn-on in a folder without our files, as after a game update moved
  the FidelityFX DLL (Repair keeps it, also in a folder that moved with our files).
  Reasons worded differently on purpose: `ran when FSR was last used` (1.4.0: `ran in the last session`); a session
  without FSR also names Proton 11 and Proton Experimental; a missed session also names Repair after a game update; a lost
  launch option names **Add launch option automatically**.
  Not in a case: in a game started through Decky Launch Options (`~/.dlo/run`) the reason of a missed session also
  names an option there that may have replaced `WINEDLLOVERRIDES`, and the one for options without our entry points to
  Decky Launch Options.
  An intended difference: every game has `watermark`, whether the plugin's watermark is in its launch options.
  An intended difference: the game uninstalled since has `missing: true` and a reason that says it was not found;
  1.4.0 kept the reason of its last session.
- `damaged`: a damaged list of games set up without a good copy (every change refused), damaged settings and notice.
- `byhand`: files edited by hand and still whole (another order, keys no version writes, `0100` as an App ID, `1.0`,
  other spaces in the launch options), each kind of change made once: what a change does not touch stays as it was.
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
  An intended difference: 1.4.0 answered the cancelled download as an error (`cancelled`) and kept it in the state;
  2.0.0 answers ok with the download `idle` again.
- `enabled`: the same without turning the games off, so the files left in the game folders are compared. The list of
  games set up holds the time each was turned on: there files are compared by their text with that time left out, and
  the DLLs by the plugin itself (each game is turned on again, which refuses a file whose SHA is not the one recorded).
  An intended difference: the games are turned on again with empty launch options, as if the user had cleared them.
  2.0.0 records them as cleared (`launch_original`), 1.4.0 kept the text from before.

- `fixes`: the 1.4.0 bugs 2.0.0 fixes, so diff.py reports them as differences (with the real download, as
  `download`):
  - `WINEDLLOVERRIDES="dxgi=n,b; d3d11=n,b" %command%` turned on: 1.4.0 split it at the space and answered
    `WINEDLLOVERRIDES=""dxgi=n,b;amdxc64=n,b" d3d11=n,b" %command%` (the `;` falls outside the quotes and ends the
    shell command, so neither the user's overrides nor ours apply); 2.0.0 answers
    `WINEDLLOVERRIDES="dxgi=n,b; d3d11=n,b;amdxc64=n,b" %command%`. Turned off after an edit (`... %command% -x`):
    1.4.0 answered `WINEDLLOVERRIDES="dxgi=n,b d3d11=n,b;amdxc64=n,b" %command% -x` (the user's `;` lost, ours
    kept); 2.0.0 answers `WINEDLLOVERRIDES="dxgi=n,b; d3d11=n,b" %command% -x`.
  - An unclosed quote (`WINEDLLOVERRIDES="dxgi=n,b %command%`): 1.4.0 turned the game on with
    `WINEDLLOVERRIDES=""dxgi=n,b;amdxc64=n,b" %command%`; 2.0.0 refuses before writing anything ("The game's launch
    options have quotes the plugin cannot change safely..."), so that game's files and its entry in the list of
    games set up are missing on the Rust side.
  - A turn-on that fails halfway (a dangling link where `fsr4injector.gpu` goes, after `amdxc64.dll` and
    `amdxcffx64.dll` are written): both answer the same error, but 1.4.0 kept the two files and an entry for the
    game, so it was shown as on; 2.0.0 removes the files written and the entry.
  - Two app ids over one folder (Iota 120 and 121), both turned on, then 120 turned off: 1.4.0 deleted the files and
    the shim's status file the other game still used; 2.0.0 keeps them (and 121's entry records them) until the last
    game using the folder is turned off. A turn-off keeps any file another game set up in the same folder records,
    which also covers manifests of 1.x, where each game recorded the shared files.
  - The user's own copy of the shim already in a game folder (Lambda 130, the same bytes): 1.4.0 recorded it as its
    own and deleted it when the game was turned off; 2.0.0 uses it as it is, never records it and leaves it there.
  - A command list before `%command%`: `cd /tmp && %command%` turned on: 1.4.0 answered
    `WINEDLLOVERRIDES=amdxc64=n,b cd /tmp && %command%` (the variable reaches `cd` only, not the game); 2.0.0 answers
    `cd /tmp && WINEDLLOVERRIDES=amdxc64=n,b %command%`. `cd /tmp && gamemoderun %command%` (Mu 140), a wrapper
    after the operator: 1.4.0 turned it on the same broken way; 2.0.0 answers
    `cd /tmp && WINEDLLOVERRIDES=amdxc64=n,b gamemoderun %command%`.
  - An emptied `WINEDLLOVERRIDES= %command%` (Alpha 100) turned on, then off after an edit
    (`WINEDLLOVERRIDES=amdxc64=n,b %command% -x`): 1.4.0 answered `%command% -x`, dropping the user's empty word;
    2.0.0 answers `WINEDLLOVERRIDES= %command% -x`.

`checked_at` (the time of the update check), `enabled_at`, the bytes done when a download is cancelled and the name of
a `.corrupt-*` copy are left out. The first state before the startup scan ends depends on timing, so each case scans
first. Real games, the shim's status from a running game and the kernel query are checked on the device.

The library in every case also holds a folder whose name is not UTF-8 (with an anti-cheat folder below it) and a
Ubisoft game whose folder Wine wrote with a backslash before a non-ASCII letter. A checkout on a Windows drive (WSL's
`/mnt/c`) stores that name as U+FFFD; the Rust unit tests walk the real bytes.

Known differences from 1.4.0, not in the cases:

- A call with arguments of a wrong type or a wrong number of them (`main` has some; the panel sends none) gets
  `Unexpected error. Details are in the Decky log.` and changes nothing. 1.4.0 named Python's exception class there,
  refused some wrong types in words of its own (`Unknown setting.` for a switch set to `1`) and took others (`200.0`
  or `true` as an App ID, no launch options as empty ones).
- In the list of games set up, a count of missed sessions, a remembered failure or the versions last confirmed that are
  of a wrong kind count as none; 1.4.0 answered some calls with an unexpected error then. A key longer than any App ID
  (above 2^64) is damage, as a key that is no number always was.
- What a change does not touch in the list is written back as it was, so a `"pending": false` typed in by hand stays;
  a count of missed sessions typed in as `1.0` goes on as `2`. Launch options missing from an entry typed in by hand are
  added after `mode`, not before it.
- A setting whose value is no switch has its default, as in 1.4.0. Keys the plugin does not know stay in
  `settings.json` and `env.json` when it writes them; 1.4.0 dropped them.
- Launch options are split as the shell splits them, quotes kept, instead of at every space: a quoted value with
  spaces (`A="1  2"`) keeps its spaces, a single-quoted `WINEDLLOVERRIDES` stays single-quoted, and a value that
  mixes quotes or escapes (`WINEDLLOVERRIDES="a\"b"`) is refused like an unclosed quote. Turning a game off with
  such options leaves them as they are. The watermark switch refuses them with the same message.
- A shell control operator (`;`, `&&`, `||`, `|`, `&`, `(`) outside quotes before `%command%`: ours goes right before
  the command after the last operator, also in front of a wrapper there, when its words are plain (no quotes,
  brackets or shell keyword), else the options are refused like an unclosed quote; an overrides value with such an operator or a redirection outside quotes
  (`WINEDLLOVERRIDES=a;b`) is refused too (1.4.0 split it at `;` and joined it back in quotes).
- Words are split at spaces and tabs only, as the shell splits them: a newline, another control character or a
  non-ASCII space outside quotes is refused like an unclosed quote (1.4.0 split there and joined the words with a
  space, which changed the command), and so is `%command%` inside another word (`sh -c '... %command%'`) or twice,
  and a word before `%command%` that names `WINEDLLOVERRIDES` without assigning it (`env -u WINEDLLOVERRIDES`).
- Only a `WINEDLLOVERRIDES` before `%command%` is the game's environment, and of several the last one: ours goes
  there (1.4.0 used the first one anywhere), one after `%command%` is left as the game's argument, and only the
  effective one counts as having our entry when a session is judged. Options without `%command%` are the game's
  arguments: they go after `WINEDLLOVERRIDES=amdxc64=n,b %command%` as they are (1.4.0 merged an overrides word
  among them), and a token among them does not count.
- The launch options kept to give back are the user's text as typed (1.4.0 kept them split and joined, with an
  overrides word rewritten); only our own entry left by an earlier install is taken out. When options edited since
  are turned off, an overrides word without our entry stays as typed, and the one ours went into gets back the
  user's own `amdxc64` entries and stays even when empty. Arguments (`-dx12`) removed while the game was on stay
  removed; 1.4.0 gave them back when no other word was left.
- A failed turn-on removes only the files it created: a file that was already there with the same bytes (the user's
  copy of AMD's library, another game's in a shared folder) stays. When a game update moved the FidelityFX DLL to a
  folder without our files, the old files are gone before the writes, so the failed game is left without an entry and
  the answer carries its launch options without ours, as turning off does. A game whose folder moved with our files
  keeps its entry, which names the new folder.
- A game folder that moved with our files in it (renamed, another library, a card mounted elsewhere): turning the game
  off deletes them there, and turning it on again (Repair) goes on with them as ours; 1.4.0 left them behind when the
  game was turned off. A file that cannot be read there stays recorded.
- A game moved or uninstalled since the last scan and then turned on: 1.4.0 made its old folder again, put the files
  there and answered ok; 2.0.0 walks the library once more and uses the folder the game is in now, or answers "Game not
  found; rescan the library.".
- A dangling link with the name of a FidelityFX DLL: 1.4.0 took it for the game's DLL; 2.0.0 goes on to the game's next
  one, or does not list the game.
- A dangling link named `amdxcffx64.dll` in the game folder: 1.4.0 replaced it with the library and deleted that when
  the game was turned off; 2.0.0 refuses to turn the game on, as it does for a link in place of the other two files.
- A file with one of our names that cannot be read in the game folder (no permission, a disk error, a folder of that
  name) while a game is turned on: 1.4.0 answered "Unexpected error (<class>)..."; 2.0.0 answers "could not read
  <file> in the game folder (<reason>)". Both change nothing.
- A file of ours that cannot be read (no permission, a disk error) while a game is turned off: 1.4.0 answered it in
  `kept`, as one the user changed, and forgot it; 2.0.0 answers it in `stuck`, keeps it in the list of games set up
  and deletes it at a later start. A folder or a link put in its place is still `kept`.
- Saving the list of games set up fails while a game is turned on: 1.4.0 answered "could not write to the game
  folder (...)" and kept the files written; 2.0.0 answers "could not save the plugin's list of games set up (...)" and
  removes them. A game that was already on keeps its entry as it was. The files about to be written are recorded
  before the first write, so a crash in between leaves files a turn-off removes.
- Saving the list fails while a game is turned off: 1.4.0 answered the raw error without launch options; 2.0.0 saves
  before deleting, still deletes and answers the error with the launch options to give back.
- A game folder whose spelling changed between scans (a link, `/.`) is the same folder: its files stay recorded.

- A FidelityFX DLL in a folder whose path is not UTF-8: 1.4.0 listed the game with `\udcXX` escapes in its folder
  and then failed to save the list of games set up when it was turned on; the Rust backend turns it on
  and keeps each of those bytes in the list as NUL and a private-use character (`backend/src/paths.rs`). A UTF-8 path
  is written as 1.4.0 wrote it, whatever is in it.
- A quote or backslash in a value of Steam's text files (`appmanifest_*.acf`, `libraryfolders.vdf`), written there as
  `\"` and `\\`: 1.4.0 paired the quotes after a `\"` wrongly and did not list a game with one in its title, and showed
  a backslash in a title doubled; 2.0.0 lists the game and shows the title as it is.
- A library walk that fails keeps the games found before and answers `scan_games` as an unexpected error, as 1.4.0.
  After a failure at the start of the plugin the next `scan_games` walks the library again.
