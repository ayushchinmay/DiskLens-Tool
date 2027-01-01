# DiskLens Tool design

1 January 2027. [README.md](../README.md) lists what works now. "Measured" means tested on this PC; "target" means a goal we still have to prove.

## What it is

A free, open-source Windows app that answers four questions:

1. What is using my space, across every drive?
2. Which app does this belong to?
3. Is it safe to delete?
4. What has grown since last week?

## What it fixes

| Problem with WizTree | DiskLens Tool answer |
|---|---|
| Switching between disks is clunky | All drives sit side by side and stay loaded. Search and totals cover all of them. |
| No idea what is unsafe to delete | Every item gets a rating and a plain reason. Anything unrecognised says "Unknown". |
| One app is spread over many folders | One row per app, which opens to show every location it uses. |
| No sense of change over time | A timeline that records growth by app and folder. |

## Screens

```
+----------------------------------------------------------------+
| C: 204 GB free | D: 260 | E: 96 | F: 84 | G: 73     [search]   |
+----------------------------------------------------------------+
|  Map  |  Apps  |  Files  |  What changed  |  Free up space   |
+----------------------------------------------------------------+
|  Example app                                          total    |
|    Program Files     app itself        Don't touch             |
|    AppData\Local     cache             Safe                    |
|    AppData\Roaming   settings          Your data               |
|    Documents         your files        Your data               |
+----------------------------------------------------------------+
```

- **Map:** folders drawn inside folders, next to a sorted list, for one drive or all of them. Every block can be selected, at any depth. Soft colours, one per top folder, and few labels: an earlier version with strong outlines and a text card was too harsh and too wordy. Pointing at a block shows its path, what it is and its app. **Age** colours everything by when it was added or last changed, whichever is later: new things glow, old ones fade. A folder takes the age most of its contents have, by size, because nearly every big folder holds at least one file from today.
- **Files:** the biggest files, space by type, and files that are there more than once.
- **Apps:** one total per app, split into the app itself, its settings and data, your files and saves, and folders elsewhere on your drives. **Uninstall** goes through one dialog after another: confirm, wait, pick what goes of what was left.
- **What changed:** at the top, the space in use over time with a bar for each hour, day or month. Time before the first scan shows only new files, in another colour. Below on the left, files that appeared in the last day, 3 days, week or month, by the date they were created on the drive. On the right, which folders grew or shrank since an earlier scan, including space only Windows can open.
- **Free up space:** one column, from safest to most careful: what is safe to clear in five groups that say what you would notice afterwards, the Recycle Bin, project folders ("For developers"), and the biggest things, only to look at, because most of a full disk is not junk. An earlier version had two panels side by side and ticked things by itself. Even a technical user found it confusing and did not trust it.
- **Settings:** a button with its name on it at the top right. Every choice says what it does in everyday words.

## Safety ratings

| Rating | Meaning | Can DiskLens Tool remove it? |
|---|---|---|
| Safe | A known cache that the app recreates by itself, with nothing else in it | Yes |
| Rebuildable | Comes back, but costs a download or a rebuild (`node_modules`, `target`) | Yes, but apart from the safe things, and saying what you have to do afterwards |
| Your data | Documents, saves, settings, projects | Never suggested |
| Don't touch | Windows or installed program files | Blocked; starts the app's own uninstaller instead |
| Unknown | No rule matches | Never suggested |

Every rating shows the rule behind it. Age or size alone never makes something Safe.

A folder only counts as code junk when all of these hold:

- The matching project file sits beside it, such as `package.json` or `Cargo.toml`.
- What is inside looks like what the tool makes. A Python folder with a script of your own beside `Lib` and `Scripts` does not count, and neither does an `obj` folder full of 3D models.
- Git keeps nothing of it, and there is no other Git project inside. Both are checked again on the disk just before anything moves.
- No program is running from it.

Rules for what is offered:

