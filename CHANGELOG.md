# Changelog

All notable changes to FSR4 Injector, newest first.

## [2.0.1] - 2026-12-25

### 🔧 Changed

- **Memory:** the plugin takes about 25 MB less on Decky Loader 4.0.0.

## [2.0.0] - 2026-12-24

### ✨ Added

- **Updates:** **Update channel** in About, Stable or Beta. Beta also offers test versions before their full release.

### 🔧 Changed

**Panel**

- The message of an unexpected error no longer names an internal error type.
- When the plugin's DLL was not loaded in a game started through Decky Launch Options, the message says what to check
  there.
- On a GPU that AMD's FSR 4 has no model for, or without an AMD GPU, the panel no longer asks to download AMD's library.
- **Show AMD's FSR4 watermark** stays on, and can be turned off, while a game set up by the plugin still has it, also
  when **Add launch option automatically** is off. It looked off then, but stayed in the games set up before.
- **Turn on FSR4 in all games** also skips games marked "FSR4 probably won't work in this game", says that it skips
  non-Steam games, as it always did, and is shown only when there is a game it would turn on.
- Opening the plugin looks for new and removed games in the background, at most once a minute, so **Rescan library** is
  seldom needed.
- A game with FSR 4 on that is uninstalled, on a drive that is not connected or without its FSR 3.1 DLL is listed with
  its name from Steam and says so, instead of "App 1234567" and the advice to start it. **Repair FSR4 in all games** skips it.
- When the plugin's DLL was not loaded, the message also says to press **Repair FSR4 in all games** after a game update.
- **Repair FSR4 in all games** and the message about a lost launch option say that the option is put back only with
  **Add launch option automatically** on.
- When AMD's file does not match its checksum, the message says to try once more and then to look for a plugin update.
- "FSR not used last session" also says what to try when AMD FSR is already chosen: Proton 11 or Proton Experimental.
- A game with FSR 4 active says it "ran when FSR was last used" instead of "in the last session", which was not true
  after a session that started without the plugin's DLL.

**Plugin**

- The license is GPL-3.0-or-later with additional terms instead of BSD 3-Clause; older versions keep theirs.
- The backend is a native program instead of Python. Games already set up, their launch options and the settings stay as
  they were.

**Performance**

- Turning a game on or off no longer reads AMD's 82 MB library every time: a copy is checked once after Decky starts and
  again when it changes. **Repair FSR4 in all games** also checks the plugin's own copy again.

### 🐛 Fixed

**Games**

- A game with a quotation mark in its title is no longer missing from the list, and one unusual entry in Steam's list of
  non-Steam games no longer hides all of them.
- A game that Steam's own file names only "appid_588650" (Dead Cells) is shown with its folder's name.
- Turning FSR 4 on that fails halfway (a full SD card, a power loss) no longer leaves the game shown as on with part of
  its files.
- After a game's folder moved (an update, another library, an SD card), turning FSR 4 on or off and **Repair FSR4 in all
  games** use the new folder; they used to work in the old one and report success.
- A game whose folder moved with FSR 4 on is no longer reported as "FSR4 not active" while FSR 4 runs in it.
- Turning FSR 4 off no longer deletes files that were in the game folder before, such as your own copy of AMD's library.
- Two games that share one folder keep the files and the session status until the last of them is turned off, also when
  an older version set them up.
- A file that turning FSR 4 off cannot delete (a read-only folder, an SD card that is out) is no longer forgotten: the
  message says so, and the plugin removes it at a later start.
- **Turn off FSR4 and restore all games** no longer counts a game as restored when one of its files could not be
  deleted or its launch options could not be given back.
- After a session in which FSR 4 did not load, the panel shows "FSR4 not active" with the reason instead of
  "FSR4 active" from an earlier session.
- A full disk no longer stops the plugin from starting, hides the result of a session or keeps the launch options from
  being given back when FSR 4 is turned off.
- An error saving the plugin's own list of games or reading a file in the game folder is named as such, instead of an
  error of the game folder or "Unexpected error".
- A broken link in place of a game's FidelityFX DLL no longer counts as that DLL, and one named `amdxcffx64.dll`, which a
  mod manager can leave, is no longer replaced.
- What an interrupted copy left behind, up to 82 MB for each copy of AMD's library, is removed when the plugin starts.

**Panel**

- Opened again while all games are turned on, turned off or repaired, the panel shows the progress and every result, and
  its switches wait for the end.
- When the panel cannot read the current state after it was opened before, it says so and why, instead of showing old
  data as current.
