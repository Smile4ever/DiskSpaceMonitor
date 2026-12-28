//! The disks of this computer, what is plugged in, and network drives.
use crate::monitor::{Disk, Kind};
use sysinfo::Disks;

const GB: f64 = 1024.0 * 1024.0 * 1024.0;

/// File systems that are not a disk, or that are always full.
const SKIP: [&str; 8] = ["tmpfs", "devtmpfs", "overlay", "squashfs", "iso9660", "efivarfs", "udf", "autofs"];

/// Disks inside the computer and plugged into it. Quick; network drives are apart.
pub fn list() -> Vec<Disk> {
    let mut seen = Vec::new();
    let mut result = Vec::new();
    let Ok(disks) = Disks::new_with_refreshed_list() else { return result };
    for disk in disks.iter() {
        let mount = disk.mount_point().to_string_lossy().into_owned();
        let system = disk.file_system().to_string_lossy().to_lowercase();
        let device = disk.name().to_string_lossy().into_owned();
        if disk.total_space() == 0 || SKIP.contains(&system.as_str()) {
            continue;
        }
        let id = if cfg!(windows) { mount.trim_end_matches('\\').to_string() } else { mount.clone() };
        let removable = disk.is_removable() || is_usb(&id);
        // The small partition that starts the computer is of no use to anybody.
        if system == "vfat" && !removable {
            continue;
        }
        // macOS splits its own disk into several volumes that share their space.
        if cfg!(target_os = "macos") && mount.starts_with("/System/") {
            continue;
        }
        // Linux can mount one device in several places.
        if cfg!(target_os = "linux") {
            if seen.contains(&device) {
                continue;
            }
            seen.push(device.clone());
        }
        result.push(Disk {
            id,
            label: if cfg!(target_os = "linux") { String::new() } else { device },
            kind: if removable { Kind::Removable } else { Kind::Fixed },
            free: disk.available_space() as f64 / GB,
            total: disk.total_space() as f64 / GB,
        });
    }
    result.sort_by(|a, b| (a.kind != Kind::Fixed, &a.id).cmp(&(b.kind != Kind::Fixed, &b.id)));
    result
}

/// Changes when something is plugged in or taken out. Does not touch the disks themselves.
pub fn signature() -> String {
    #[cfg(windows)]
    {
        // SAFETY: only returns a number.
        unsafe { windows::Win32::Storage::FileSystem::GetLogicalDrives() }.to_string()
    }
    #[cfg(target_os = "linux")]
    {
        std::fs::read_to_string("/proc/self/mounts").unwrap_or_default()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let mut names: Vec<_> = std::fs::read_dir("/Volumes").into_iter().flatten().flatten().map(|e| e.file_name()).collect();
        names.sort();
        format!("{names:?}")
    }
}

/// Windows calls an external hard disk a fixed one.
#[cfg(windows)]
fn is_usb(id: &str) -> bool {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{
        BusTypeMmc, BusTypeSd, BusTypeUsb, CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE,
        OPEN_EXISTING,
    };
    use windows::Win32::System::Ioctl::{
        PropertyStandardQuery, StorageDeviceProperty, IOCTL_STORAGE_QUERY_PROPERTY, STORAGE_DEVICE_DESCRIPTOR,
        STORAGE_PROPERTY_QUERY,
    };
    use windows::Win32::System::IO::DeviceIoControl;
    let query =
        STORAGE_PROPERTY_QUERY { PropertyId: StorageDeviceProperty, QueryType: PropertyStandardQuery, ..Default::default() };
    let mut answer = STORAGE_DEVICE_DESCRIPTOR::default();
    // SAFETY: both structures outlive the call and their sizes are passed along; asks for no access to the data.
    unsafe {
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
        let path = HSTRING::from(format!("\\\\.\\{id}"));
        let Ok(device) = CreateFileW(&path, 0, share, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None) else {
            return false;
        };
        let result = DeviceIoControl(
            device,
            IOCTL_STORAGE_QUERY_PROPERTY,
            Some(std::ptr::from_ref(&query).cast()),
            size_of_val(&query) as u32,
            Some(std::ptr::from_mut(&mut answer).cast()),
            size_of_val(&answer) as u32,
            None,
            None,
        );
        let _ = CloseHandle(device);
        result.is_ok() && [BusTypeUsb, BusTypeSd, BusTypeMmc].contains(&answer.BusType)
    }
}
#[cfg(not(windows))]
fn is_usb(_: &str) -> bool {
    false
}

