<div align="center">

<img src="docs/icon.png" width="96" alt="Browline's icon: browline glasses on a dark tile">

# Browline

**A light island for Windows 11, styled like a pair of browline glasses. Your music, search, tools and quick settings, one glance up.**

by **Sharvan**

[![Latest release](https://img.shields.io/github/v/release/sharvan-m/Browline?color=F6A93B)](https://github.com/sharvan-m/Browline/releases/latest)
[![Licence: MIT](https://img.shields.io/badge/licence-MIT-blue)](LICENSE)
![Windows 11 x64](https://img.shields.io/badge/Windows%2011-x64-0078D4)
![Written in Rust](https://img.shields.io/badge/written%20in-Rust-B7410E)

[**Download Browline-Setup.exe**](https://github.com/sharvan-m/Browline/releases/latest/download/Browline-Setup.exe)
· [Portable zip](https://github.com/sharvan-m/Browline/releases/latest/download/Browline-portable-x64.zip)
· [All releases](https://github.com/sharvan-m/Browline/releases)

![Browline open on the Listen tab](docs/pictures/hero.png)

</div>

Browline is a small notch at the top of your screen with a pair of browline
glasses on it. Point at it and it opens, with your tabs in a dock along the
bottom. Move away and it gets out of your way.

![The closed notch](docs/pictures/closed.png)

- **Clear.** Near-black glass: what is behind it shows through, softly blurred.
  Choose how much in **Settings, Look, Transparency**.
- **Light.** One file of about 3 MB, with no web view.
- **Private.** No account, no tracking. Your data stays in one folder on your PC.
- **Up to date.** New versions go in by themselves while you are away.
- **Quiet.** On the desktop you see all of it. Open a window and it slides away
  to a thin line at the top of the screen; point at the line and it comes back. It hides in fullscreen, and starts with
  Windows only if you ask it to.

## Contents

[Install](#install) · [Features](#features) · [Keys](#keys) ·
[Claude usage](#claude-usage-on-the-notch) · [Updates](#updates) · [Privacy](#privacy) ·
[Build](#build-from-source) · [Known limits](#known-limits) · [Licence](#licence)

## Install

**With the setup**

1. Download [Browline-Setup.exe](https://github.com/sharvan-m/Browline/releases/latest/download/Browline-Setup.exe) and open it.
2. Windows may say "Windows protected your PC", because the file isn't signed
   with a paid certificate. If you trust this project, click **More info**, then
   **Run anyway**.
3. Click **Install**. It needs no administrator.

**Portable:** unzip
[Browline-portable-x64.zip](https://github.com/sharvan-m/Browline/releases/latest/download/Browline-portable-x64.zip)
anywhere and open `browline.exe`.

**Check your download** against `SHA256SUMS.txt` in the release:

```powershell
Get-FileHash .\Browline-Setup.exe -Algorithm SHA256
```

**Update:** Browline does it by itself (see [Updates](#updates)). From version
0.2.0 or older, download the newer setup once and run it; your settings stay.

**Uninstall:** Windows Settings, Apps, Installed apps, Browline.

## Features

These eight tabs are on at first:

| | |
|---|---|
| **Listen**: what plays on your PC, with a seek bar, volume and optional synced lyrics. Click the song to go to its tab or player. Several at once? Pick one from the list.<br>![Listen tab](docs/pictures/music.png) | **Find**: apps, settings and files, and it does things for you (see below).<br>![Find tab](docs/pictures/search.png) |
| **Make**: area and full screenshots, text copied straight from the screen, and a converter for pictures, sound, video and documents.<br>![Make tab](docs/pictures/tools.png) | **Watch**: how busy your PC is, in plain words, and which apps use the most. Click a number for its graph, or ✕ to close an app.<br>![Watch tab](docs/pictures/taskmgr.png) |
| **Paste**: what you copied, with pictures side by side, to paste, pin, search or drag out.<br>![Paste tab](docs/pictures/clipboard.png) | **Adjust**: volume, brightness, Wi-Fi, Bluetooth and more. Scroll over the volume or the brightness to change it.<br>![Adjust tab](docs/pictures/controls.png) |
| **Glance**: the weather, free space on your drives and a timer. Click the hours for the whole weather page.<br>![Glance tab](docs/pictures/weather.png) | **Keep**: drag files onto the notch, go to another folder or app, and drag them out again.<br>![Keep tab](docs/pictures/shelf.png) |
| **Do**: tasks with days, typed as you say them. Off at first.<br>![Do tab](docs/pictures/todo.png) | **Plan**: the month, your day and reminders. Off at first.<br>![Plan tab](docs/pictures/calendar.png) |

Jot (notes), Decorate (wallpapers) and Look back (screen time) are in
**Settings, Notch, Tabs** as well.

### Small messages

The notch tells you, for a moment, when something was **copied** (only that it was
text, an image or a file, never what), when a **screenshot** was saved, when
**headphones** connect and when the **charger** goes in or out, with how full the
battery is and how long still. Numbers show only when Windows knows them. Each
message has its switch in **Settings, Notch, Popups**.

### Type it, and it is done

| In Find, type | and it |
|---|---|
| `focus 25` or `focus 1h30` | starts a focus session; the glasses on the notch fill as it passes |
| `10 km in miles`, `72 f to c`, `12*7+3` | works it out, ready to copy |
| `ask why is the sky blue` | opens ChatGPT with it, in your browser |
| `todo pay rent friday`, `note …` | adds a task or a note, if those tabs are on |
| `shot`, `copy text`, `lock` | takes a screenshot, copies words from the screen, locks the PC |
| `open brave and spotify, volume 30` | does it all, in that order |
| `night light on`, `brightness 60`, `mute` | changes it, with a click to undo |
| `at 10 pm turn on night light` | does it once; the second row makes it every day |
| `when headphones connect, open spotify` | keeps it as a **habit** |

Browline shows the sentence it understood before anything happens, forgives slips,
and offers its two best guesses when it isn't sure. Sleep, restart, shut down,
closing an app and Wi-Fi off always ask first and can't be habits. All of it runs
on your PC with fixed rules in plain English: no AI, no microphone, nothing sent.
See, pause and remove your habits in **Settings, Habits**.

![The glasses during a focus session](docs/pictures/focus.png)

With **Settings, Notch, Lenses as gauges** on, the left lens shows the memory in
use and the right one the battery.

The notch can show the **time**, beside the glasses or instead of them
(**Settings, Notch, When nothing is playing**), in one of five styles
(**Settings, Look, Clock style**). A running timer and unread notifications
show beside them. Browline also tells you when the PC's **memory is nearly
full**, and which app uses the most of it.

![The five styles of the time](docs/pictures/clocks.png)

While music plays, the closed notch shows the cover, the song and how much of it
has played. Prefer a floating pill to a notch? Turn on **Settings, Look,
Dynamic Island**.

![The Dynamic Island while music plays](docs/pictures/dynamic.png)

### A taskbar like a pair of glasses

Browline can take the place of the Windows taskbar (off at first). Your apps are in
the left lens, the time and what is on now in the right one, and the glasses
between them open Start. It hides itself if yours does. Quick settings and a small
month open out of it. It also shows how busy the processor and memory are, and the
battery of connected Bluetooth devices. **Show Windows' taskbar** in its right-click menu goes back,
and Windows' own returns by itself if Browline ends.

**Alt+Tab** can be Browline's too (off at first): live pictures of your windows,
the chosen one larger. A quick tap switches at once; type to filter. Turn it on in
**Settings, Recent apps**.

There is also a **file preview** with the space bar in Explorer, and 13
**languages**.

<details>
<summary><b>See the Settings window</b></summary>

![Browline's settings](docs/pictures/settings.png)

</details>

*The pictures are drawn by the app itself, with made-up content.*

### Thirteen themes

A theme is more than its colours. Almost every one puts the tabs somewhere else and has
its own lettering, corners, sliders and graphs, and the Settings window wears it
too. Choose one in **Settings, Look**.

![Six of the themes](docs/pictures/themes.png)

## Keys

| Key | What it does |
|---|---|
| Alt+Space | Find |
| Ctrl+Print Screen | Screenshot: drag over an area or click a window; Enter takes the whole screen, Esc cancels |
| Win+A | Adjust, instead of Windows' quick settings |
| Space on a file in Explorer | Preview |
| Alt+Tab, and Alt with the key above Tab | Your windows, and those of one app (when switched on) |

With Browline's Alt+Tab switched on, three fingers on the touchpad open it too: slide
left or right to choose, up or down for another row, lift to switch. Swiping straight down
shows the desktop, and up brings your windows back or opens Task View, as always in Windows. Windows' own swipes to the left and right
are switched off for that time and put back as they were when you switch this off in **Settings, Recent
apps** or quit Browline. Should Browline ever freeze, Windows has them back after a few
seconds.

You can change or switch off the Find and screenshot keys in Settings, and give Win+A
back to Windows.

## Claude usage on the notch

![The closed notch with Claude usage](docs/pictures/usage.png)

Browline can show how much of your Claude 5-hour and weekly limits is used, and
when they start over. It is off at first, and needs
[Claude Code](https://code.claude.com/docs) on this PC.

1. Turn on **Settings, Notch, Claude usage on the closed island**.
2. Does it say "Sign in to Claude"? Click **Sign in** under it: Claude's own
   sign-in opens. The Claude app's sign-in doesn't count for Claude Code.

Every five minutes or so, and when you open the island, Browline runs this in
the background and reads the answer:

```
claude -p "/usage" --no-session-persistence --strict-mcp-config --setting-sources project
```

It starts no conversation and uses none of your limits. Claude's program goes
online for it with its own sign-in; Browline never reads that sign-in. With
Energy saver on it asks less often, and not at all while you are away.

**Settings, Notch, Claude limits** shows when the numbers last came, or why
they don't. While music plays, the closed island shows the song instead.

<details>
<summary>Also take the numbers from Claude Code's status line</summary>

In a terminal, Claude Code hands its
[status line](https://code.claude.com/docs/en/statusline) the same numbers as
you work. With [`claude-usage.js`](scripts/claude-usage.js) (it is in the
portable zip too, and needs [Node.js](https://nodejs.org)) Browline gets them at
once. Add it to `~/.claude/settings.json`, with your own paths:

```json
{
  "statusLine": {
    "type": "command",
    "command": "node \"C:/path/to/claude-usage.js\" \"C:/path/to/Browline/data\""
  }
}
```

Do you have a Node status line already? Add its path as a third argument, and
its line still shows. The newer numbers count.

</details>

## Privacy

Browline sends nothing about you. A few features go online only when you use
them, such as weather, wallpapers, lyrics and calendar links. The
[privacy page](PRIVACY.md) lists every service and what it gets.

Settings, clipboard history and notes are in the `data` folder beside
`browline.exe`. The setup puts it in `%LOCALAPPDATA%\Programs\Browline\data`.

## Updates

A few times a day Browline looks at this project's
[releases](https://github.com/sharvan-m/Browline/releases). It fetches a newer
version and puts it in place while you are away from the PC, or as soon as you
click **Update**. It only takes files signed with the project's own key. Switch
it off in **Settings, More, Update by itself**; **Check for updates** in
**Data & about** works either way.

## Build from source

You need [Rust](https://rustup.rs) with the Visual Studio C++ build tools.

```powershell
git clone https://github.com/sharvan-m/Browline
cd Browline
cargo test
cargo build --release
```

The app is `target\release\browline.exe`. A copy named `Browline-Setup.exe` is
the setup. [CLAUDE.md](CLAUDE.md) explains how the code works.

## Known limits

- **Early version.** It has been tested on one Windows 11 PC (x64), not on
  Windows 10 or ARM64.
- **Notifications** can't be shown in the island yet, because Windows allows
  that only for apps with a signed package.
- **Two browser tabs that play at once** are one player to Windows, so Browline
  lists the browser once. Different apps are all listed.
- **Copying text from the screen** needs a Windows language that has text
  recognition (most have).

Found a problem? [Open an issue](https://github.com/sharvan-m/Browline/issues)
and say what you did, what happened, and your Windows version.

## Licence

Browline is free under the [MIT licence](LICENSE). It is built on code from
PixelPerch, Copyright (c) 2026 Rover1218, under the same licence. The YouTube logos are
from [Simple Icons](https://simpleicons.org); see
[res/brands/LICENSE.txt](res/brands/LICENSE.txt). All names and logos belong to
their owners, who have no part in this project.
