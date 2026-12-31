<p align="center">
  <img src="assets/icon.png" alt="SDK Sweep icon" width="128" height="128">
</p>

<h1 align="center">SDK Sweep</h1>

A free desktop tool that finds the SDKs, package caches and project dependencies your development
tools leave behind, shows how much space they take, and cleans what you choose.

<p align="center">
  <img src="docs/demo.gif" alt="Demo with example data: scanning, choosing how much space to free, reviewing and cleaning" width="640">
</p>

![All developer files by category, with the package caches open](docs/screenshots/browse.png)

Nothing is chosen for you at the start, and nothing is removed before you have seen it on the
Review page.

## What it finds

| Kind | Examples |
|---|---|
| Package caches | npm, Yarn, pnpm, Bun, pip, uv, Conda, NuGet, Gradle, Maven, Cargo, Go, Composer, Playwright, Hugging Face and Ollama models |
| Project dependencies | `node_modules`, Python virtual envs, Conda environments, Rust `target`, PHP `vendor` |
| SDKs and runtimes | Flutter, Android, Java, .NET, Go, Rust, Node.js, Python, PHP, Ruby, CUDA, Unity, Unreal Engine |
| Dev tools and databases | CMake, Gradle, Maven, Terraform, Docker Desktop, MySQL, PostgreSQL, MongoDB |
| Containers and VMs | WSL and Docker disk images, Android emulators |

The full list is in [signatures.json](crates/scan/signatures.json).

## Install

### Windows