- A switch whose change failed goes back to where it was; it used to stay where it was pressed until the panel was
  opened again.
- **Rescan library** no longer counts games it did not find.
- **Cancel** also works while AMD's library is being unpacked, and brings back the download button instead of reporting a
  failure.
- A download of AMD's library that fails because the plugin's backend stopped no longer stays on "Downloading from
  AMD…": the download button comes back with the reason.
- Answering the question of **Use Rayek's store** no longer closes About, and an error of the change is shown there.
- When the setting of **Show AMD's FSR4 watermark** cannot be saved (a full disk), the games' launch options are left
  alone and the reason shows only under that switch, not under every game.

**Launch options**

- Launch options you added while FSR 4 was on (`mangohud`, for example) are no longer lost when you turn it off after
  **Repair FSR4 in all games** or after switching AMD's watermark, also when 1.4.0 did the repair.
- Turning FSR 4 off gives launch options back exactly as you typed them; when you changed them meanwhile, only
  `amdxc64=n,b` goes.
- When Steam does not keep the launch options given back, or `amdxc64=n,b` cannot be taken out of them safely, turning
  FSR 4 off says so instead of reporting the game as restored.
- With **Add launch option automatically** off, spaces at the start and end of a game's launch options stay too.
- When Steam does not return the launch options after a game, the plugin no longer says its entry is missing from them.
- Launch options with quotes, several `WINEDLLOVERRIDES` or commands before `%command%` get `amdxc64=n,b` in the right
  place, or are left alone with a message when that is not safe.

**Plugin**

- A Steam client without the game start and end event no longer stops the plugin from loading.

## [1.4.0] - 2026-12-08

The plugin finds its own updates and installs them through Decky; Repair, the watermark and session checks are fixed.

### ✨ Added

- **Updates:** a new version is found by itself (when Decky starts, then once a day) and shown in a green banner at
  the top of the plugin.
- **Updates:** Decky's own update badge and **Update** button appear for the plugin, whichever store is selected.

### 🔧 Changed

- **Updates:** **Update to &lt;version&gt;** downloads the release and opens Decky's install window; no more installing
  the ZIP by hand.
- **Performance:** the shim looks up AMD's library functions once instead of on every frame.

### 🐛 Fixed

**Games**

- **Repair** after a game update that moved its FidelityFX DLL now tracks the new folder and cleans the old one, so
  turning FSR 4 off later leaves nothing behind.
- Changing the watermark goes on with the other games when Steam does not answer for one of them.
- Opening the panel while the library is still being scanned no longer starts a second scan.

**Status**

- A game that was already running when the plugin loaded is no longer judged on an old status file.

**Plugin**

- Restarting or updating Decky no longer sometimes leaves the plugin stuck for 5 seconds until Decky kills it.

## [1.3.0] - 2026-12-04

The panel tells you up front when FSR 4 probably won't work in a game, and why it failed after a session.

### ✨ Added
- **Games:** A yellow note says FSR 4 probably won't work when a game's FidelityFX DLL is not signed by AMD (such
  as Ubisoft's own build in Rayman Legends Retold).

### 🐛 Fixed
- **Games:** Turning FSR 4 on again in a game that already has it no longer leaves `.fsr4i-tmp` files in its folder.
- **Status:** A game whose FidelityFX DLL is not signed by AMD (such as Ubisoft's own build) is now reported as
  failed with that reason, not as "not known yet".

## [1.2.1] - 2026-11-05

Ubisoft games from Non Steam Launchers are listed under their own names, which 1.2.0 did not do.

### 🐛 Fixed
- **Games:** A shortcut that starts Ubisoft Connect with a game's id (`uplay://launch/…`, as Non Steam
  Launchers creates them) now gets that game, found through the Windows registry of its Proton prefix. If
  FSR 4 is on for the **Ubisoft Connect** entry, turn it off, press **Rescan library** and turn it on for
  the game.

## [1.2.0] - 2026-11-03

A notification during the game when FSR 4 runs, as a lighter check than AMD's watermark.

### ✨ Added
- **Status:** **Tell me when FSR4 runs** (under **All games**, off by default) shows a short notification
  during the game as soon as AMD's library runs FSR 4, with its model. Problems are still told when the
  game ends.

### 🐛 Fixed
- **Games:** A game with its own non-Steam shortcut is no longer listed under its launcher's shortcut (for
  example Ubisoft Connect, whose games sit in its folder), so FSR 4 works when you start the game's
  shortcut. A launcher shortcut that already has FSR 4 on keeps its game until you turn it off.

