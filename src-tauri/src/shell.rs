//! What the system itself can do with files: icons, properties, a command prompt, and its own tools.
use serde::Serialize;
use std::path::Path;
use std::process::Command;

/// How a file looks in the file manager.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Look {
    /// A picture as a data address.
    pub icon: Option<String>,
    /// Such as "Text document", in the language of the system.
    pub kind: String,
}

pub const NOT_HERE: &str = "This does not work on this system.";

/// Starts a program in a window of its own.
fn window(command: &mut Command) -> Result<(), String> {
    #[cfg(windows)]
    {
        const CREATE_NEW_CONSOLE: u32 = 0x10;
        std::os::windows::process::CommandExt::creation_flags(command, CREATE_NEW_CONSOLE);
    }
    command.spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// A command prompt in a folder.
pub fn prompt(folder: &Path, power: bool) -> Result<(), String> {
    if cfg!(windows) {
        return window(Command::new(if power { "powershell.exe" } else { "cmd.exe" }).current_dir(folder));
    }
    if cfg!(target_os = "macos") {
        return window(Command::new("open").args(["-a", "Terminal"]).arg(folder));
    }
    let programs = ["x-terminal-emulator", "gnome-terminal", "konsole", "xfce4-terminal", "xterm"];
    programs.iter().find_map(|p| window(Command::new(p).current_dir(folder)).ok()).ok_or_else(|| NOT_HERE.into())
}

/// Splits a line in a program and its arguments; quotes keep a part together.
fn split(line: &str) -> Vec<String> {
    let (mut parts, mut part, mut quoted, mut any) = (Vec::new(), String::new(), false, false);
    for c in line.chars() {
        match c {
            '"' => (quoted, any) = (!quoted, true),
            c if c.is_whitespace() && !quoted => {
                if any {
                    parts.push(std::mem::take(&mut part));
                }
                any = false;
            }
            c => {
                part.push(c);
                any = true;
            }
        }
    }
    if any {
        parts.push(part);
    }
    parts
}

/// Runs a command of the user. The path is filled in per argument, so that no name can add a command.
pub fn run(line: &str, path: &Path) -> Result<(), String> {
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    let folder = if path.is_dir() { path } else { path.parent().unwrap_or(path) };
    let fill = |part: String| part.replace("%p", "\0").replace("%n", &name).replace('\0', &path.to_string_lossy());
    let mut parts = split(line).into_iter().map(fill);
    let program = parts.next().ok_or("There is no command.")?;
    window(Command::new(program).args(parts).current_dir(folder))
}

#[cfg(not(windows))]
pub use elsewhere::*;
#[cfg(windows)]
pub use here::*;

#[cfg(windows)]
mod here {
    use super::Look;
    use base64::Engine;
    use std::collections::BTreeMap;
    use std::ffi::c_void;
    use std::path::Path;
    use std::process::Command;
    use std::sync::Mutex;
    use windows::core::{w, HSTRING, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, LocalFree, HANDLE, HLOCAL, LUID};
    use windows::Win32::Graphics::Gdi::{
        DeleteObject, GetDC, GetDIBits, ReleaseDC, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP,
    };
    use windows::Win32::Security::Authorization::{ConvertSidToStringSidW, GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows::Win32::Security::{
        AdjustTokenPrivileges, GetLengthSid, GetTokenInformation, LookupAccountSidW, LookupPrivilegeValueW, TokenElevation,
        LUID_AND_ATTRIBUTES, OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_BACKUP_NAME, SE_PRIVILEGE_ENABLED,
        SID_NAME_USE, TOKEN_ADJUST_PRIVILEGES, TOKEN_ELEVATION, TOKEN_PRIVILEGES, TOKEN_QUERY,
    };
    use windows::Win32::Storage::FileSystem::{
        GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
    };
    use windows::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, WaitForSingleObject, PROCESS_SYNCHRONIZE,
    };
    use windows::Win32::UI::Shell::{
        SHEmptyRecycleBinW, SHGetFileInfoW, SHObjectProperties, SHQueryRecycleBinW, ShellExecuteW, SHFILEINFOW, SHGFI_ICON,
        SHGFI_LARGEICON, SHGFI_SMALLICON, SHGFI_TYPENAME, SHGFI_USEFILEATTRIBUTES, SHOP_FILEPATH, SHQUERYRBINFO,
    };
    use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO, SW_SHOWNORMAL};

    /// The pixels of an icon as a picture.
    fn picture(icon: HICON) -> Option<String> {
        /// Four bytes for each pixel, from top to bottom, and how wide and high it is.
        unsafe fn pixels(bitmap: HBITMAP) -> Option<(Vec<u8>, u32, u32)> {
            let screen = GetDC(None);
            let mut info = BITMAPINFO::default();
            info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
            // First only the size.
            let known = GetDIBits(screen, bitmap, 0, 0, None, &mut info, DIB_RGB_COLORS) != 0;
            let (w, h) = (info.bmiHeader.biWidth, info.bmiHeader.biHeight.abs());
            let mut data = Vec::new();
            let mut done = 0;
            if known && (1..=512).contains(&w) && (1..=512).contains(&h) {
                data = vec![0_u8; (w * h * 4) as usize];
                info = BITMAPINFO::default();
                info.bmiHeader = BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..BITMAPINFOHEADER::default()
                };
                done = GetDIBits(screen, bitmap, 0, h as u32, Some(data.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
            }
            ReleaseDC(None, screen);
            (done == h && done > 0).then_some((data, w as u32, h as u32))
        }
        // SAFETY: the bitmaps that GetIconInfo makes are deleted here, and used in between only.
        let (colour, mask) = unsafe {
            let mut info = ICONINFO::default();
            GetIconInfo(icon, &mut info).ok()?;
            let found = (pixels(info.hbmColor), pixels(info.hbmMask));
            let _ = DeleteObject(info.hbmColor.into());
            let _ = DeleteObject(info.hbmMask.into());
            found
        };
        let (mut data, w, h) = colour?;
        // An old icon says in its mask what can be seen through.
        if data.chunks(4).all(|p| p[3] == 0) {
            let mask = mask?.0;
            data.chunks_mut(4).zip(mask.chunks(4)).for_each(|(p, m)| p[3] = if m[0] == 0 { 255 } else { 0 });
        }
        data.chunks_mut(4).for_each(|p| p.swap(0, 2));
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, w, h);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().ok()?.write_image_data(&data).ok()?;
        Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(file)))
    }

    /// `real`: the icon of this very file, such as a program; otherwise only its name counts.
    pub fn look(path: &Path, folder: bool, real: bool, large: bool) -> Look {
        let mut info = SHFILEINFOW::default();
        let size = if large { SHGFI_LARGEICON } else { SHGFI_SMALLICON };
        let flags = SHGFI_ICON | SHGFI_TYPENAME | size | if real { Default::default() } else { SHGFI_USEFILEATTRIBUTES };
        let attributes = if folder { FILE_ATTRIBUTE_DIRECTORY } else { FILE_ATTRIBUTE_NORMAL };
        // SAFETY: the structure is as long as is said; the icon is ours to destroy.
        unsafe {
            let bytes = size_of::<SHFILEINFOW>() as u32;
            if SHGetFileInfoW(&HSTRING::from(path), attributes, Some(&mut info), bytes, flags) == 0 {
                return Look::default();
            }
            let icon = picture(info.hIcon);
            let _ = DestroyIcon(info.hIcon);
            let end = info.szTypeName.iter().position(|c| *c == 0).unwrap_or(0);
            Look { icon, kind: String::from_utf16_lossy(&info.szTypeName[..end]) }
        }
    }

    /// The icons come from extensions of other programs, that want COM.
    pub fn with_com<T>(work: impl FnOnce() -> T) -> T {
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
        // SAFETY: ended on the same thread, only when it was started.
        let started = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let result = work();
        if started {
            unsafe { CoUninitialize() };
        }
        result
    }

    /// Must be called on the thread of the windows, which keeps the sheet alive.
    pub fn properties(path: &Path) -> Result<(), String> {
        // SAFETY: a plain call; Windows copies the path.
        let shown = unsafe { SHObjectProperties(None, SHOP_FILEPATH, &HSTRING::from(path), PCWSTR::null()) };
        if shown.as_bool() {
            Ok(())
        } else {
            Err("This file is gone.".into())
        }
    }

    /// Who owns a file.
    pub fn owner(path: &Path) -> Option<String> {
        let (mut sid, mut descriptor) = (PSID::default(), PSECURITY_DESCRIPTOR::default());
        // SAFETY: the sid lies in the descriptor, which is freed after its last use.
        unsafe {
            let path = HSTRING::from(path);
            let asked = OWNER_SECURITY_INFORMATION;
            let answer = GetNamedSecurityInfoW(&path, SE_FILE_OBJECT, asked, Some(&mut sid), None, None, None, &mut descriptor);
            if answer.is_err() {
                return None;
            }
            let found = account(sid);
            LocalFree(Some(HLOCAL(descriptor.0)));
            found
        }
    }

    /// The name of an account. Asking Windows can take long, so every answer is kept.
    ///
    /// # Safety
    /// `sid` must point to a whole one.
    pub unsafe fn account(sid: PSID) -> Option<String> {
        static KNOWN: Mutex<BTreeMap<Vec<u8>, String>> = Mutex::new(BTreeMap::new());
        let bytes = std::slice::from_raw_parts(sid.0.cast::<u8>(), GetLengthSid(sid) as usize).to_vec();
        let known = || KNOWN.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(name) = known().get(&bytes) {
            return Some(name.clone());
        }
        let (mut name, mut domain) = ([0_u16; 256], [0_u16; 256]);
        let (mut name_len, mut domain_len, mut kind) = (256, 256, SID_NAME_USE::default());
        let (to, at) = (PWSTR(name.as_mut_ptr()), PWSTR(domain.as_mut_ptr()));
        let text = |t: &[u16], n: u32| String::from_utf16_lossy(&t[..(n as usize).min(t.len())]);
        let found = if LookupAccountSidW(None, sid, Some(to), &mut name_len, Some(at), &mut domain_len, &mut kind).is_ok() {
            let (name, domain) = (text(&name, name_len), text(&domain, domain_len));
            if domain.is_empty() {
                name
            } else {
                format!("{domain}\\{name}")
            }
        } else {
            // Of an account that is gone only the number is left.
            let mut number = PWSTR::null();
            ConvertSidToStringSidW(sid, &mut number).ok()?;
            let found = number.to_string().ok();
            LocalFree(Some(HLOCAL(number.0.cast())));
            found?
        };
        known().insert(bytes, found.clone());
        Some(found)
    }

    /// The account that stands for everybody, in the language of Windows.
    pub fn everyone() -> String {
        let sid: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0];
        // SAFETY: this is S-1-1-0, whole.
        unsafe { account(PSID(sid.as_ptr().cast_mut().cast())) }.unwrap_or_default()
    }

    /// The keys of the menu of folders and of disks.
    const MENUS: [&str; 2] =
        [r"HKCU\Software\Classes\Directory\shell\DiskSpaceMonitor", r"HKCU\Software\Classes\Drive\shell\DiskSpaceMonitor"];

    fn registry(arguments: &[&str]) -> bool {
        const NO_WINDOW: u32 = 0x0800_0000;
        let mut command = Command::new("reg.exe");
        std::os::windows::process::CommandExt::creation_flags(command.args(arguments), NO_WINDOW);
        command.output().is_ok_and(|o| o.status.success())
    }

    /// Whether this app is in the menu that File Explorer has for a folder.
    pub fn in_menu() -> bool {
        registry(&["query", MENUS[0]])
    }

    pub fn set_in_menu(on: bool, title: &str) -> Result<(), String> {
        let program = std::env::current_exe().map_err(|e| e.to_string())?.to_string_lossy().into_owned();
        for key in MENUS {
            if !on {
                registry(&["delete", key, "/f"]);
                continue;
            }
            // The dot keeps the last \ of C:\ away from the quote.
            let command = format!("\"{program}\" {} \"%1\\.\"", super::OPEN);
            let done = registry(&["add", key, "/ve", "/d", title, "/f"])
                && registry(&["add", key, "/v", "Icon", "/d", &program, "/f"])
                && registry(&["add", &format!("{key}\\command"), "/ve", "/d", &command, "/f"]);
            if !done {
                return Err("Windows did not accept this change.".into());
            }
        }
        Ok(())
    }

    /// Which file it really is: two names can be the same file.
    pub fn identity(file: &std::fs::File) -> Option<(u64, u64)> {
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        let handle = HANDLE(std::os::windows::io::AsRawHandle::as_raw_handle(file));
        // SAFETY: the handle is open as long as `file` is.
        unsafe { GetFileInformationByHandle(handle, &mut info) }.ok()?;
        Some((info.dwVolumeSerialNumber.into(), u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow)))
    }

    /// How many items are in the recycle bin of a disk, and their size in bytes.
    pub fn bin(root: &Path) -> Option<(u64, u64)> {
        let mut info = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..SHQUERYRBINFO::default() };
        // SAFETY: the structure is as long as it says.
        unsafe { SHQueryRecycleBinW(&HSTRING::from(root), &mut info) }.ok()?;
        Some((info.i64NumItems.max(0) as u64, info.i64Size.max(0) as u64))
    }

    /// Windows asks for confirmation itself.
    pub fn empty_bin(root: &Path) -> Result<(), String> {
        // SAFETY: a plain call.
        unsafe { SHEmptyRecycleBinW(None, &HSTRING::from(root), 0) }.map_err(|e| e.message())
    }

    fn start(program: PCWSTR, arguments: &str, admin: bool) -> Result<(), String> {
        let verb = if admin { w!("runas") } else { w!("open") };
        // SAFETY: plain texts that live longer than the call.
        let answer = unsafe { ShellExecuteW(None, verb, program, &HSTRING::from(arguments), None, SW_SHOWNORMAL) };
        // Above 32 means that it went well; this is how Windows says it.
        if answer.0 as usize > 32 {
            Ok(())
        } else {
            Err("Not started.".into())
        }
    }

    /// The tools of Windows. Those that change something ask for the rights of an administrator.
    pub fn tool(name: &str, disk: &str) -> Result<(), String> {
        // Only a letter: this becomes part of a command.
        let letter = disk.chars().next().filter(char::is_ascii_alphabetic).unwrap_or('C');
        match name {
            "bin" => start(w!("shell:RecycleBinFolder"), "", false),
            "cleanup" => start(w!("cleanmgr.exe"), &format!("/d {letter}:"), false),
            "programs" => start(w!("ms-settings:appsfeatures"), "", false),
            "storage" => start(w!("ms-settings:storagesense"), "", false),
            "defragment" => start(w!("dfrgui.exe"), "", false),
            "restore" => start(w!("SystemPropertiesProtection.exe"), "", false),
            "profiles" => start(w!("rundll32.exe"), "sysdm.cpl,EditUserProfiles", false),
            "memory" => start(w!("SystemPropertiesPerformance.exe"), "", false),
            "check" => start(w!("cmd.exe"), &format!("/k chkdsk {letter}:"), true),
            "components" => start(w!("cmd.exe"), "/k dism.exe /Online /Cleanup-Image /StartComponentCleanup", true),
            "hibernate" => start(w!("cmd.exe"), "/k powercfg.exe /hibernate off", true),
            _ => Err("Not started.".into()),
        }
    }

    /// Compresses a file, or everything in a folder, the way Windows can read without unpacking.
    pub fn compress(path: &Path, how: &str) -> Result<(), String> {
        const NO_WINDOW: u32 = 0x0800_0000;
        let run = |arguments: &[&str]| {
            let mut command = Command::new("compact.exe");
            command.args(arguments).args(["/i", "/f", "/q"]);
            if path.is_dir() {
                let mut to = std::ffi::OsString::from("/s:");
                to.push(path);
                command.arg(to).arg("*");
            } else {
                command.arg(path);
            }
            std::os::windows::process::CommandExt::creation_flags(&mut command, NO_WINDOW);
            let answer = command.output().map_err(|e| e.to_string())?;
            if answer.status.success() {
                Ok(())
            } else {
                Err("Not compressed.".to_string())
            }
        };
        match how {
            "none" => run(&["/u", "/exe"]).and(run(&["/u"])),
            "ntfs" => run(&["/c"]),
            "xpress4k" => run(&["/c", "/exe:xpress4k"]),
            "xpress8k" => run(&["/c", "/exe:xpress8k"]),
            "xpress16k" => run(&["/c", "/exe:xpress16k"]),
            "lzx" => run(&["/c", "/exe:lzx"]),
            _ => Err("Not compressed.".into()),
        }
    }

    pub fn elevated() -> bool {
        let mut token = HANDLE::default();
        // SAFETY: the token is closed here; the structure is as long as is said.
        unsafe {
            if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
                return false;
            }
            let (mut info, mut long) = (TOKEN_ELEVATION::default(), 0);
            let size = size_of::<TOKEN_ELEVATION>() as u32;
            let room = std::ptr::from_mut(&mut info).cast::<c_void>();
            let known = GetTokenInformation(token, TokenElevation, Some(room), size, &mut long).is_ok();
            let _ = CloseHandle(token);
            known && info.TokenIsElevated != 0
        }
    }

    /// An administrator may read folders of others, but has to say so.
    pub fn read_everything() {
        let mut token = HANDLE::default();
        // SAFETY: the token is closed here.
        unsafe {
            if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).is_err() {
                return;
            }
            let mut id = LUID::default();
            if LookupPrivilegeValueW(None, SE_BACKUP_NAME, &mut id).is_ok() {
                let one = LUID_AND_ATTRIBUTES { Luid: id, Attributes: SE_PRIVILEGE_ENABLED };
                let wish = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [one] };
                let _ = AdjustTokenPrivileges(token, false, Some(&wish), 0, None, None);
            }
            let _ = CloseHandle(token);
        }
    }

    /// Starts this app again as administrator; the new one waits for this one to end.
    pub fn elevate() -> Result<(), String> {
        let program = HSTRING::from(std::env::current_exe().map_err(|e| e.to_string())?.as_path());
        start(PCWSTR(program.as_ptr()), &format!("{} {}", super::AFTER, std::process::id()), true)
    }

    pub fn wait_for(process: u32) {
        // SAFETY: the handle is closed here.
        unsafe {
            if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, process) {
                WaitForSingleObject(handle, 10_000);
                let _ = CloseHandle(handle);
            }
        }
    }
}

