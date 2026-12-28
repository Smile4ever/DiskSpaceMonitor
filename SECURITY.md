# Security

## Reporting a vulnerability

Please don't put the details in a public issue. On GitHub, open the *Security* tab of this repository and choose *Report a vulnerability*. If that button isn't there, open an issue that only says you found a security problem, and you will hear where to send the details.

Only the newest release gets fixes.

## How the app protects you

- Nothing is removed by itself. Only what you tick goes, and the app checks each item again just before.
- System folders and personal folders as a whole cannot be ticked, whatever Claude suggests. In the list of files they cannot be deleted, moved or compressed either (`Guard` in `scan.rs`).
- Deleting asks first. "Delete permanently" does not use the recycle bin. Before a copy becomes a link, both files are compared again.
- Commands of your own start without a command prompt in between, so the name of a file cannot add a command.
- Only the tools of Windows that need it ask for the rights of an administrator. The app itself runs without them, unless you choose *Start again as administrator* or turn on *Start as administrator*. It then reads disks directly, for speed and for deleted files, but never writes to them that way.
- In the menu of File Explorer, *Delete* goes through the app, which asks first. For what the system needs, *Delete* and *Cut* are not in that menu. What other programs added to it is up to them.
- Recovered files are saved in a folder that you choose. The app warns if that is on the same disk.
- The item in the menu of File Explorer is off until you turn it on. It is only for your own account, and goes when you uninstall the app.
- Claude has no tools: it cannot open files, start programs or delete anything. In an analysis it can only point at entries of the list it was given. In a conversation it can propose what to delete: the app leaves out what has to stay, shows the full paths, and does nothing until you click the button below them.
- OneDrive is read-only for the app, and of Google Drive it only sees the free space. Dropbox, Box, pCloud, Yandex Disk and MEGA have no permission for reading only; the app itself only deletes in Dropbox, and only what you tick.
- In S3, Azure Blob and WebDAV storage, what you delete is gone for good, unless the server keeps older versions. With a key that may only read, the app cannot delete anything there.
- Shadow copies can only be seen and deleted as administrator. The app asks first, and only deletes those of the disk you are looking at.
- Access to cloud accounts is in `rclone.conf`, in the data folder of the app. It is not encrypted, and that includes the keys and passwords of S3, Azure Blob and WebDAV: protect your user account.
- A new version is only installed when you ask for it, and only if it is signed with the key of this project.