/// Network drives, Linux inside Windows, and phones. Can take long when a server does not answer.
#[cfg(windows)]
pub fn networks() -> Vec<Disk> {
    use windows::core::{HSTRING, PWSTR};
    use windows::Win32::NetworkManagement::WNet::WNetGetConnectionW;
    use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives};
    const REMOTE: u32 = 4;
    let mut result = Vec::new();
    // SAFETY: every buffer outlives the call that fills it.
    unsafe {
        let drives = GetLogicalDrives();
        for letter in (0..26u8).filter(|i| drives & (1 << i) != 0).map(|i| (b'A' + i) as char) {
            let id = format!("{letter}:");
            let root = HSTRING::from(format!("{id}\\"));
            if GetDriveTypeW(&root) != REMOTE {
                continue;
            }
            let (mut free, mut total) = (0u64, 0u64);
            if GetDiskFreeSpaceExW(&root, Some(&mut free), Some(&mut total), None).is_err() || total == 0 {
                continue;
            }
            let mut name = [0u16; 1024];
            let mut length = name.len() as u32;
            let known = WNetGetConnectionW(&HSTRING::from(&id), Some(PWSTR(name.as_mut_ptr())), &mut length).is_ok();
            let end = name.iter().position(|c| *c == 0).unwrap_or(0);
            let label = if known { String::from_utf16_lossy(&name[..end]) } else { String::new() };
            result.push(Disk { id, label, kind: Kind::Network, free: free as f64 / GB, total: total as f64 / GB });
        }
    }
    result.extend(crate::wsl::list());
    result.extend(crate::phones::list());
    result
}

/// Network drives. Asks df, which can be stopped when a server does not answer.
#[cfg(not(windows))]
pub fn networks() -> Vec<Disk> {
    let mut command = std::process::Command::new("df");
    if cfg!(target_os = "macos") {
        command.args(["-Pk", "-T", "smbfs,nfs,afpfs,webdav"]);
    } else {
        command.args(["-Pk", "-t", "nfs", "-t", "nfs4", "-t", "cifs", "-t", "smb3", "-t", "fuse.sshfs"]);
    }
    let limit = std::time::Duration::from_secs(20);
    let output = crate::process::run(&mut command, String::new(), limit, &std::sync::atomic::AtomicBool::new(false));
    output.map(|o| parse_df(&o.text)).unwrap_or_default()
}

pub fn parse_df(text: &str) -> Vec<Disk> {
    let row = |line: &str| {
        // Names can hold spaces, so look for the percentage: three numbers before it, the folder after it.
        let words: Vec<&str> = line.split(' ').filter(|w| !w.is_empty()).collect();
        let at = words.iter().rposition(|w| w.strip_suffix('%').is_some_and(|n| n.parse::<u32>().is_ok()))?;
        let size = |i: usize| words.get(at.checked_sub(i)?)?.parse::<f64>().ok().map(|k| k / 1024.0 / 1024.0);
        let (total, free) = (size(3)?, size(1)?);
        let id = words[at + 1..].join(" ");
        (total > 0.0 && !id.is_empty()).then(|| Disk { id, label: words[..at - 3].join(" "), kind: Kind::Network, free, total })
    };
    text.lines().skip(1).filter_map(row).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_df() {
        let text = "Filesystem 1024-blocks Used Available Capacity Mounted on\n//nas/my files 1048576000 524288000 524288000 50% /mnt/my nas\nbroken\n";
        let disks = parse_df(text);
        assert_eq!(disks.len(), 1);
        assert_eq!((disks[0].id.as_str(), disks[0].label.as_str()), ("/mnt/my nas", "//nas/my files"));
        assert_eq!((disks[0].total, disks[0].free), (1000.0, 500.0));
    }

    #[test]
    fn finds_the_disk_of_this_computer() {
        assert!(!signature().is_empty());
        let system = if cfg!(windows) { "C:" } else { "/" };
        if let Some(disk) = list().iter().find(|d| d.id == system) {
            assert!(disk.total >= disk.free && disk.total > 0.0);
        }
        networks();
    }
}
