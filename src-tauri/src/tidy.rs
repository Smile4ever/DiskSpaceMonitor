//! Small jobs on files and folders.
use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

fn each(path: &Path, work: &impl Fn(&Path) -> Result<(), String>) -> Result<(), String> {
    if !path.is_dir() {
        return work(path);
    }
    for entry in fs::read_dir(path).map_err(|e| e.to_string())?.flatten() {
        // Not into a link: that leads to another place.
        if entry.file_type().is_ok_and(|t| !t.is_symlink()) {
            each(&entry.path(), work)?;
        }
    }
    Ok(())
}

/// Forgets that files came from the internet, so that Windows does not warn about them any more.
pub fn unmark(path: &Path) -> Result<(), String> {
    if !cfg!(windows) {
        return Err(crate::shell::NOT_HERE.into());
    }
    each(path, &|file| {
        let mut mark = file.as_os_str().to_owned();
        mark.push(":Zone.Identifier");
        match fs::remove_file(mark) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    })
}

/// Gives a folder a date of change, in seconds since 1970.
pub fn date(folder: &Path, seconds: u32) -> Result<(), String> {
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        // To change the date only, and FILE_FLAG_BACKUP_SEMANTICS because it is a folder.
        fs::OpenOptions::new().access_mode(0x100).share_mode(7).custom_flags(0x0200_0000).open(folder)
    };
    #[cfg(unix)]
    let file = File::open(folder);
    let time = UNIX_EPOCH + Duration::from_secs(seconds.into());
    file.and_then(|f: File| f.set_modified(time)).map_err(|e| e.to_string())
}

#[cfg(not(windows))]
pub fn sparsify(_: &Path) -> Result<(), String> {
    Err(crate::shell::NOT_HERE.into())
}

/// Lets long pieces of zeros in a file take no room. The content stays the same.
#[cfg(windows)]
pub fn sparsify(path: &Path) -> Result<(), String> {
    each(path, &|file| gaps(file).map_err(|e| e.to_string()))
}

#[cfg(windows)]
fn gaps(path: &Path) -> std::io::Result<()> {
    use std::io::Read;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Ioctl::{FILE_ZERO_DATA_INFORMATION, FSCTL_SET_SPARSE, FSCTL_SET_ZERO_DATA};
    use windows::Win32::System::IO::DeviceIoControl;
    /// The smallest piece that NTFS can leave out.
    const PIECE: usize = 64 * 1024;
    // Nobody else may change it meanwhile.
    let mut file = fs::OpenOptions::new().read(true).write(true).share_mode(1).open(path)?;
    let changed = file.metadata()?.modified()?;
    let handle = HANDLE(file.as_raw_handle());
    let clear = |from: u64, to: u64| {
        let part = FILE_ZERO_DATA_INFORMATION { FileOffset: from as i64, BeyondFinalZero: to as i64 };
        let size = size_of_val(&part) as u32;
        // SAFETY: the structure is as long as is said and lives longer than the call.
        unsafe { DeviceIoControl(handle, FSCTL_SET_ZERO_DATA, Some((&raw const part).cast()), size, None, 0, None, None) }
    };
    let mut room = vec![0u8; PIECE];
    let (mut at, mut start, mut sparse) = (0u64, None, false);
    loop {
        let mut long = 0;
        while long < PIECE {
            match file.read(&mut room[long..])? {
                0 => break,
                n => long += n,
            }
        }
        let empty = long == PIECE && room.iter().all(|b| *b == 0);
        if empty {
            if !sparse {
                // SAFETY: a question without a buffer.
                unsafe { DeviceIoControl(handle, FSCTL_SET_SPARSE, None, 0, None, 0, None, None) }?;
                sparse = true;
            }
            start.get_or_insert(at);
        } else if let Some(from) = start.take() {
            clear(from, at)?;
        }
        if long < PIECE {
            break;
        }
        at += PIECE as u64;
    }
    if sparse {
        file.set_modified(changed)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn does_small_jobs() {
        let folder = std::env::temp_dir().join(format!("disk-space-monitor-tidy-{}", std::process::id()));
        fs::create_dir_all(folder.join("in")).unwrap();
        let file = folder.join("in").join("file");
        let mut content = vec![0u8; 3 << 20];
        content[1 << 20..(1 << 20) + 100].fill(7);
        content.extend([5; 10]);
        fs::write(&file, &content).unwrap();
        date(&folder, 1_000_000_000).unwrap();
        assert_eq!(fs::metadata(&folder).unwrap().modified().unwrap(), UNIX_EPOCH + Duration::from_secs(1_000_000_000));
        if cfg!(windows) {
            let mark = folder.join("in").join("file:Zone.Identifier");
            fs::write(&mark, "[ZoneTransfer]\r\nZoneId=3").unwrap();
            unmark(&folder).unwrap();
            assert!(!mark.exists());
            let size = || crate::scan::read_disk(&folder, &Default::default(), &Default::default()).sum().size;
            let before = size();
            sparsify(&folder).unwrap();
            assert!(size() < before / 4, "{} of {before}", size());
        }
        assert_eq!(fs::read(&file).unwrap(), content);
        fs::remove_dir_all(folder).unwrap();
    }
}
