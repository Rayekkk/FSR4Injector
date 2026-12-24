<p><img src="docs/banner.png" alt="FSR4 Injector: FSR 4.1 for RDNA 3.5 handhelds" width="100%"></p>

<div align="center">

[![Release](https://img.shields.io/github/v/release/Rayekkk/FSR4Injector?label=release&style=flat-square&logoColor=white&logo=github&color=C2410C)](https://github.com/Rayekkk/FSR4Injector/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/Rayekkk/FSR4Injector/total?label=downloads&style=flat-square&logoColor=white&color=15803D&logo=data%3Aimage%2Fsvg%2Bxml%3Bbase64%2CPHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCAyNCAyNCIgZmlsbD0iI2ZmZiI%2BPHBhdGggZD0iTTkgMmg2djhoNWwtOCA4LTgtOGg1ek0zIDIwaDE4djJIM3oiLz48L3N2Zz4%3D)](https://github.com/Rayekkk/FSR4Injector/releases)
[![Last commit](https://img.shields.io/github/last-commit/Rayekkk/FSR4Injector?label=last%20commit&style=flat-square&logoColor=white&logo=git&color=0969DA)](https://github.com/Rayekkk/FSR4Injector/commits/main)
[![License](https://img.shields.io/github/license/Rayekkk/FSR4Injector?label=license&style=flat-square&logoColor=white&logo=opensourceinitiative&color=9A6700)](LICENSE)<br>
[![Tested on](https://img.shields.io/badge/tested_on-Legion_Go_2-6E40C9?style=flat-square&logoColor=white&logo=lenovo)](#requirements)
[![SteamOS 3.9.5 or newer](https://img.shields.io/badge/SteamOS-3.9.5%2B-0E7490?style=flat-square&logoColor=white&logo=steam)](#requirements)

**AMD's official FSR 4.1 upscaler on RDNA 3.5 handhelds with SteamOS.** Turn it on per game, in games that already use FSR 3.1 or newer. FSR4 Injector uses AMD's own, unmodified library, checks that it really ran and can undo every change. No OptiScaler.

[Features](#features) · [Requirements](#requirements) · [Compatibility](#compatibility) · [Installation](#installation) · [Quick start](#quick-start) · [Common problems](#common-problems) · [Documentation](#documentation)

</div>

<table>
<tr>
<td align="center" width="33%"><a href="docs/screenshots/overview.png"><img src="docs/screenshots/overview.png" alt="FSR4 Injector main page with the GPU, the AMD library and games"></a><br><a href="docs/GUIDE.md#main-page">Main page</a></td>
<td align="center" width="33%"><a href="docs/screenshots/games.png"><img src="docs/screenshots/games.png" alt="Switches for each game with the result of its last session"></a><br><a href="docs/GUIDE.md#games">Games</a></td>
<td align="center" width="33%"><a href="docs/screenshots/launch-options.png"><img src="docs/screenshots/launch-options.png" alt="Launch option switches and copy buttons"></a><br><a href="docs/GUIDE.md#launch-options">Launch options</a></td>
</tr>
</table>

## Features

| Feature | What you can do |
|---|---|
| **[AMD's library](docs/GUIDE.md#main-page)** | Download AMD's own, unmodified FSR 4 library (about 43 MB) with **Accept and download**, and see your GPU and the FSR 4 model it gets |
| **[FSR 4 per game](docs/GUIDE.md#games)** | Turn FSR 4 on for each installed game with FSR 3.1 or newer, Steam and non-Steam. **Turn on FSR4 in all games** sets up every compatible offline Steam game at once |
| **[The Lite model](docs/GUIDE.md#using-fsr4-injector)** | About 3% slower than FSR 3 in my measurement, with a clearly sharper image |
| **[Check after every session](docs/GUIDE.md#games)** | See whether FSR 4 really ran, and the reason when it did not. After a SteamOS or Proton update a game is marked for a re-check |
| **[Notification in the game](docs/GUIDE.md#games)** | Optional: a short message names the FSR 4 model as soon as it runs |
| **[Launch options](docs/GUIDE.md#launch-options)** | Let the plugin add its launch option next to your own ones, or copy the text and paste it yourself. AMD's watermark and [Decky Launch Options](https://github.com/Rayekkk/DeckyLaunchOptions) are supported |
| **[Repair](docs/GUIDE.md#troubleshooting)** | Put the files back after a game update with **Repair FSR4 in all games**, and the launch option too when the plugin adds it |
| **[Clean removal](docs/GUIDE.md#uninstalling)** | Turning a game off removes only what was added and puts its launch options back |
| **[Updates](docs/GUIDE.md#updates)** | Get new versions through **About → Check for updates**, checked against the SHA-256 GitHub publishes |

Everything is in one panel in the Quick Access Menu. Games you do not turn on are left alone.

**Safety:** every file placed in a game folder is recorded with its SHA-256 and removed only while it still matches.
A file of the same name that is not the plugin's stops the install. Uninstalling the plugin does not restore games by
itself: press **Turn off FSR4 and restore all games** first.

> [!WARNING]
> Files added to a game's folder can get you banned in online games. FSR4 Injector shows a red warning under games with anti-cheat.

## Requirements

| Requirement | Details |
|---|---|
| **GPU** | One that gets the Lite model of FSR 4.1.2 from AMD on Windows, such as the Radeon 890M and 880M. Tested on the **Legion Go 2**. See [Compatibility](#compatibility) |
| **System** | SteamOS in Gaming Mode, tested on 3.9.5 and 3.9.10 |
| **Plugin loader** | The newest stable [Decky Loader](https://decky.xyz), tested on 4.0.0 |
| **Proton** | Proton 11 or Proton Experimental |
| **Games** | DirectX 12 games with FSR 3.1 or newer. FSR 2, FSR 3.0 and Vulkan games do not work |

Not checked by me: non-Steam games, games on an SD card and other devices than the Legion Go 2.

## Compatibility

FSR4 Injector does one thing: it brings the **Lite model of FSR 4.1.2** to SteamOS until SteamOS has it on its own. It works
only where AMD supports that model on Windows. It does not unlock FSR 4 on other GPUs and bypasses no checks.

| Your hardware | Use FSR4 Injector? |
|---|---|
| **Legion Go 2** (Ryzen Z2 Extreme, Radeon 890M) | ✅ Yes, tested |
| Other hardware with the Lite model: Ryzen AI Z2 Extreme, Ryzen AI 9 300 and 400 (Radeon 880M / 890M), Ryzen Z2 A | ⚠️ Should work, not tested by me |
| Radeon RX 7000 and RX 9000 | ➖ Not needed: [Proton Experimental already runs the regular FSR 4](https://github.com/Rayekkk/FSR4Injector/issues/1) with `FSR4_UPGRADE=1 %command%` |
| Radeon RX 6000, Ryzen AI Max (Strix Halo) | ➖ Not made for them: they use the regular FSR 4, not Lite ¹ |
| Steam Deck | ❌ Not supported here. Someone made a fork for it: [FSR4Injector-Deck](https://github.com/XenoSlug/FSR4Injector-Deck) ² |
| Anything AMD has no FSR 4 for, such as the Radeon 780M (Ryzen Z1 Extreme) | ❌ No. Try [OptiScaler](https://github.com/optiscaler/OptiScaler) instead |

¹ A user reported it working on [Strix Halo](https://github.com/Rayekkk/FSR4Injector/issues/5).
² A separate project, not made or tested by me.

AMD's own list of supported hardware is on [GPUOpen](https://gpuopen.com/amd-fsr-upscaling/), where Lite is called "Lightweight INT8".
Only DirectX 12 games with FSR 3.1 or newer work. A user reported [Ubisoft Connect games](https://github.com/Rayekkk/FSR4Injector/issues/4) added to Steam working; shortcuts that start Heroic or Lutris are not listed.

Every condition, model and check: [Supported games and GPUs in the guide](docs/GUIDE.md#supported-games-and-gpus).

## Installation

### From Rayek's store (recommended)

1. In Gaming Mode, open **Quick Access Menu → Decky → Settings → General**.
2. Set **Store channel** to **Custom** and paste this address:

   ```
   https://decky.rayek.workers.dev
   ```

3. Open Decky's **Store** tab and install **FSR4 Injector**.

Plugins from the official store stay installed, but get no update offers while this channel is selected. To go back, set **Store channel** to **Default**.

### From a ZIP file

1. Download `FSR4Injector-<version>.zip` from [Releases](https://github.com/Rayekkk/FSR4Injector/releases/latest).
2. In **Decky → Settings → General**, turn on **Developer mode**.
3. Open **Developer**, choose **Install Plugin from ZIP** and select the file.

### Updating and uninstalling

- **Update:** open **About → Check for updates** and choose **Update to &lt;version&gt;**. Nothing is installed without your confirmation. Your games stay set up.
- **Uninstall:** press **Turn off FSR4 and restore all games** first, then remove the plugin in **Decky Settings → Plugins**.

## Quick start

1. Open **FSR4 Injector** and press **Accept and download**. This gets the FSR 4 library (about 43 MB) from AMD and accepts the [AMD Software EULA](https://www.amd.com/en/legal/eula/amd-software-eula.html).
2. Turn on a game under **Steam games**.
3. Start the game and choose **AMD FSR** as its upscaler.
4. Quit the game. The panel shows **✓ FSR4 active**, or the reason why it did not run.

## Common problems

| What you see | What to do |
|---|---|
| "FSR not used last session" | Choose **AMD FSR** in the game's graphics settings. If it is already chosen, try Proton 11 or Proton Experimental |
| "The AMD DLL refused FSR4 and fell back to FSR3" | Usually a SteamOS or Proton update. Check for a plugin update |
| "FSR4 probably won't work in this game…" | The game's own FSR file is not signed by AMD. The plugin cannot change that |
| "FSR4 Injector's DLL was not loaded in this session" | Start the game in DirectX 12 mode. After a game update, press **Repair FSR4 in all games** |

More answers are in the [full guide](docs/GUIDE.md#troubleshooting). Still stuck? [Open an issue](https://github.com/Rayekkk/FSR4Injector/issues) with the game, what the panel says, and your device, SteamOS, Proton and plugin versions.

## Documentation

- [Guide](docs/GUIDE.md): every option on the [main page](docs/GUIDE.md#main-page), [games and their status](docs/GUIDE.md#games), [launch options](docs/GUIDE.md#launch-options) and [About](docs/GUIDE.md#about)
- [Supported games and GPUs](docs/GUIDE.md#supported-games-and-gpus): models, non-Steam games, anti-cheat and online games
- [Troubleshooting](docs/GUIDE.md#troubleshooting) and [what was tested](docs/GUIDE.md#what-was-tested)
- [How it works](docs/GUIDE.md#how-it-works): the two files in a game's folder, how the GPU is reported and how AMD's library is downloaded
- [Updates](docs/GUIDE.md#updates), [uninstalling](docs/GUIDE.md#uninstalling), [changelog](CHANGELOG.md)
- [Building from source](docs/GUIDE.md#development)

## AI disclosure

Most of this code was written by AI. What I tested, and what I haven't, is listed under [Requirements](#requirements), and every release is in the [changelog](CHANGELOG.md). I'm an IT engineer, I know what this code does, and I run it on my own hardware. Bugs are on me, not the AI.

## About this project

Released under [GPL-3.0-or-later](LICENSE) with [additional terms](ADDITIONAL-TERMS.md); `bin/amdxc64.dll` and `shim/` are [LGPL-2.1 or later](shim/COPYING.LIB). The logo and banner are covered by neither, see [NOTICE](NOTICE), which also lists the licenses of other code. Thanks to Etaash Mathamsetty and GE-Proton for the original `amdxc64`, and to the other [people and projects](docs/GUIDE.md#credits) it builds on. Not affiliated with AMD or Valve.
