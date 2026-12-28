//! Virtual disks (.vhd and .vhdx) only grow by themselves. This gives back the room that is not in use any more.
use std::path::Path;
use windows::core::HSTRING;
use windows::Win32::Foundation::{CloseHandle, ERROR_ACCESS_DENIED, ERROR_SHARING_VIOLATION, HANDLE, WIN32_ERROR};
use windows::Win32::Storage::Vhd::{
    AttachVirtualDisk, CompactVirtualDisk, DetachVirtualDisk, OpenVirtualDisk, ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER,
    ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY, COMPACT_VIRTUAL_DISK_FLAG_NONE, DETACH_VIRTUAL_DISK_FLAG_NONE,
    OPEN_VIRTUAL_DISK_FLAG_NONE, VIRTUAL_DISK_ACCESS_ATTACH_RO, VIRTUAL_DISK_ACCESS_DETACH, VIRTUAL_DISK_ACCESS_MASK,
    VIRTUAL_DISK_ACCESS_METAOPS, VIRTUAL_STORAGE_TYPE,
};

struct Open(HANDLE);
impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: only this owns the handle.
        let _ = unsafe { CloseHandle(self.0) };
    }
}

fn result(error: WIN32_ERROR) -> Result<(), String> {
    match error {
        WIN32_ERROR(0) => Ok(()),
        ERROR_SHARING_VIOLATION => Err("This virtual disk is in use.".into()),
        ERROR_ACCESS_DENIED => Err("Only an administrator may do this.".into()),
        e => Err(e.to_hresult().message()),
    }
}

fn open(path: &Path, access: VIRTUAL_DISK_ACCESS_MASK) -> Result<Open, String> {
    let mut handle = HANDLE::default();
    // Which kind it is, Windows sees by itself.
    let kind = VIRTUAL_STORAGE_TYPE::default();
    // SAFETY: everything lives longer than the call.
    result(unsafe { OpenVirtualDisk(&kind, &HSTRING::from(path), access, OPEN_VIRTUAL_DISK_FLAG_NONE, None, &mut handle) })?;
    Ok(Open(handle))
}

pub fn compact(path: &Path) -> Result<(), String> {
    let extension = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    if !matches!(extension.as_str(), "vhd" | "vhdx") {
        return Err("This is not a virtual disk.".into());
    }
    // Attached, Windows can see in the files on it what is free. That needs an administrator.
    let looks =
        VIRTUAL_DISK_ACCESS_MASK(VIRTUAL_DISK_ACCESS_METAOPS.0 | VIRTUAL_DISK_ACCESS_ATTACH_RO.0 | VIRTUAL_DISK_ACCESS_DETACH.0);
    let shrink = |disk: &Open| {
        // SAFETY: the disk is open; without `overlapped` this waits until it is done.
        result(unsafe { CompactVirtualDisk(disk.0, COMPACT_VIRTUAL_DISK_FLAG_NONE, None, None) })
    };
    if crate::shell::elevated() {
        let disk = open(path, looks)?;
        let flags = ATTACH_VIRTUAL_DISK_FLAG_READ_ONLY | ATTACH_VIRTUAL_DISK_FLAG_NO_DRIVE_LETTER;
        // SAFETY: the disk is open, and detached again below.
        if unsafe { AttachVirtualDisk(disk.0, None, flags, 0, None, None) } == WIN32_ERROR(0) {
            let done = shrink(&disk);
            // SAFETY: as above.
            let _ = unsafe { DetachVirtualDisk(disk.0, DETACH_VIRTUAL_DISK_FLAG_NONE, 0) };
            return done;
        }
    }
    shrink(&open(path, VIRTUAL_DISK_ACCESS_METAOPS)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Seek, SeekFrom, Write};

    #[test]
    fn shrinks_a_virtual_disk() {
        use windows::Win32::Storage::Vhd::{
            CreateVirtualDisk, CREATE_VIRTUAL_DISK_FLAG_NONE, CREATE_VIRTUAL_DISK_PARAMETERS, CREATE_VIRTUAL_DISK_VERSION_2,
            VIRTUAL_DISK_ACCESS_NONE,
        };
        let path = std::env::temp_dir().join(format!("disk-space-monitor-{}.vhdx", std::process::id()));
        let mut wish = CREATE_VIRTUAL_DISK_PARAMETERS { Version: CREATE_VIRTUAL_DISK_VERSION_2, ..Default::default() };
        wish.Anonymous.Version2.MaximumSize = 64 << 20;
        let (kind, mut handle) = (VIRTUAL_STORAGE_TYPE::default(), HANDLE::default());
        // SAFETY: everything lives longer than the call.
        let made = unsafe {
            CreateVirtualDisk(
                &kind,
                &HSTRING::from(path.as_path()),
                VIRTUAL_DISK_ACCESS_NONE,
                None,
                CREATE_VIRTUAL_DISK_FLAG_NONE,
                0,
                &wish,
                None,
                &mut handle,
            )
        };
        assert_eq!(made, WIN32_ERROR(0));
        let open = Open(handle);
        assert_eq!(compact(&path), Err("This virtual disk is in use.".into()));
        drop(open);
        compact(&path).unwrap();
        assert!(compact(&path.with_extension("txt")).is_err());
        // Something that only has the name of one is left as it is.
        let mut file = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        file.seek(SeekFrom::Start(0)).unwrap();
        file.write_all(&[7; 1 << 20]).unwrap();
        drop(file);
        assert!(compact(&path).is_err());
        std::fs::remove_file(&path).unwrap();
    }
}
