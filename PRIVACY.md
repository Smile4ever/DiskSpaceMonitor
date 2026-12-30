# Privacy

Disk Space Monitor has no server, no account of its own, no advertising and no tracking. The maker of the app gets nothing from you.

## What stays on your computer

- Your settings, and the history of free space per disk and account.
- Access to the cloud accounts you connect, in the file `rclone.conf`. Anyone who has this file can use that access, so keep it private. Your password is never in it: you sign in on the website of the service, or for MEGA in the app, which passes the password on once and does not keep it. Only for S3, Azure Blob and WebDAV are the keys or password that you fill in kept there.
- The lists of files in your cloud accounts, for Google Drive only if you allow it: names, sizes and dates.

They are in the data folder of the app; [where that is](docs/development.md#data). Disconnecting an account removes its access and its list of files from your computer. You can also withdraw the access in the settings of the service itself.

## What goes over the internet

- **To Dropbox, Google, Microsoft, Box, pCloud, Yandex or MEGA**, only for accounts you connect: questions about the free space, your mail address and the list of files (for Google Drive only if you allow it). When you delete something from Dropbox in the app, that too.
- **To the server of your S3, Azure Blob or WebDAV storage**, only if you connect it: your keys, and questions about the free space and the list of files. When you delete something there, that too.
- **To Anthropic**, only when you ask Claude something or start an analysis: names, sizes and dates of files and folders, and your questions. Never what is in a file. This goes through Claude Code with your own account, so [Anthropic's terms](https://www.anthropic.com/legal/privacy) apply.
- **To GitHub**, once a day: whether there is a new version.

The app never downloads your files, whichever service it is.

## Google Drive

The app asks for the smallest permission that shows how much room is left (`drive.file`). It uses it for the free space and your mail address only, and cannot see the files you already have. This information stays on your computer and is not shared with anyone, not with Anthropic either.

If Google Drive is also on this computer, the app shows the files from that folder, as it does for any disk. That asks Google for nothing.

Only if you tick "Also show the files" when you connect the account, it asks for `drive.metadata.readonly` instead: the names, sizes and dates of your files, but not what is in them. That list stays on your computer too, unless you ask Claude something about this account; then the part above about Anthropic applies.

## Questions

Open an [issue on GitHub](https://github.com/Smile4ever/DiskSpaceMonitor/issues). Do not put private information in it.
