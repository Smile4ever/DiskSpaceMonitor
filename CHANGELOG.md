# Changelog

What changed in each version of Disk Space Monitor. The newest version is at the top.

## 1.0.2 (2026-12-30)

- Fixes known vulnerabilities in the libraries that the app uses for D-Bus on Linux (RUSTSEC-2026-0740 and RUSTSEC-2026-0741): another program could make it use up memory or crash.
- Uses another library for dates and times, as the old one is no longer maintained.

## 1.0.1 (2026-12-30)

- Uses much less memory in the system tray: the list of files of a disk is packed after five minutes without use.
- Shows the files in Google Drive too, if you allow that when you connect the account.
- Shows Dropbox and Google Drive from their folder on this computer when everything is there, so that changes appear at once. For Google Drive that needs no extra permission.
- When a cloud account cannot be checked for a moment, the app keeps showing what it knows, with a button to check again. It only advises to connect again when the service refuses the access.

## 1.0.0 (2026-12-28)

The first version.

- Watches disks, USB sticks, network drives, Dropbox, Google Drive, OneDrive, Box, pCloud, Yandex Disk and MEGA from the system tray, and warns in time.
- Shows what takes up space in S3, Azure Blob and WebDAV storage, and deletes there.
- On Windows, also reads phones and cameras on a cable, and Linux inside Windows (WSL).
- Checks cloud accounts every hour, or as often as you choose, and one or all of them right away when you ask.
- Shows the trend, also in miniature above the lists, and what takes up space: a tree of every file with the icons of the system, the types of files, and a map with cushions, a sunburst, a flame graph, or a Hilbert or Moore curve, in four styles of colour or with colours, light and lines of your own.
- Shows folders before files, or everything by size. Can show the files of a folder together, give each level its own colour, and show sizes in bytes and times to the second.
- Finds the largest files, files by name, size or owner, and files with the same content, and shows what changes on the disk.
- Counts a file with several names once, and shows all its names.
- Leaves out files and folders by name, size or age.
- Shows who has access to a folder, and what it would cost at a storage service.
- On Windows, reads NTFS disks faster as administrator, and recovers deleted files from NTFS, FAT and exFAT disks.
- On Windows, shows, makes and deletes shadow copies, and shrinks virtual disks (VHD and VHDX).
- On Windows, opens a folder from the menu of File Explorer, and shows that menu itself for files.
- Open, move, compress and delete files, give folders the date of their newest file, save lists as CSV or JSON (also from a script, or straight to another program), and run commands of your own.
- Claude can suggest what can go, answer questions about files and folders, and propose what to delete, which only happens when you agree.
- Clean up disks and Dropbox from the app, and open or empty the recycle bin.
- Drag to change the order of the list.
- Right-click disks, accounts, files and folders for what you can do with them.
- Makes columns as wide as what is in them.
- Can run from a USB stick, and then keeps everything there.
- In 20 languages.