## [1.1.0] - 2026-10-30

Non-Steam games, a Repair button and an About page. Updating from 1.0.0 keeps your games set up: **Check
for updates** downloads the new ZIP, which you install the same way as before.

### ✨ Added
**Games**
- Windows games added to Steam with "Add a Non-Steam Game" and run with Proton are found too, from the
  folder of the shortcut's `.exe`. They have their own list, **Non-Steam games**, under **Steam games**.

**Repair**
- Re-checks AMD's library and puts the plugin's files and launch option back in every game that has
  FSR 4 on, for example after a game update or Steam's file check.
- If AMD's library itself is damaged or missing, it tells you to download it again first.

**Decky Launch Options**
- With [Decky Launch Options](https://github.com/Rayekkk/DeckyLaunchOptions) installed, **Add to Decky
  Launch Options** offers the FSR4 launch option and AMD's watermark to it, to switch per game there.

**About**
- **Use Rayek's store** makes Rayek's store Decky's store channel after you confirm, so Decky's Store
  tab lists Rayek's plugins and offers their updates.

### 🔧 Changed

**Panel**
- The About and Updates sections moved to an About page, opened from the last row of the panel; Updates
  is at the bottom of that page.
- When the plugin cannot start, the panel says "FSR4 Injector unavailable" with a Try again button, and
  you can still check for updates below it.
- When turning FSR 4 on or off, a setting or a rescan fails, the reason now also stays under that control
  until it next succeeds, not only in a message.
- An untested GPU gets its own "Beta" row; download sizes are in MB; an empty game list says what to do.

**Updates**
- A downloaded update shows its folder as `~/Downloads/…`, and the update texts match the other plugins
  (for example "Checking GitHub…").

**Launch options**
- Games that already set `WINEDLLOVERRIDES` (your own overrides, or another tool such as ReShade
  or OptiScaler) no longer refuse FSR 4; the plugin adds `amdxc64=n,b` to that variable.
- Turning FSR 4 off takes out only the plugin's own entry from `WINEDLLOVERRIDES`.

**Games**
- Games on the same drive share one copy of AMD's library instead of 82 MB each.

**Status**
- "DLL was not loaded" is shown only when it happens in two sessions in a row, so closing a game in its
  launcher no longer raises a warning.

### 🐛 Fixed

**AMD download**
- An unexpected error no longer leaves the panel stuck on "Downloading from AMD"; you can try
  again at once.
- It fetches exactly the part of AMD's package it needs (about 43 MB, which the progress now
  counts) and checks it before decoding.
- A slow connection gets up to 30 minutes, and Cancel stops the download at once.

**Launch options**
- After turning a game on, the plugin checks what Steam actually kept. If Steam did not keep the
  new launch options you are told, and turning FSR 4 off still restores your own options exactly.

**Settings**
- A switch that cannot be saved (for example on a full disk) stays as it was and says why, instead of
  looking changed until the next restart.
- Two switches changed in quick succession are both kept; before, the second could undo the first.

**Watermark**
- A game whose launch options could not be updated for the watermark is named in a message instead
  of being skipped silently.

**Game list**
- A damaged list of games set up is restored from its backup copy. If that is impossible, the panel
  says so and no game can be changed, instead of forgetting which files are the plugin's.

**Updates**
- "Check for updates" says when no release has been published yet instead of "Up to date", and a
  second download at the same time is refused.
- Updates are saved to your Downloads folder as the desktop names it in your language (for example
  `~/Pobrane`), instead of always `~/Downloads`.

**Files**
- Files written to game folders and the plugin's settings are flushed to disk, so a power loss cannot
  leave half a file.

**Errors**
- Error messages no longer show file paths.

**Status**
- The plugin's status file is written as UTF-8 whatever the system language, so a Proton folder with
  non-English letters no longer confuses the check after a Proton update.

## [1.0.0] - 2026-10-25

### ✨ Added

**Plugin**
- First release.

**Install**
- Install from the release ZIP: in Decky Settings turn on **Developer mode**, then choose
  **Developer → Install Plugin from ZIP** and select `FSR4Injector-1.0.0.zip`.

**AMD download**
- **Accept and download** fetches AMD's FSR 4 library from AMD's official driver package (about
  43 MB).

**Games**
- Turn FSR 4 on per game under **Games with FSR 3.1+**; in the game, choose **AMD FSR** as the upscaler.

**Status**
- After you quit the game, the panel shows "FSR4 active", or a notification says what went wrong.
