<div align="center">

<img src="docs/images/icon.png" alt="" width="112">

# DiskLens Tool

**See what fills your drives. Clear what can safely go.**

A free, open-source disk space app for Windows, made for everyone and not only for techies.

![Windows 10 and 11](https://img.shields.io/badge/Windows-10%20%7C%2011-328cf0?style=flat-square)
![Licence: GPL-3.0](https://img.shields.io/badge/licence-GPL--3.0-00a885?style=flat-square)
![Built with Rust and Tauri](https://img.shields.io/badge/built%20with-Rust%20%2B%20Tauri-9b87f5?style=flat-square)
![No tracking](https://img.shields.io/badge/tracking-none-eb5f5f?style=flat-square)

<a href="https://github.com/ayushchinmay/DiskLens-Tool/releases/latest/download/DiskLens-Tool.exe"><img src="docs/images/install.svg" alt="Install for Windows" width="270"></a>

<sub>Latest release · Windows 10 and 11 · 13 MB · [What's new and checksum](https://github.com/ayushchinmay/DiskLens-Tool/releases/latest)</sub>

[Features](#features) · [Take a look](#take-a-look) · [Get started](#get-started) · [How to](#how-to) · [Is it safe?](#is-it-safe) · [Troubleshooting](#troubleshooting)

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/map-light.png">
  <img src="docs/images/map-dark.png" alt="The Map page: every folder on drive C drawn as a block, as big as the space it uses">
</picture>

</div>

## Why it exists

Your drive is full, and Windows won't say why. Most disk tools answer with a wall of folder names and leave you to guess what is safe to delete.

DiskLens Tool answers the questions people really have:

- **What is using my space?** On every drive at once, side by side.
- **Which app does this belong to?** One app often hides in five different folders.
- **Can I delete it?** In plain words, with what you would notice afterwards.
- **Where did those 20 GB go since last week?** With a graph, and the folders behind it.

## Features

| | |
|---|---|
| 🗺️ **Map** | Folders drawn inside folders, as big as the space they use. Blocks or rings. **Age** colours them by how new they are. |
| 🧩 **Apps** | Every app with all of its folders added up, wherever they are |
| 🗑️ **Uninstall** | Runs an app's own uninstaller, then shows what it left behind so you can clear that too |
| 📄 **Files** | The biggest files, space by type, and a list you can save |
| 👯 **Copies** | Finds files you have twice, whatever they are called, and clears the ones you pick |
| 📈 **What changed** | A graph of the last day, week, month or year, and which folders grew |
| 🧹 **Free up space** | Shows what is safe to clear, and can put it all back with one click |
| ⚡ **Quick refresh** | Rereads only what changed since last time |
| 🚀 **Faster full scans** | Optional. A 612 GB drive took 3.5 seconds instead of 19 on our test PC. |
| 🔍 **Search** | Folders, and files of 1 MB or more, across all drives. `*` and `?` work too. |
| 🌗 **Light and dark** | Follows Windows, or your own choice |
| 🔒 **Private** | No account, no tracking, no ads. Nothing leaves your PC. |

## Take a look

*The pictures show a made-up PC.*

### Free up space

One page, from safest to most careful. Each group says what you might notice afterwards, and **nothing is ticked for you**.

<img src="docs/images/free-up-space.png" alt="The Free up space page with temporary files, saved copies of websites and game graphics cache ticked">

### Age

Press **Age** on the map to see what is new and what is old. New things glow, old things fade. A folder takes the age that most of its contents have.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="docs/images/age-light.png">
  <img src="docs/images/age-dark.png" alt="The map as rings, coloured by age: a folder of videos from this week stands out among older folders">
</picture>

### What changed

Lost 20 GB overnight? Click a bar in the graph to see what arrived that day, or compare with last week to see which folders grew.

<img src="docs/images/what-changed.png" alt="The What changed page: a graph of the space in use, new files, and folders that grew">

### Apps

The program, its settings, its cache and your own files, added up for each app. Pick one to see where its space goes, and how much of it is safe to clear. Folders that match nothing you have installed are listed as **No app found**, which is where leftovers show up. **Uninstall** removes an app and helps you clean up after it.

<img src="docs/images/apps.png" alt="The Apps page: Google Chrome uses 6.1 GB in two places, drawn as bands from the app to its folders, and 3.4 GB of it is safe to clear">

### Files

What kinds of files fill a drive, and the biggest ones first. **Copies** finds the files you have twice.

<img src="docs/images/files.png" alt="The Files page: space by type of file, next to the biggest files">

## Get started

<a href="https://github.com/ayushchinmay/DiskLens-Tool/releases/latest/download/DiskLens-Tool.exe"><img src="docs/images/install.svg" alt="Install for Windows" width="270"></a>

The button downloads `DiskLens-Tool.exe` from the [latest release](https://github.com/ayushchinmay/DiskLens-Tool/releases/latest), for 64-bit Windows 10 or 11. It is one file of about 13 MB that runs as it is, with no setup to click through.

1. Save the file wherever you like, and open it.
2. Press **Scan all drives**. Scanning only looks. It never changes your files.

> [!IMPORTANT]
> Windows may say it "protected your PC". The app is new and isn't signed with a paid certificate, so Windows doesn't know it yet. If you got the file from this page and want to go ahead, choose **More info**, then **Run anyway**. To be sure first, [check the file](#troubleshooting) or [build it yourself](#build-it-yourself).

To remove the app, delete the file and the folder `%LOCALAPPDATA%\DiskLens`.

## How to

**Find out what is filling a drive**
1. Pick the drive at the top.
2. On the **Map**, click a block to see what it is. Double-click to go inside.
3. Prefer a list? It is on the right, biggest first.

**Get some space back**
1. Open **Free up space**.
2. Tick what you want to clear. The arrow shows what is in each group.
3. Press **Move to the Recycle Bin** and confirm.
4. Use your PC for a while. If all is well, empty the Recycle Bin to get the space. If not, press **Put back**.

**Clear files you have twice**
1. Open **Files**, choose **Copies** and press **Find copies**. It compares what is in the files, so it can take a while. You can keep using your PC. To be quicker, first pick a drive at the top, or a type on the left, such as **Pictures**.
2. Tick the ones you don't need. One of each always stays. The app warns you where another app or a project may need a copy.
3. Press **Move to the Recycle Bin** and confirm. **Put back** undoes it.

**Uninstall an app and what it leaves behind**
1. Open **Apps**, pick the app and press **Uninstall**. Its own uninstaller starts, or Steam or Windows' list of apps opens.
2. When the app is gone, DiskLens Tool lists what is still there: program files, settings and data, registry entries, and your own saves.
3. Tick what should go. Files move to the Recycle Bin, and registry entries are backed up before they are removed. Settings can hold sign-ins, a licence key or things you made in the app, so keep those if you might install it again.
4. Changed your mind? **Put back** on the Free up space page returns the files until the bin is emptied, and the registry entries for 30 days. The app itself needs a new install.

**See where the space went**
1. Open **What changed** and choose 24 hours, 7 days, 30 days or 12 months.
2. Click a bar to see what arrived then.
3. Below it on the right, compare with a week ago, a month ago or your first scan.

**Make it yours**

**Settings**, at the top right, has the theme, the map colours, places to ignore, and faster full scans.

| Shortcut | |
|---|---|
| `F5` | Refresh, reading only what changed |
| `Ctrl` + `F5` | Read everything again |
| `Ctrl` + `F` | Search |
| `Alt` + `←` or `→` | Back and forward |
| `Backspace` | Up one folder on the map |

## Is it safe?

That question shaped the whole app.

- **Nothing is ticked for you,** and nothing moves until you confirm.
- **Safe to clear means just that:** only copies that an app makes again by itself. Your files, programs, games, settings and installed packages are never in there.
- **You stay signed in.** A cache that also holds sign-ins is left alone.
- **Open apps are left alone** until you close them.
- **Everything goes to the Recycle Bin first.** **Put back** returns it to where it was, also days later, until the bin is emptied.
- **Each item is checked again** just before it moves. If it changed or is in use, it stays, and the app says why. Of a graphics cache, only the files a game or the driver has open stay.
- **Copies are told by what is in them,** not by name. One of each always stays, and both are checked again just before the other one moves. Files that are only online are never downloaded.
- **Uninstalling is left to each app's own uninstaller.** What may belong to another app is only listed, and your documents and saves stay.
- **The registry is only touched for an app you uninstalled,** never "cleaned". Just entries that are certainly from that app are offered, and a backup is made and checked before any of them goes.
- **Code projects are kept apart,** under *For developers*. Clearing those means a new install or build, so they are never called safe.

## Troubleshooting

<details>
<summary><b>How do I check that my download is the real one?</b></summary>

Open PowerShell in the folder with the file and run:

```powershell
Get-FileHash .\DiskLens-Tool.exe
```

The result should match the line in `SHA256SUMS.txt` on the [release page](https://github.com/ayushchinmay/DiskLens-Tool/releases/latest).
</details>

<details>
<summary><b>I cleared things, but I have no more space than before</b></summary>

They are still in the Recycle Bin, so that you can change your mind. Empty the bin on the **Free up space** page to get the space.
</details>

<details>
<summary><b>An app acts strangely after I cleared something</b></summary>

Open **Free up space** and press **Put back**, next to the Recycle Bin. This works until the bin is emptied. Registry entries can be put back for 30 days.
</details>

<details>
<summary><b>Something is greyed out, or "stayed where it was"</b></summary>

The app that owns it is open. Close it, also from the icons next to the clock, and try again. Some leftovers, such as Windows' own crash reports, can only be removed by an administrator. The app lists them but never moves them. To remove one, press the folder button beside it, then delete it in File Explorer, which asks for permission.
</details>

<details>
<summary><b>The first scan is slow</b></summary>

A Windows drive can hold more than a million files, and the first scan reads every folder. Later refreshes read only what changed. For full scans in seconds, turn on **Settings → Faster full scans**. Windows asks for your permission each time.
</details>

<details>
<summary><b>The total is lower than what Windows says is in use</b></summary>

Windows hides some folders from normal apps, mostly restore points. The map says how much is hidden. A faster full scan can see inside them.
</details>

<details>
<summary><b>The button says "Rescan" instead of "Refresh"</b></summary>

A quick refresh needs Windows' own list of changes. exFAT drives, such as many USB sticks, don't keep one, and on a busy drive it may not go back far enough. A full scan sorts it out.
</details>

<details>
<summary><b>"The fast scan wasn't possible this time"</b></summary>

Your numbers are complete. The app used the normal scan instead, which takes longer. Point at the message to see why.

If it keeps happening, close the app and open it from its own icon. Windows can block the fast scan when another program started the app.
</details>

<details>
<summary><b>A folder is listed under the wrong app, or under "No app found"</b></summary>

On the **Apps** page, press **Wrong app?** or **I know whose this is** and choose the right one. The app remembers it.
</details>

<details>
<summary><b>The window stays empty or doesn't open</b></summary>

The app needs Microsoft's WebView2, which is part of Windows 11 and most Windows 10 PCs. If yours lacks it, install the *Evergreen Bootstrapper* from [Microsoft](https://developer.microsoft.com/microsoft-edge/webview2/).
</details>

<details>
<summary><b>The build stops with "linker link.exe not found"</b></summary>

The C++ build tools are missing. Install them with *Desktop development with C++* ticked, open a new terminal, and build again.
</details>

<details>
<summary><b>I want to start fresh</b></summary>

Close the app and delete `%LOCALAPPDATA%\DiskLens`. It holds the saved scans, the history for the graph, your settings, backups of registry entries, and the list of what can be put back. If you cleared something lately and still want it back, press **Put back** first.
</details>

Still stuck? [Open an issue](https://github.com/ayushchinmay/DiskLens-Tool/issues) and say what you did, what you expected and what happened. Leave out folder names you would rather keep private.

## Build it yourself

**You need** Windows 10 or 11, [Rust](https://rustup.rs), and the [Visual Studio C++ build tools](https://visualstudio.microsoft.com/visual-cpp-build-tools/) (tick *Desktop development with C++*).

```powershell
git clone https://github.com/ayushchinmay/DiskLens-Tool.git
cd DiskLens-Tool
cargo build --release -p disklens
.\target\release\disklens.exe
```

### What is where

| Folder | |
|---|---|
| `crates/core` | Scanning, history, app matching and the clean-up rules. No window needed. |
| `crates/cli` | A small command-line version: `cargo run --release -p disklens-cli -- scan C:\Windows` |
| `app` | The Tauri window. Plain HTML, CSS and JavaScript, no frameworks. |
| `docs/DESIGN.md` | How it works, what was measured, and why things are the way they are |

Run the tests with `cargo test`. They only touch folders they make themselves.

## Credits

- [Tauri](https://tauri.app), [rusqlite](https://github.com/rusqlite/rusqlite) and [windows-rs](https://github.com/microsoft/windows-rs), which it is built on
- [WizTree](https://diskanalyzer.com) and [WinDirStat](https://github.com/windirstat/windirstat), which showed how useful a disk map can be

## Licence

[GPL-3.0](LICENSE). Free to use, study, change and share, as long as changed versions stay open too.