- **Nothing starts ticked.** Real tools on the test PC ran straight out of their `node_modules` and `.venv`, and ticking a whole group could have taken those too.
- **Nobody gets signed out.** A cache that holds cookies, saved sign-ins or page storage is not offered. Steam keeps them in its web cache, so only the plain cache folders inside it are listed. This is checked again just before anything moves.
- **Nothing installed.** Packages that pip or npm installed are never offered, only the downloads they kept.
- **Not if the maker says no.** uv asks people not to delete its cache by hand. Playwright's folders and the Hugging Face cache hold things in use. None of them are offered.
- **Not while the app is open.** And not while a program runs from inside the folder. Windows would let the folder move, and the program would break later.
- **A setting is not proof.** `PIP_CACHE_DIR` and the like can point at a folder with other things in it, so what is there has to look like that cache and nothing else.
- **Only what really comes free is counted.** Tools such as pnpm and Bun link one file into many projects. If a file has another name outside the folder, clearing the folder frees nothing for it.
- **Graphics caches go file by file.** The driver always has a few of these files open, so moving the whole folder never works. Files of the same name that belong together stay or go together. Measured on one PC: 14 tiny files of 824 kept back 5.3 GB.
- **Nothing is promised that Windows would refuse.** Before a temporary item is offered, the app asks Windows whether this user may delete what is inside. If not, it is listed with its size under "Only for an administrator", and can't be ticked. Windows' own crash reports are there too. One on the test PC was 18 GB. Update leftovers of 3.9 GB were counted as safe before this.

## Removing things

- Items go to the Recycle Bin, with a list to review first. There is no silent permanent delete. If Windows can't recycle an item, DiskLens Tool stops and says so.
- The app shows "moved to the bin" and "actually freed" separately, because space only returns when the bin is emptied.
- Just before removal it checks that the item is still the same one that was scanned.
- It never follows shortcuts or junctions into another folder.
- It leaves room in the bin. A full Recycle Bin silently deletes what was in it longest, so whatever would not fit beside the rest stays where it is.
- It compares what Windows is about to take with what was meant. Windows drops a dot or space at the end of a name, and would take another file instead.
- Closing the window lets the item that is being moved finish, and notes it down. The list for "Put back" only loses an entry once that thing is back, and it follows a drive that gets another letter.
- "Put back" moves everything to where it was. It never replaces something that is there now. The list survives a restart and ends when the bin is emptied.
- Emptying the bin has its own question, and is refused if the number of items or their size changed since it was shown.

## Finding copies

The first version listed files with the same name and size. That called different files copies, missed renamed ones, and left the checking to the user. Now only contents count.

A check goes from cheap to thorough, and each step only looks at what the last one left:

1. **Length**, from the folder listing, which opens no files. Not the size on disk that the scan keeps, because a compressed copy uses less.
2. **The first and last 64 KB.** This drops nearly everything that only happens to be as long.
3. **All of it**, as a SHA-256. The files worth most go first, so stopping early still leaves the best ones.

With a type picked on the left, or one ending such as `.mp4`, only those files are compared, so it takes less time. A copy that was given the ending of another type is only found by a check of everything.

With a drive picked at the top, a file is only read if it is on that drive, or could be a copy of one that is. So copies on the other drives are still found, but not files that are twice on another drive only. Put back on this page always covers every drive, since a copy on any of them can be cleared from there.

Each drive and type keeps its own result until the app closes, and a wider check also answers for the narrower ones without reading again. One check runs at a time: starting another stops it.

It starts only when asked. It reads at Windows' background priority, one file at a time per disk.

What is never in the list:

| Left out | Why |
|---|---|
| Files with several names (hard links) | They are one file, and clearing a name frees nothing. This also holds when there is a true copy besides. |
| Files that are only online | They use no space, and comparing them would download them. They are recognised before anything is read, and opened in a way that forbids a download. |
| Windows, installed programs, games, AppData, `node_modules`, `site-packages`, and folders starting with a dot | Apps need their own copy. |
| A folder holding a `.dll` or the like, and what is below it | It is a program that Windows doesn't know about. Not for the drive itself, Downloads, Desktop, Documents and the like, where a loose one proves nothing. |
| Files under 1 MB | The scan doesn't keep their names. |