/// With this argument and a number, the app first waits for that process to end.
pub const AFTER: &str = "--after";
/// With this argument and a folder, the app shows that folder.
pub const OPEN: &str = "--open";
/// With this argument, a folder and a file, the app saves the list of that folder and ends.
pub const SAVE: &str = "--save";
/// The same, for files with the same content and for who may do what.
pub const SAVE_TWINS: &str = "--save-duplicates";
pub const SAVE_RIGHTS: &str = "--save-permissions";

/// Lets the app write to the window with the command it was started from. When the output goes to a file or to
/// another program, that works already.
pub fn console() {
    #[cfg(windows)]
    {
        use windows::Win32::System::Console::{AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE};
        // SAFETY: plain calls.
        unsafe {
            if GetStdHandle(STD_OUTPUT_HANDLE).map_or(true, |h| h.is_invalid() || h.0.is_null()) {
                let _ = AttachConsole(ATTACH_PARENT_PROCESS);
            }
        }
    }
}

#[cfg(not(windows))]
mod elsewhere {
    use super::{Look, NOT_HERE};
    use std::path::Path;

    pub fn look(_: &Path, _: bool, _: bool, _: bool) -> Look {
        Look::default()
    }
    pub fn with_com<T>(work: impl FnOnce() -> T) -> T {
        work()
    }
    pub fn properties(_: &Path) -> Result<(), String> {
        Err(NOT_HERE.into())
    }
    pub fn owner(path: &Path) -> Option<String> {
        std::fs::symlink_metadata(path).ok().map(|m| std::os::unix::fs::MetadataExt::uid(&m).to_string())
    }
    pub fn identity(file: &std::fs::File) -> Option<(u64, u64)> {
        use std::os::unix::fs::MetadataExt;
        file.metadata().ok().map(|m| (m.dev(), m.ino()))
    }
    pub fn bin(_: &Path) -> Option<(u64, u64)> {
        None
    }
    pub fn empty_bin(_: &Path) -> Result<(), String> {
        Err(NOT_HERE.into())
    }
    pub fn tool(_: &str, _: &str) -> Result<(), String> {
        Err(NOT_HERE.into())
    }
    pub fn compress(_: &Path, _: &str) -> Result<(), String> {
        Err(NOT_HERE.into())
    }
    pub fn in_menu() -> bool {
        false
    }
    pub fn set_in_menu(_: bool, _: &str) -> Result<(), String> {
        Err(NOT_HERE.into())
    }
    pub fn elevated() -> bool {
        false
    }
    pub fn read_everything() {}
    pub fn elevate() -> Result<(), String> {
        Err(NOT_HERE.into())
    }
    pub fn wait_for(_: u32) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_a_command() {
        assert_eq!(split(r#" "C:\Program Files\a.exe" /x  "%p" y"#), ["C:\\Program Files\\a.exe", "/x", "%p", "y"]);
        assert_eq!(split(r#"a """#), ["a", ""]);
        assert!(split("  ").is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn knows_how_files_look() {
        with_com(|| {
            for (name, folder, large) in [("a.txt", false, false), ("a.txt", false, true), ("folder", true, false)] {
                let look = look(Path::new(name), folder, false, large);
                assert!(look.icon.is_some_and(|i| i.len() > 200), "{name}");
                assert!(!look.kind.is_empty());
            }
        });
        assert!(owner(&std::env::temp_dir()).is_some_and(|o| o.contains('\\')));
    }
}