1. Download `SDK-Sweep-Setup-<version>.exe` from the
   [latest release](https://github.com/alifmufthi91/sdk-sweep/releases/latest) and run it. It installs for your user only and needs no administrator
   rights. The installer isn't signed, so you may see a warning about it.
2. Open **SDK Sweep** from the Start menu.

SDK Sweep tells you when there is a new version. Press **Update** in the title bar, and it downloads it and
restarts. Your settings, Keep list and history stay. Versions before 2.3 can't do this: close SDK Sweep and
run the newer installer once.
To uninstall, use **Installed apps** in the system settings. It is made for 64-bit PCs and tested on
Windows 11.

### macOS

This is new. Cleaning only moves things to the Trash and never deletes anything for good, so the space
is free once you empty it. It leaves alone whatever is in use, synced with a cloud service or outside
your home folder. Uninstalling SDKs is not available yet.

1. Download `SDK-Sweep-<version>-arm64.dmg` from the
   [latest release](https://github.com/alifmufthi91/sdk-sweep/releases/latest). It is for Macs with Apple
   silicon (M1 or newer).
2. Open it and drag **SDK Sweep** to **Applications**.
3. Open SDK Sweep. It isn't signed with a certificate from Apple, so macOS will probably block it at first. If
   you trust it, choose **Open Anyway** under **System Settings**, **Privacy & Security**.

To update, download the new version and replace the old one. On a Mac with an Intel processor, or if you
prefer to, build it yourself:

1. Install [Rust](https://rustup.rs) and Apple's command line tools (`xcode-select --install`).
2. Run `./installer/build-macos.sh`.
3. Open `dist/SDK Sweep.app`.

With `--dmg` the script also makes a disk image in `dist`, for Macs with the same kind of processor.

macOS asks before the app looks into places such as Documents. Folders you don't allow are listed as
not read.

## How to use it

### 1. Scan

Press **Scan this PC**. Scanning only reads. Later, SDK Sweep shows the last result when it opens and
scans again if that is older than a day. **Rescan all** does it at any time.

### 2. Look around

Switch between **Category**, **Drive**, **Project** and **Cleanup**, and click a part of the tube or a
line in the list to see what is in it. Search finds names and paths. Every item has one of these labels:

| Label | Meaning |
|---|---|
| Safe to clean | Your tools download or build it again when they need it |
| Review first | Look at it before you choose it, such as `node_modules` or downloaded models |
| Uninstall instead | Installed software, which is better removed with its own uninstaller |
| Protected | SDK Sweep doesn't remove it |
| Kept | You marked it as Keep |

![Dependencies by project, with an idle project selected](docs/screenshots/projects.png)

### 3. Choose

Tick single items, or press **Choose … safe to clean** for all safe ones in a group. If you only need
space, press **Free up space…** and pick a goal. It suggests what you will miss least.

![Free up space with a goal of 20 GB and seven suggested items](docs/screenshots/free-up-space.png)

### 4. Review and clean

Press **Review…** to see exactly what will happen:

- **Deleted for good** frees the space right away and can't be undone.
- **To the Recycle Bin** can be restored, but the space is free only after you empty the bin.

**Leave out** takes an item off the list. Nothing is removed until you press **Clean**.

![The Review page, with what is deleted for good and what goes to the Recycle Bin](docs/screenshots/review.png)

### More

- **Restore something:** open **History** in the title bar, pick the cleaning and press **Restore**.
  This works for items in the Recycle Bin until you empty it.
- **Remove an SDK:** open it and press **Uninstall…**. SDK Sweep starts its own uninstaller. If it has
  none, the folder can go to the Recycle Bin.
- **Delete a whole project:** pick it under **Project** and press **Delete whole project…**. It goes to the
  Recycle Bin. If it holds work that exists nowhere else, such as changes that aren't committed, you
  have to agree to losing that first.
- **Never clean something:** open it and press **Keep**. The full list is under **Settings**, **Keep list**.

### Settings

| Section | What you decide |
|---|---|
| Scanning | Which drives to scan, folders to skip, when to scan |
| Projects | Where your projects are, and after how long one counts as idle |
| View | Which view opens first, and whether small items are hidden |
| Cleaning | Whether safe caches are deleted or go to the Recycle Bin, and what may be suggested |

The keyboard works too: `Tab` moves, `Enter` presses, `Ctrl+F` searches, `F5` rescans and `Esc` goes back.

## How it stays safe

- Only caches and build output that come back by themselves are deleted for good. Everything else goes to
  the Recycle Bin, unless it doesn't fit and you allow deleting it.
- Every folder is checked again right before it is removed. If it changed or is in use, it stays.
- System folders, folders of installed programs, your personal folders, and Docker and WSL data are never cleaned.
- Anything with files that are only in the cloud, such as in OneDrive, is never cleaned.
- Everything it removes is written to a log first, which is what History shows.
- It installs only updates that are signed with the key of its maker, and only when you press Update.

## When it goes online

Only for updates, on Windows. Once a day it asks GitHub for the newest version. That tells nothing about
your files, but GitHub sees your internet address, like any website. Turn it off under **Settings**, **About**.

## Files it keeps

In `%LOCALAPPDATA%\Sweep`: `settings.json`, `keep.json`, `history.jsonl` (the log of everything removed),
`last-scan.json`, `update.txt` (the last answer about updates), and `licenses.txt` once you opened the
licenses. An update is downloaded to `update` and removed afterwards. All of it stays on your PC.

The app was called Sweep until version 2.1. Folders, the program file and the registry keep that name,
so that updates find what older versions stored.

## Development

### Run and build

| What | Command |
|---|---|
| Run while developing | `cargo run` |
| Try it on one folder only (scans and cleans nothing else) | `cargo run -- C:\some\folder` |
| All tests (they only touch dummy folders) | `cargo test --workspace` |
| Release version and installer, in `dist` | `powershell -File installer\build.ps1` |
| See how real folders would be cleaned, without cleaning | `cargo run -p sweep-clean --example plan` |
| See what deleting each project would lose | `cargo run -p sweep-clean --example projects -- C:\some\projects` |
| See which cleaned items could be restored | `cargo run -p sweep-clean --example restorable` |
| Put a cleaned folder back | `cargo run -p sweep-clean --example restore -- C:\some\folder` |
| See which uninstallers belong to installed SDKs | `cargo run -p sweep-clean --example uninstallers` |

The installer needs NSIS, either in PATH or the copy electron-builder keeps.

### Release a version

1. Raise the version in `Cargo.toml` and run `installer\build.ps1`.
2. Make a release on GitHub with the tag `v<version>`, and add both files from `dist`: the installer and
   `update-windows.txt`. Without the second one, nobody is offered the update.

The script signs with the private key in `%USERPROFILE%\.sdk-sweep\update-key.txt`. The app knows only the
public one, `KEY` in `crates/update/src/lib.rs`. A fork needs a key of its own:
`cargo run -p sweep-update --example sign -- new-key FILE`.

### Parts

- `crates/scan` finds things. It only reads. What it looks for is in `signatures.json`.
- `crates/clean` is the only part that removes anything. All safety rules are enforced
  there and listed at the top of `src/lib.rs`; `tests/rules.rs` tries to break each one.
- `crates/update` finds, checks and starts new versions. It is the only part that goes online.
- `src` is the window. `ui.rs` holds colors, glass, text, buttons and motion, `tube.rs` the
  glass tube, and the other files the pages.
- `vendor/glassloom-gpui-desktop` is the published crate plus a few functions, listed in its
  README: an own theme for the app, and light inside rounded shapes.
- `assets/make_icon.py` draws the icon. `assets/make_licenses.py` collects the licenses that
  About shows; run it after changing dependencies. `assets/fonts` holds Geist with its license.

`SWEEP_DATA` names another folder for the files above, which helps to try things without touching your
own settings and history.
In development builds, `SWEEP_SOLID=1` shows the app without transparency, and `SWEEP_UPDATES="<address> <public key>"`
looks for updates somewhere else.

## License

Copyright 2026 Kienz. SDK Sweep is open source under the [Apache License 2.0](LICENSE). The licenses of
the software and fonts it is built with are in [licenses.txt](assets/licenses.txt).

It deletes files. It checks a lot before it does, but it comes without any warranty, so look at the Review
page before you clean.

## Contact

Made by Kienz, alif.mufthi@gmail.com.

## Other systems

Everything that depends on the system is behind a trait called `Platform`. There is one in
[crates/scan](crates/scan/src/platform/mod.rs), one in [crates/clean](crates/clean/src/platform/mod.rs)
and one in [the app](src/platform/mod.rs), each with a file per system next to it. What the scanner
looks for on macOS is in [signatures-macos.json](crates/scan/signatures-macos.json).