Being the same does not mean that nothing needs it. Two installs of an app each load their own copy of a model. So the page says "may need this one" for:

- what lies in the folder of an app DiskLens knows,
- AI models, by the end of their name, since an app nearly always loads them from a fixed place,
- everything in a project: a folder that holds `.git`, `venv`, `node_modules` or the like. Downloads, Documents, the home folder and a whole drive never count as one.

It is a guess, so it only warns. Where it goes for a whole set it is said once, and otherwise next to the files it is about, which shows which ones are safer to clear. The question before moving says it again. Photos, films and documents outside a project get no warning, or nobody would read it.

Just before a file moves:

- Another one from its set, which was not ticked, is opened so that nobody can change, move or delete it. If none can be confirmed, nothing in the set moves. So one always stays, whatever the window asks for.
- The file itself is opened so that nobody can write to it.
- Both must be what was compared. Dates are not trusted, because programs can set them to anything. Windows' change log number for the file is. If that moved on, or the drive has no log, the file is read again in full.
- The two must not be one file by now, and no folder on the way may have become a link.

"Put back" on this page returns only the copies. The one on Free up space returns everything.

## How scanning works

### What was measured (no admin rights)

| Test | Result |
|---|---|
| Windows + both Program Files: 664,992 files, 199,954 folders | 62.9 s |
| Program Files only: 394,330 files | 7.5 s, 7.5 s and 8.1 s |
| Size if shared files are counted twice | 179.3 GB |
| Real size | 164.4 GB |
| Reading the whole Windows change log for C: | under 0.1 s |

Sizes use the same units as File Explorer.

The cost is opening folders, not reading the disk. Each open takes about half a millisecond whichever Windows call is used, and the Windows folder alone holds 146,000 of them. So the way to be fast is to re-read only the folders that changed.

How far back the change log reached at the time of the test:

| Drive | Reaches back |
|---|---|
| C: | 0.8 hours |
| E: | 17.8 hours |
| D: | 12 days |
| F: | 100 days |
| G: | no log (exFAT) |

This is one reading, taken while C: was busy, so the C: figure will vary.

### What that means

1. **First scan:** a normal walk of each drive, with results appearing as it runs.
2. **Later launches:** show the saved results at once, then refresh.
3. **While the app is open:** it reads the change log every 30 seconds and remembers which folders changed, so a refresh works however long it stays open. The notes are saved when it closes.
4. **Gaps:** if the log has rolled over since the app closed, a refresh is not possible and the button says "Rescan". DiskLens Tool never guesses.
5. **G: and other exFAT drives:** always rescanned, because they have no change log.
6. **Background helper (optional, not built):** would keep reading the log while the app is closed. Making the log bigger is a lighter way to get the same thing. That needs admin once: `fsutil usn createjournal m=1073741824 a=134217728 C:` lets it grow to about 1 GB. Microsoft documents that this keeps the existing log.
7. **Fast scan (optional, asks for admin):** reads the NTFS file table directly, as WizTree does. See below.

### Quick refresh

The change log gives ID numbers but no names. The saved scan knows every folder's ID. A refresh rereads only these, and keeps the rest:

- folders the log names
- folders holding a file that is still being written, because Windows logs such a file once, however much it then grows
- folders holding a file of 64 MB or more, for virtual disks that stay open for weeks
- every folder holding a file that gained or lost a name (hard links)

New folders are walked in full. Moved folders are recognised by ID and keep their contents. The result has to be exactly what a full scan gives; the tests check that after random changes.

Three things Windows gets wrong, and what DiskLens Tool does:

| Windows | DiskLens Tool |
|---|---|
| Lists an old size for a file that is still being written (1 MB for one of 21 MB) | Asks the file itself |
| Brings only one name of a hard-linked file up to date | Asks the file when its names disagree |
| Shows Store apps a mix of two places in AppData, and only one of them if the folder is opened by ID | Opens by the last known path first, checks the ID, and uses the ID alone only if the folder moved |
| Shows a different AppData to programs that a Store app started | If a folder of 10 MB or more seems gone but still opens at its old place, it gives up on the refresh and asks for a full scan |

### Fast scan

- The app starts a second copy of itself that may only read file tables. Windows asks for permission, and the window itself never runs as admin.
- The two talk over a pipe with a random name that only you and administrators can open, and the app checks that the other end is the copy it started. The helper ends when the window closes.
- The result is saved like any other scan. A quick refresh then catches up with whatever changed while it was being read.
- Folders that Windows hides from normal users, such as restore points, get their real size. Later refreshes keep that size until the next fast scan.
- If anything fails, a normal scan runs instead, and the window says that it took longer but is complete. The reason shows when pointing at the message. Saying no to Windows is fine and shows no error.
- **Windows error 50 (not supported)** comes from how the app was started, not from the drive. A program that is started by an app from a package, such as one from the Microsoft Store, stays in that package's group. On a drive where Windows' container driver `wcifs` is active, it lets such a program open the drive but refuses to read it, also as administrator. Measured on 1 January 2027 with the same build: D:, the only drive with that driver, failed when started that way and took 0.8 s when started from Explorer. The other drives worked both ways. Reading the whole disk instead of the drive gets around it, but is left out: encrypted drives make no sense that way, and the normal scan is complete anyway.

Checked against Linux's NTFS tools on four made-up drives (different block sizes, hard links, sparse and compressed files): every folder and file count matched. Run on real drives on 1 January 2027, from the saved scans:

| Drive | Normal scan | Fast scan |
|---|---|---|
| C: (Windows) | 165 s | about 8 s, including the permission question |
| E: 612 GB | 18.7 s | 3.5 s |
| D: 840 GB | 4.9 s | 1.9 s |

### Places to ignore

Settings can ignore Downloads, Windows' own files or any folder. The saved scan always holds everything, so showing a place again needs no new scan. What changed keeps comparing everything, and says how much of it is in places you ignore. Nothing that contains an ignored place is offered for clearing.

### Counting correctly

- Files with several names (hard links) count once.
- Online-only OneDrive files count as zero.
- Compressed files use their real size on disk.
- Folders that can't be read are listed, not hidden.

## Linking folders to apps

Strongest evidence first:

1. Windows Store package name
2. The install folder recorded by Windows
3. A rule written for that app
4. Matching app, publisher or program name, shown as "probably"

Anything left over goes under "No app found", which is where leftovers from uninstalled apps show up. You can correct a match, and the correction is remembered.

## Uninstalling

DiskLens Tool never takes an app apart itself. It starts what Windows' list has for it (or Steam's own question, or the page in Windows or Epic where it can be done), and waits until the app is no longer listed.

Then all folders are sorted into apps twice, with and without the one that went. What nobody else has a claim to is left over:

| Group | What it is | Can it go from here? |
|---|---|---|
| Leftover program files | Its install folder, dead shortcuts, its folders among the temporary files, notes about its crashes | Yes |
| Settings and data | Folders that are certainly its own | Yes, with a warning that they can hold sign-ins or work |
| Maybe from this app | Folders named after the maker, outside the usual places, or with something of another app in them | No, only listed |
| Only for an administrator | Windows won't let the user delete it | No, only listed |
| Your files and saves | Documents, saved games, OneDrive | No, they stay |
| Registry entries | Its settings, and links that lead nowhere now | Yes, after a backup. Those for everyone on the PC are only listed |

Nothing starts ticked. Each thing is checked again just before it moves: that the app is still gone, that it is the same folder as before, and that no other app was installed into it.

Drivers and parts of Windows have no Uninstall button. Runtimes that other apps may need come with a warning.

