# Developing Disk Space Monitor

Rust and [Tauri 2](https://tauri.app) for the monitor (`src-tauri/`), Svelte 5 for the window (`src/`).

## What you need

- **Rust** (stable) and **Node.js** 22 or newer.
- **Windows:** the *Visual Studio Build Tools* with "Desktop development with C++".
- **macOS:** the Xcode command line tools.
- **Linux (Debian/Ubuntu):** `sudo apt install build-essential libssl-dev libwebkit2gtk-4.1-dev libxdo-dev libayatana-appindicator3-dev librsvg2-dev`

## Building

```
npm ci
npm start            # development
npm run release      # packages, in src-tauri/target/release/bundle/
```

A package only works on the kind of system it was built on. CI builds all of them on every push: they are under *Artifacts* with the run.

Do not build in a synced folder such as Dropbox: `node_modules` and `target` are large.

### rclone

The packages include [rclone](https://rclone.org), as `disk-space-monitor-rclone` next to the app. `npm run rclone` downloads it into `src-tauri/binaries/` and checks it; building does that by itself. Run it once before using `cargo` directly. For a newer version, change the version and the checksums at the top of `rclone.mjs`.

### Google Drive

For a simple sign-in, set `DSM_GOOGLE_ID` and `DSM_GOOGLE_SECRET` while building. They come from an OAuth client of the type "Desktop app" in a Google Cloud project with the Drive API on, only the scope `drive.file`, and the publishing status "In production". Without them, users have to make a key themselves.

Who ticks "Also show the files" is asked for `drive.metadata.readonly` instead. That is a restricted scope: as long as Google has not verified the app for it, it shows a warning, and at most 100 users can allow it.

Google does not regard the secret of a desktop app as confidential, as anybody can read it in the app. Still keep it out of git: another app could pretend to be this one.

## Tests and checks

```
npm run i18n                                          # every text translated
cd src-tauri && cargo fmt --check
cd src-tauri && cargo clippy --all-targets -- -D warnings
cd src-tauri && cargo test
cd src-tauri && cargo test -- --ignored --nocapture   # see below
```

The last one uses this computer itself: Claude Code (counts towards your usage), rclone (also as a small WebDAV and S3 server), the recycle bin and the whole disk. With `DSM_DATA=<data folder>` it also lists the connected accounts, without changing anything.

Two tests read an image of a disk, if you give one (Windows only):

- `NTFS_IMAGE=<file>`: an NTFS volume without a partition table, to read its file table.
- `NTFS_DELETED=<file>`: the same, with files in it that were deleted.

Phones, WSL and Azure Blob have no test with the real thing: only what they answer is tested.

Reading a real disk that way, and shadow copies, need the rights of an administrator. Try that by hand: *Tools › Start again as administrator*.

## Translations

The English text in the code is the key; while building, `i18n-plugin.js` collects the texts from the screens. The translations are in `src/languages/<code>.json`.

- `npm run i18n` says per language what is missing.
- Messages from Rust are listed in `i18n-core.txt`. The window translates them (`tm` in `src/i18n.js`); the tray icon and notifications do it themselves (`language.rs`).
- Avoid texts that need a plural: "Files measured: {0}" works in every language.
- To correct a translation, change only the text after the colon, and keep `{0}`, `{1}` and so on.
- A new language: add its file, and its code in `src/i18n.js` and `src-tauri/src/language.rs`. If the Windows installer knows it too, add it in `tauri.conf.json`.

## Releasing

1. Raise the version in `package.json`, `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json` (CI refuses when they differ).
2. In `CHANGELOG.md`, change `(not released yet)` into the date.
3. Get it onto `main` and push. CI makes the release, with that part of the changelog as its text.

The app looks for a new version once a day, and installs it when the user asks. It only accepts packages signed with the key of the project; the public half is in `tauri.conf.json`. Keep the key and its password outside git, with a copy: if it is lost, everybody has to download the next version by hand.

Secrets for CI, under *Settings › Secrets and variables › Actions*:

| Secret | Contents |
|---|---|
| `UPDATE_KEY` | the key file for updates |
| `UPDATE_KEY_PASSWORD` | its password |
| `GOOGLE_ID`, `GOOGLE_SECRET` | the OAuth client for Google Drive |

Without them CI still builds everything, but the app cannot update itself, and Google Drive asks for a key.

## Code

| File in `src-tauri/src/` | Contents |
|---|---|
| `main.rs` | tray, window and commands |
| `monitor.rs` | when to warn |
| `disks.rs` | disks, USB sticks and network drives |
| `store.rs` | settings and history |
| `index.rs`, `scan.rs` | what takes the most room; after the first reading only changes are read (not on Linux, which reads everything each time) |
| `ntfs.rs` | the file table of an NTFS disk: reading it fast, and deleted files (Windows, as administrator) |
| `fat.rs`, `lost.rs` | deleted files on FAT and exFAT disks; recovering them |
| `phones.rs`, `wsl.rs` | phones and cameras (MTP); Linux inside Windows, read by Linux itself |
| `explorer_menu.rs` | the menu of File Explorer for a file |
| `shadows.rs`, `vhd.rs` | shadow copies; shrinking virtual disks |
| `filter.rs` | what the settings leave out |
| `map.rs` | the map, the sunburst, the flame graph and the curves: works them out and draws them |
| `explore.rs` | the commands behind the list of files |
| `twins.rs`, `saved.rs` | files with the same content; lists as CSV or JSON |
| `rights.rs`, `tidy.rs` | who has access; small jobs on files, such as dates |
| `shell.rs` | icons, properties, tools of the system, and the menu of File Explorer |
| `claude.rs`, `clean.rs`, `trash.rs` | suggestions by and conversation with Claude Code, and moving to the recycle bin |
| `cloud.rs` | cloud accounts and storage: signing in and free space, through [rclone](https://rclone.org) |
| `files.rs` | the list of files in a cloud account |
| `local.rs` | the synced folder of a cloud account on this computer |
| `language.rs`, `update.rs` | languages; new versions |
| `icon.rs`, `process.rs` | the number in the tray icon; running other programs |

## Data

`settings.json`, `history.csv`, `files-*.json` (lists of files) and `rclone.conf` (access to cloud accounts: keep it private) are in `org.itsafeature.DiskSpaceMonitor`, in the local data folder:

- Windows: `%LOCALAPPDATA%`
- macOS: `~/Library/Application Support`
- Linux: `~/.local/share`
