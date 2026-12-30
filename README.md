# SDK Sweep

It was called Sweep until version 2.1. Folders, the program file and the registry keep that name,
so that updates find what older versions stored.

Finds SDKs, package caches and project dependencies on this PC, shows how
much space they take and cleans what you choose.

## Run and build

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

## Parts

- `crates/scan` finds things. It only reads. What it looks for is in `signatures.json`.
- `crates/clean` is the only part that removes anything. All safety rules are enforced
  there and listed at the top of `src/lib.rs`; `tests/rules.rs` tries to break each one.
- `src` is the window. `ui.rs` holds colors, glass, text, buttons and motion, `tube.rs` the
  glass tube, and the other files the pages.
- `vendor/glassloom-gpui-desktop` is the published crate plus a few functions, listed in its
  README: an own theme for the app, and light inside rounded shapes.
- `assets/make_icon.py` draws the icon. `assets/make_licenses.py` collects the licenses that
  About shows; run it after changing dependencies. `assets/fonts` holds Geist with its license.

## Design

The design is in Claude Design: https://claude.ai/artifact/2E75QJgz3k275VzzwrEVoY. There are
no settings for the look. Sweep follows "Transparency effects" and "Animation effects" in
Windows. In development builds, `SWEEP_SOLID=1` shows it without transparency.

## Files it keeps

In `%LOCALAPPDATA%\Sweep` (or the folder in `SWEEP_DATA`): `last-scan.json`,
`settings.json`, `keep.json` and `history.jsonl`, the log of everything removed.