**The registry.** What apps leave there takes up next to no space, so this is for tidiness only, and anything unclear isn't even listed. There is no search for the app's name through the whole registry, because that is how other cleaners break things. Only these count:

- *Its settings:* `Software\App` or `Software\Maker\App` with exactly the app's name. Not if an app that is still installed has that name or is the maker, or if anything inside points to another program that still exists.
- *Links that lead nowhere:* entries in known places that point into the folder the app was in, such as starting with Windows or opening a kind of file.

Before anything goes, it is all copied to one `.reg` file in `%LOCALAPPDATA%\DiskLens\registry`, and that file is read back and compared. If that fails, nothing is removed. Put back never replaces what an app wrote since then. The backup is deleted after everything is back, or after 30 days. Windows can read the file too, with a double click.

## What changed

- Every scan saves the size of each folder of 10 MB or more in a local database. Full scans are all kept. While the app is open, the space in use on each drive is noted every hour, and sooner when it changes a lot. After 2 days one note an hour is kept. Refreshes are thinned to one an hour, then one a day after 2 days and one a week after 60.
- One download becomes one row: DiskLens Tool goes down to the folder that holds most of the change, and keeps many small parts of one thing together.
- Space in use that the scan could not open is compared too. On one test PC this was the biggest change, from restore points.
- History starts the day DiskLens Tool is installed; earlier growth can't be recovered.
- From the first scan, new files are found by their creation date. This misses files that only grew, and the page says so.

## Technology

- **Rust** for scanning, rules and the background helper.
- **Tauri 2** for the window, using the WebView2 already in Windows 11.
- **SQLite** for the index and history.
- No account, no telemetry, and nothing leaves the PC.

[Blood](https://github.com/anomalyco/blood) came first: the project started as a search for something useful to build with it. Its Windows support was still experimental in December 2026, and an app that lists and moves people's files needs a settled base there, so this one is in Rust.

## Targets to prove

| Item | Target |
|---|---|
| Window open with last results | under 1 second |
| Background helper memory | under 20 MB |
| Installer | under 15 MB |
| Main window memory | measured and published; WebView2 makes this the hardest one |

## Testing

- Compare totals with WinDirStat on the same folders.
- Run removal tests only on throwaway folders, with decoys such as a real project folder named `target`.
- Test copies with real cloud placeholders, made in a throwaway folder with Windows' own interface for them.
- Test hard links, junctions, very long paths, locked files and a drive unplugged mid-scan.

## Build order

Done so far: 1 to 5, the What changed page and chart of 6, and the fast scan of 7.

1. Scanner, saved index and correct totals. Save a snapshot on every scan from here on, so history starts early.
2. All-drives window with Map and search.
3. Free up space. Later: finding copies by their contents.
4. Quick refresh: re-read only the folders in Windows' change log.
5. Apps view.
6. What changed, then a chart over time and the background helper.
7. Fast scan, installer and signing.

## Other tools and reusable parts

| Project | Licence | Use |
|---|---|---|
| [WinDirStat](https://github.com/windirstat/windirstat) | GPL-3.0 | Reference for correct totals |
| [FolderTrace](https://github.com/FlagPoleOG/FolderTrace) | MIT | Ideas for leftover detection |
| [Prun](https://github.com/Devlooper8/prun) | Apache-2.0 | Code-junk rules covering about 26 ecosystems |
| [Winapp2](https://github.com/MoscaDotTo/Winapp2) | CC BY-SA 4.0 | Thousands of app cache locations; check licence terms before bundling |
| [AppManager](https://github.com/LancerComet/AppManager) | None stated | Closest to the Apps view, but its code can't be reused |

## The name

DiskLens Tool, chosen on 1 January 2027. The code, its settings folder and its environment variables keep the short form, `disklens`.

Others use the first word too: two open-source Windows disk analyzers, [kxdyh/Disklens](https://github.com/kxdyh/Disklens) and [AriesYB/disklens](https://github.com/AriesYB/disklens), and [disklens.app](https://disklens.app/), a closed-source one for Windows and Mac.
