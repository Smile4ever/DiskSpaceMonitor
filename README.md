<img src="app-icon.svg" width="96" alt="">

# Disk Space Monitor

**Warns in time when a disk or cloud account fills up**

A small app in the system tray for Windows, macOS and Linux. It shows how much room is left, follows the trend and helps you find what can go.

![Disk Space Monitor](docs/screenshots/home.png)

## What it does

- **Warns in time:** below a limit, below an urgent limit, and when a lot of space disappears within an hour. The tray icon shows how many GB are free.
- **All your storage in one list:** disks, USB sticks, network drives, Dropbox, Google Drive, OneDrive, Box, pCloud, Yandex Disk, MEGA, S3, Azure Blob and WebDAV, also with several accounts per service. On Windows also phones and cameras on a cable, and Linux inside Windows (WSL).
- **Shows what takes up space**, in the way of WinDirStat: a tree of every file, the types of files and a map in the same colours. After the first time that is almost immediate.
- **Finds what you look for:** the largest files, files by name, size or owner, files with the same content, and on Windows deleted files that can still be recovered.
- **Does something about it:** open, move, compress or delete files, or run a command of your own.
- **Shows more about a folder:** who has access to it, and what it would cost at a storage service.
- **Leaves out what you don't want to count**, by name, size or age.
- **Helps to free up space:** Claude suggests what can go and answers questions such as "why is this folder here?". In a conversation you can also ask Claude to choose; it then shows a list that you approve or not. You choose what goes. On a disk it goes to the recycle bin.
- **In 20 languages.**

| | Free space | Largest files | Clean up in the app |
|---|---|---|---|
| Disks in the computer | yes | yes | yes, to the recycle bin |
| USB sticks and network drives | yes | yes | yes, in the list of files |
| Dropbox | yes | yes | yes; restore on dropbox.com, usually for 30 days |
| OneDrive, Box, pCloud, Yandex Disk, MEGA | yes | yes | no |
| Google Drive | yes | if it is on this computer or you allow it, otherwise on Google's own page | no |
| S3, Azure Blob, WebDAV | if the server tells it | yes | yes, for good |
| Phones and cameras (Windows) | yes | yes | no |

## Screenshots

| The map as a sunburst, in dark colours | The map as a flame graph |
|---|---|
| ![A folder as a sunburst](docs/screenshots/sunburst.png) | ![A folder as a flame graph](docs/screenshots/flame.png) |

| The trend of a month (example data) | Adding a cloud account |
|---|---|
| ![Free space during a month](docs/screenshots/trend.png) | ![Choosing a cloud service](docs/screenshots/accounts.png) |

## Installing

Download the newest version from [Releases](https://github.com/Smile4ever/DiskSpaceMonitor/releases): an installer for Windows (`.exe`), an app for macOS (`.dmg`) or a package for Linux (`.deb`, `.rpm` or `.AppImage`). No release there yet? Then [build it yourself](docs/development.md#building).

The packages are not signed by a known publisher. On Windows, SmartScreen may ask once (*More info › Run anyway*); on macOS, allow the app in *System Settings › Privacy & Security*.

To take the Windows version with you on a USB stick, copy the files from `%LOCALAPPDATA%\Disk Space Monitor` to it, except `uninstall.exe`, and make a folder `Disk Space Monitor data` next to them. The app then keeps its settings, history and accounts in that folder. Whoever has the stick also has access to the accounts you connected there, so take care of it.

Suggestions and questions need [Claude Code](https://claude.com/claude-code), signed in to your own account. Everything else is in the app.

> **Early version:** so far it has mostly been used on Windows. The versions for macOS and Linux are built but hardly tried.

## Tips for Windows

- **Faster reading:** choose *Tools › Start again as administrator*. The app then reads the file table of an NTFS disk directly. Looking for deleted files needs this too. *Settings › General › Start as administrator* does it each time you open the app.
- **All the items of File Explorer**, also those of other programs, are under *Menu of File Explorer* when you right-click files in one folder.
- **From File Explorer:** turn on *Settings › General › In the menu of File Explorer*, and right-click a folder there.
- **From a script:** `disk-space-monitor.exe --save <folder> <file.csv or file.json>` measures a folder and saves the list, without a window. `--save-duplicates` and `--save-permissions` do the same for files with the same content and for who has access. With `-` instead of a file (or `-.json`) the list goes to another program, such as `| findstr mp4`. `--open <folder>` shows a folder in the app.

- **Room you don't see:** *Tools › Shadow copies* shows and deletes the older states that Windows keeps of a disk, as administrator. Right-click a `.vhd` or `.vhdx` file and choose *More › Shrink this virtual disk* to give back the room that is empty inside it. It must not be in use: for WSL, run `wsl --shutdown` first.
- **Linux in WSL** is in the list while it runs. The app does not start it for you.

## Privacy

Everything stays on your computer, except what you ask for yourself. What goes where is in [PRIVACY.md](PRIVACY.md).

## More

- What changed per version: [CHANGELOG.md](CHANGELOG.md)
- Building, tests and translations: [docs/development.md](docs/development.md)
- Reporting a security problem: [SECURITY.md](SECURITY.md)

The views of files are inspired by [WinDirStat](https://windirstat.net); no code of it is used.

License: [GPL 3.0 or later](LICENSE). For cloud accounts the app includes [rclone](https://rclone.org), under the [MIT license](src-tauri/rclone-LICENSE.txt).
