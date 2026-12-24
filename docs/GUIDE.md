# FSR4 Injector guide

Everything that does not fit in the [README](../README.md). New here? Start with [Installation](../README.md#installation) and [Quick start](../README.md#quick-start).

**Use it:** [Every option](#using-fsr4-injector) · [Troubleshooting](#troubleshooting) · [Updates](#updates)<br>
**Go deeper:** [What was tested](#what-was-tested) · [How it works](#how-it-works) · [Development](#development) · [Credits](#credits)

## Using FSR4 Injector

AMD brought FSR 4.1 to RDNA 3.5 APUs such as the Radeon 890M (Ryzen Z2 Extreme) on Windows in
October 2026. Under Proton the same library loads but quietly falls back to FSR 3, because it
identifies the GPU through Windows driver data that Wine does not have. FSR4 Injector supplies
that one missing answer and manages everything around it.

| Feature | What you get |
|---|---|
| **One-tap setup** | Fetches AMD's FSR 4 library straight from AMD's servers (about 43 MB) and checks it |
| **Per-game switch** | Lists your installed games that use FSR 3.1 or newer, including Windows games added to Steam as non-Steam games, and turns FSR 4 on or off for each |
| **All at once** | **Turn on FSR4 in all games** sets up every compatible offline Steam game; **Turn off FSR4 and restore all games** puts every one back |
| **Launch options your way** | Adds the one launch option it needs, or leaves launch options to you with ready-to-paste text; AMD's watermark on demand |
| **Never fails silently** | After every session it checks that FSR 4 really ran, and tells you when it did not and why; optionally a notification during the game says when it runs |
| **Update aware** | Marks a game for a re-check after a SteamOS or Proton update and says what changed |
| **Clean rollback** | Turning a game off removes exactly what was added and puts its launch options back |
| **Repair** | **Repair FSR4 in all games** re-checks AMD's library and puts the plugin's files back, e.g. after a game update; with **Add launch option automatically** on, also the launch option |
| **Updates** | **About → Check for updates** downloads a newer release from GitHub to your Downloads folder and checks it |

Measured on a Legion Go 2 (Spider-Man Remastered menu, 1920×1200, Quality): FSR 3 13.7 ms,
**FSR 4 Lite 14.1 ms, about 3% slower, with a clearly sharper image**, FSR 4's desktop INT8
model 15.1 ms. One run per variant.

### Supported games and GPUs

| Requirement | Details |
|---|---|
| GPU | One that AMD supports with the Lite model of FSR 4.1.2 on Windows: Radeon 880M/890M (Ryzen Z2 Extreme, Ryzen AI 9 300 and 400) and Ryzen Z2 A. Tested only on the Legion Go 2 (890M). Which hardware needs something else: [Compatibility](../README.md#compatibility) |
| System | SteamOS in Gaming Mode with the newest stable [Decky Loader](https://decky.xyz); Proton 11 or Proton Experimental |
| Games | DirectX 12 games that ship `amd_fidelityfx_dx12.dll`, `amd_fidelityfx_upscaler_dx12.dll` or `amd_fidelityfx_loader_dx12.dll` (FSR 3.1 or newer) |
| Network | Once, to download AMD's library from `drivers.amd.com`; and GitHub for plugin updates (when Decky starts, then once a day; you can turn this off in **About**) |

A non-Steam game is found when its Steam shortcut starts the game's `.exe` and runs it with Proton;
the plugin looks for the FidelityFX DLL in that `.exe`'s folder and below. When two shortcuts reach the
same game (a launcher such as Ubisoft Connect and the game itself), the game goes to the shortcut whose
`.exe` is closest to it; turn FSR 4 on there and start the game from that shortcut. A shortcut that starts
Ubisoft Connect with a game's id (`uplay://launch/…`, as Non Steam Launchers creates them) is matched to that
game through the Windows registry of its Proton prefix. Shortcuts that start a
launcher such as Heroic or Lutris are not listed, and **Turn on FSR4 in all games** skips non-Steam
games (Steam has no store categories for them), so turn them on one by one.

AMD's library only accepts a FidelityFX DLL signed by AMD. A game that ships its own build signed by
someone else (Rayman Legends Retold has one signed by Ubisoft) gets a yellow note: FSR 4 probably won't
work there. **Turn on FSR4 in all games** skips it.

FSR 2, FSR 3.0 and Vulkan games are not supported. The panel shows which model AMD's library
will pick on your GPU. The plugin also starts on GPUs with the regular FSR 4 models (RX 6000, RX 7000,
RX 9000, Strix Halo) and on the Steam Deck, marked **Beta**, but it is not made or tested for them. GPUs
AMD has no model for, such as the Radeon 780M (Z1 Extreme), are refused.

Adding DLLs to a game's folder can get you kicked or banned in online games, so:

- games with anti-cheat files (Easy Anti-Cheat, BattlEye, XIGNCODE, nProtect GameGuard,
  PunkBuster, EQU8) get a red warning under their switch;
- **Turn on FSR4 in all games** skips those games, games Steam lists as online (MMO,
  Cross-Platform Multiplayer, Online PvP or Online Co-op) and games Steam gives no categories
  for. Online games are marked in the lists. The button is shown only when there is a game it would turn on.

You can still turn any of them on one by one, at your own risk.

Games on the same drive as the plugin share one copy of AMD's library (about 82 MB); a game on
another drive, such as an SD card, gets its own copy.

### Main page

<a href="screenshots/overview.png"><img src="screenshots/overview.png" alt="FSR4 Injector in the Quick Access Menu: GPU, AMD library and games" width="360"></a>

The top of the panel shows your GPU, the FSR 4 model AMD's library picks for it and the state of AMD's library.
**Accept and download** fetches the library from AMD's official Adrenalin 26.10.1 package and accepts the
[AMD Software EULA](https://www.amd.com/en/legal/eula/amd-software-eula.html). On a GPU AMD has no model for the
panel does not offer it.

### Games

<a href="screenshots/games.png"><img src="screenshots/games.png" alt="Per-game switches with the result of each game's last session" width="360"></a>

Opening the plugin looks for installed games in the background, at most once a minute; **Rescan library** does it at once.

Turn a game on under **Steam games** or **Non-Steam games**, choose **AMD FSR** as its upscaler and play. After you
quit, the panel shows how the last session went:

| Status | Meaning |
|---|---|
| ✓ FSR4 active | FSR 4 ran when the game last used FSR; the model it used is shown |
| ↻ Re-check needed | SteamOS or Proton changed since FSR 4 last ran; play once to confirm |
| FSR not used last session | The game did not ask for FSR; pick AMD FSR in its graphics settings. If it is already chosen, try Proton 11 or Proton Experimental |
| ⚠ FSR4 not active | It should have run but did not; the reason is shown underneath |
| Not verified yet | The game has not been played since you turned it on |
| Not found | FSR 4 is on, but the game is uninstalled, its drive is not connected, or it no longer has an FSR 3.1 DLL (after an update, for example). **Repair FSR4 in all games** skips it; turn it off if you no longer have it |

To know during the game, turn on **Tell me when FSR4 runs** under **All games**: a short notification
names the FSR 4 model as soon as AMD's library runs it. No notification means the game has not used FSR
yet; whether something went wrong is still told when the game ends.

### Launch options

<a href="screenshots/launch-options.png"><img src="screenshots/launch-options.png" alt="Launch option switches and copy buttons" width="360"></a>

**Add launch option automatically** (on by default) puts `WINEDLLOVERRIDES=amdxc64=n,b` in front of
a game's launch options when you turn it on. Turn it off if you manage launch options yourself:
the plugin then leaves those of the games you turn on alone, and **Copy launch options** copies the text to paste.
Games set up before keep the plugin's option until you turn them off.
A game can have only one `WINEDLLOVERRIDES`: when it already has one (your own overrides, or another
tool such as ReShade or OptiScaler set it up), the plugin adds `amdxc64=n,b` to it, e.g.
`WINEDLLOVERRIDES="dxgi=n,b;amdxc64=n,b"`, and turning FSR 4 off takes out only that entry (your own
`amdxc64` entry or empty `WINEDLLOVERRIDES=` comes back).
With commands before the game (`cd dir && %command%`, `cd dir && gamemoderun %command%`), the option
goes in front of the command that starts the game, so the game gets it, not the first command.
Overrides set outside Steam's launch options (in a wrapper script, with `env WINEDLLOVERRIDES=…` or
in the game's Wine registry) are not visible to the plugin.

With [Decky Launch Options](https://github.com/Rayekkk/DeckyLaunchOptions) installed, **Add to Decky
Launch Options** offers **FSR4 Injector** and **AMD FSR4 watermark** to it, in their own tab, to switch
per game there. Turn off **Add launch option automatically** then; FSR 4 still has to be on in this
plugin, which puts the files in the game. Decky Launch Options merges it with your other
`WINEDLLOVERRIDES` there, but not with one in Steam's launch options: an option that sets it replaces that one.
**Show AMD's FSR4 watermark** also adds `FSR_WATERMARK=1`, so AMD's library draws which FSR 4
model runs; it changes the games whose launch options the plugin set at once. With **Add launch option
automatically** off it can only be turned off, as long as such a game still has it. **Copy launch options + watermark**
copies both.

### About

<a href="screenshots/about.png"><img src="screenshots/about.png" alt="The About page: version, Rayek's store and updates" width="360"></a>

**About** shows the version, author and licenses, and checks for [updates](#updates).

**Use Rayek's store** sets Decky's store channel to Rayek's store (`https://decky.rayek.workers.dev`)
after you confirm, so Decky's **Store** tab lists Rayek's plugins and offers their updates. Plugins from
the official store stay installed, but get no update offers while it is selected; switch back in
**Decky Settings → General → Store channel → Default**.

## Troubleshooting

| What you see | What to do |
|---|---|
| "The AMD DLL refused FSR4 and fell back to FSR3" | Usually a SteamOS or Proton update. Check for a plugin update |
| "FSR4 probably won't work in this game…" or "AMD's FSR4 refused this game's FidelityFX DLL…" | The game ships a FidelityFX DLL not signed by AMD, which AMD's library refuses. The plugin cannot change that |
| "FSR not used last session" although the game uses AMD FSR | Try Proton 11 or Proton Experimental. Hogwarts Legacy, for example, did not work with Proton-GE for [one user](https://github.com/Rayekkk/FSR4Injector/issues/5) |
| "…launch options no longer contain WINEDLLOVERRIDES…" | Another tool rewrote them. Turn on **Add launch option automatically**, then turn the game off and on again, or add the option yourself |
| "The game's launch options have quotes the plugin cannot change safely…" | A quote in them is not closed, `WINEDLLOVERRIDES` mixes quotes, has an unquoted `;` or is unset (`env -u`), `%command%` is inside quotes or follows a shell keyword, a bracket or a quoted word after `&&` or `;` (`if a; then %command%; fi`), or they span several lines. Fix them in the game's properties, or turn off **Add launch option automatically** and add `WINEDLLOVERRIDES=amdxc64=n,b` yourself |
| "Could not delete … the plugin tries again the next time it starts" | The game folder could not be changed when the game was turned off (for example a microSD card that went read-only or is not inserted). The game is off; the plugin still knows the files are its own and removes them when it starts again |
| "FSR4 is off, but its launch option could not be taken out safely…" | You changed the launch options while FSR 4 was on, and the plugin cannot read them safely (an unclosed quote, for example). Open the game's properties and remove `amdxc64=n,b` from them |
| "Steam did not keep the restored launch options…" | The game is off, but Steam still has the old launch options. Open the game's properties and remove `amdxc64=n,b` from them |
| "GPU … is not supported by this plugin version" | The game's copy of the GPU details is missing or from another device. Turn the game off and on again |
| "The game starts through Decky Launch Options: check that FSR4 Injector is on for this game there" | You manage launch options yourself, and Steam's have no `WINEDLLOVERRIDES=amdxc64=n,b`. Turn on **FSR4 Injector** for the game in Decky Launch Options ([how to add it](#launch-options)). If it is on there, the game may have been closed before it started DirectX 12, or a game update or Steam's file check removed the plugin's files: press **Repair FSR4 in all games** |
| "FSR4 Injector's DLL was not loaded in this session" | Shown when it happens twice in a row. The game did not start DirectX 12 (DirectX 11 mode, or closed in its launcher), or a game update or Steam's file check removed the plugin's files: press **Repair FSR4 in all games**. With Decky Launch Options, an option there that sets `WINEDLLOVERRIDES` replaces the plugin's: turn on **FSR4 Injector** for the game there too ([how to add it](#launch-options)) |
| "AMD's FSR4 library is missing or damaged" | Download it again with **Accept and download**, then press **Repair FSR4 in all games** |
| "This AMD DLL version is not recognised" | The plugin needs an update for a newer AMD library |
| "…already exists in the game folder and is not ours" | Another mod uses the same file name; FSR4 Injector leaves it alone |
| Download failed | Read the error and retry; the plugin keeps nothing from a failed download. If it says again that the checksum does not match, AMD changed the package: check for a plugin update |

**Reporting a problem:** include the plugin version, SteamOS version, Proton version, the game
and what the panel says. [CHANGELOG.md](../CHANGELOG.md) lists the changes in each version.

## Updates

Open **About → Check for updates** at the bottom of the plugin. When a newer release is out,
**Update to &lt;version&gt;** checks its ZIP against the SHA-256 GitHub publishes,
saves it to your Downloads folder and opens Decky's install window; confirm it to update. If you closed the window,
**Install &lt;version&gt;** opens it again. Your games stay set up, and the plugin brings their
copy of its DLL up to date at the next start.

**Update channel** says which versions are offered: **Stable**, the default, only full releases; **Beta** also test
versions such as `2.1.0-pre.1` before their full release. Back on **Stable** you keep the installed version until a
newer full release is out.

**Check automatically**, on by default, looks for a new version when Decky starts and then once a day; turn it off to
check only with the button. **Hide update banner** removes the green banner from the main page; updates still show in
**About** and in Decky's plugin list.

### Uninstalling

Press **Turn off FSR4 and restore all games** first. Decky handles an update as uninstall plus install, so
the plugin never removes anything from games on its own. If you skip this, FSR 4 keeps working
in those games, just without the plugin's checks. To clean up by hand, delete `amdxc64.dll`,
`amdxcffx64.dll`, `fsr4injector.gpu` and `fsr4injector.status.json` from the game's folder (next to
its `amd_fidelityfx_*.dll`) and remove `amdxc64=n,b` from `WINEDLLOVERRIDES` (and `FSR_WATERMARK=1`) in its
launch options.

## What was tested

Console: Legion Go 2 (Ryzen Z2 Extreme, Radeon 890M) on SteamOS 3.9.5. I tested FSR4 Injector in Gaming Mode on
Proton 11 and Proton Experimental, with AMD's watermark, deliberate failures, plugin updates and rollbacks.

I saw FSR 4 running in Spider-Man Remastered, Spider-Man 2, Clair Obscur: Expedition 33, Cyberpunk 2077,
Forza Horizon 6 and Hogwarts Legacy.

Version 2.0.0 was also checked on the same console with SteamOS 3.9.10 and Decky Loader 4.0.0:

- installing the ZIP over an earlier build of 2.0.0, with the games set up, their files and the settings unchanged;
- Spider-Man Remastered started twice: FSR 4.1.2 ran with the Lite model, with the notification during the game;
- turning that game off and on in the panel: its files went and came back, and its Decky Launch Options wrapper
  stayed in the launch options;
- the update check on both channels.

Simulated on that console, so not seen in normal use:

- the message about Decky Launch Options after a session without the plugin's DLL: the game was closed right after
  its start, twice in a row. No option there replaced `WINEDLLOVERRIDES`;
- a game folder that was renamed, one the plugin may not look into and an argument removed from the launch options: a
  test folder with a FidelityFX DLL stood in for the game, which was never started.

Not tested by me: non-Steam games, games on an SD card and any other GPU. Users reported it working on
[Strix Halo](https://github.com/Rayekkk/FSR4Injector/issues/5) and with
[Ubisoft Connect games](https://github.com/Rayekkk/FSR4Injector/issues/4) added to Steam.

AMD's library and every file placed in a game folder are checked by SHA-256, and turning a game off restores its
files and launch options. Automated tests run on Linux for every change.

FSR4 Injector changes files in your game folders. It is provided as is, without warranty (see
[LICENSE](../LICENSE)); use it at your own risk.

## How it works

Two files go next to the game's FidelityFX DLL, and `WINEDLLOVERRIDES=amdxc64=n,b` is added in
front of its launch options (without it Wine loads its own builtin `amdxc64` and ignores ours).

| File | What it is |
|---|---|
| `amdxcffx64.dll` | AMD's FSR 4 library (FidelityFX 2.4.0.4370, FSR 4.1.2), unmodified and signed by AMD |
| `amdxc64.dll` | This project's open-source stand-in for AMD's driver extension DLL, based on GE-Proton's |

AMD's library picks its model by asking the Windows kernel driver for the GPU family. Wine has
no answer, so every model is refused and FSR 3 stays. The plugin reads the GPU's real family and
revision from the Linux amdgpu driver (the values RADV reports, e.g. family 150, revision 20 on
the 890M) into `fsr4injector.gpu`, and the shim answers that one question with them. The library
then chooses its model by its own rules, as on Windows: Lite on RDNA 3.5 and Van Gogh APUs, its
RDNA2 model on RX 6000, INT8 on RX 7000 and Strix Halo. Nothing on disk is patched; AMD's
signature stays intact.

AMD's library is not part of the plugin. It ships only inside AMD's 1.7 GB Adrenalin installer,
compressed in a few large LZMA2 blocks. The plugin downloads only the stretch (about 43 MB) from a
recorded restart point shortly before the DLL to its end, checks that stretch against a recorded
SHA-256, decodes it and keeps the DLL only if its SHA-256 matches too. `npm run package` refuses to
build a ZIP that contains any AMD file.

The shim writes `fsr4injector.status.json` next to the game: which model AMD's library
accepted, the Proton it ran under and when. After each session the plugin compares it with the
session's start time and the game's launch options, and remembers the SteamOS and Proton
versions FSR 4 last worked with.

AMD's library is hard-linked into each game on the same drive, so all of them share one copy on
disk (a game on another drive gets a copy), and turning a game off removes only its own link. Files are only ever added. A file of the same name that is not ours stops the install; every
file written is recorded with its SHA-256 and removed only while it still matches. Proton
itself is not modified and nothing is installed system-wide.

## Development

Requires Node.js 24, Rust through rustup (the toolchain and the musl target are pinned in
`backend/rust-toolchain.toml`), Python 3.14 and, for the shim, MinGW-w64 (x86_64). The backend tests
for Linux run in WSL on Windows.

```bash
npm ci --ignore-scripts --no-audit --no-fund
npm run typecheck      # frontend types
npm run test:copies    # the files copied from DeckyKit-RS are its own
npm run test:frontend  # panel regression tests
npm run test:backend   # the panel calls only methods the backend has
npm run test:rust      # backend: format, clippy, tests (Windows and Linux), cargo deny
npm run build          # the frontend and the backend (bin/backend-x86_64)
bash shim/build.sh path/to/amdxcffx64.dll  # build bin/amdxc64.dll and run its self-test
npm run package        # create artifacts/FSR4Injector-<version>.zip and its .sha256
npm run check          # all of the above except the shim
```

The code shared with my other Decky plugins comes from [DeckyKit-RS](https://github.com/Rayekkk/DeckyKit-RS) at one
tag, named in `package.json`, `backend/Cargo.toml` and `.github/workflows/`. `main.py`, `rollup.config.js` and a few
files in `backend/` and `tests/` are its copies.

A release: commit, run `npm run check`, then tag the commit with the version and push the tag. CI makes a draft release
with the ZIP and its `.sha256`; I publish it after testing that ZIP on a device.

Install the result through Decky's **Install Plugin from ZIP**. GitHub Actions runs the backend
tests on Linux, checks the frontend and the built ZIP, and compiles the shim. The
shim self-test runs on Windows against an AMD library you supply, so CI cannot run it. Steam,
Decky and AMD's server are mocked; game sessions still need testing on the handheld
(`tools/device/`). `tests/diff/` compares the backend with the Python one of 1.4.0. `tools/find_recipe.py` makes the download recipe for a new Adrenalin release.

## Credits

- **Etaash Mathamsetty** and [GE-Proton](https://github.com/GloriousEggroll/proton-ge-custom) - the `amdxc64` implementation the shim is based on
- [vkd3d-proton](https://github.com/HansKristian-Work/vkd3d-proton) - the D3D12 extensions the shim queries
- [OptiScaler](https://github.com/optiscaler/OptiScaler) - documenting how FSR 4 picks its model
- [Decky Loader](https://github.com/SteamDeckHomebrew/decky-loader) - the plugin platform

Component licenses are recorded in [NOTICE](../NOTICE).

AMD software is not included and stays under AMD's license.
