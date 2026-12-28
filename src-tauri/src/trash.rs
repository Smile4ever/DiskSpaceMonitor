//! Moves files and folders to the recycle bin or elsewhere, and deletes them, with the system's own means.
use std::path::Path;

/// Windows shows its own question when something does not fit in the recycle bin.
pub fn trash(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    return operate(path, Goal::Bin);
    #[cfg(not(windows))]
    bin(path)
}

/// For good. The window asks first.
pub fn delete(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    return operate(path, Goal::Gone);
    #[cfg(not(windows))]
    if path.is_dir() && !path.is_symlink() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) }
        .map_err(|e| e.to_string())
}

/// To another folder, also on another disk.
pub fn move_to(path: &Path, folder: &Path) -> Result<(), String> {
    let to = folder.join(path.file_name().ok_or("not moved")?);
    if to.exists() {
        return Err("There is something with this name already.".into());
    }
    #[cfg(windows)]
    return operate(path, Goal::To(folder));
    #[cfg(not(windows))]
    {
        // `mv` also knows the way to another disk.
        let output = std::process::Command::new("mv").args(["-n", "--"]).args([path, &to]).output().map_err(|e| e.to_string())?;
        if output.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
        }
    }
}

#[cfg(windows)]
#[derive(Clone, Copy)]
enum Goal<'a> {
    Bin,
    Gone,
    To(&'a Path),
}

#[cfg(windows)]
fn operate(path: &Path, goal: Goal) -> Result<(), String> {
    use windows::core::HSTRING;
    use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{
        FileOperation, IFileOperation, IShellItem, SHCreateItemFromParsingName, FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE,
        FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_WANTNUKEWARNING,
    };

    fn run(path: &Path, goal: Goal) -> windows::core::Result<bool> {
        // SAFETY: plain COM calls on a thread that initialised COM; every object ends before CoUninitialize.
        unsafe {
            let operation: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)?;
            operation.SetOperationFlags(match goal {
                Goal::Bin => FOF_ALLOWUNDO | FOF_WANTNUKEWARNING | FOFX_RECYCLEONDELETE | FOFX_ADDUNDORECORD,
                Goal::Gone => FOF_NOCONFIRMATION,
                Goal::To(_) => FOF_ALLOWUNDO | FOFX_ADDUNDORECORD,
            })?;
            let item =
                |path: &Path| -> windows::core::Result<IShellItem> { SHCreateItemFromParsingName(&HSTRING::from(path), None) };
            match goal {
                Goal::To(folder) => operation.MoveItem(&item(path)?, &item(folder)?, None, None)?,
                _ => operation.DeleteItem(&item(path)?, None)?,
            }
            operation.PerformOperations()?;
            Ok(!operation.GetAnyOperationsAborted()?.as_bool())
        }
    }

    // COM wants a thread of its own.
    std::thread::scope(|scope| {
        let work = scope.spawn(|| {
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().map_err(|e| e.message().to_string())?;
            let result = run(path, goal);
            unsafe { CoUninitialize() };
            match result {
                Ok(true) => Ok(()),
                Ok(false) => Err("not moved, or only in part".into()),
                Err(e) => Err(e.message().to_string()),
            }
        });
        work.join().unwrap_or_else(|_| Err("not moved".into()))
    })
}

#[cfg(not(windows))]
fn bin(path: &Path) -> Result<(), String> {
    use std::process::Command;
    let output = if cfg!(target_os = "macos") {
        Command::new("osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                "tell application \"Finder\" to delete (POSIX file (item 1 of argv) as alias)",
                "-e",
                "end run",
            ])
            .arg(path)
            .output()
    } else {
        Command::new("gio").args(["trash", "--"]).arg(path).output()
    }
    .map_err(|e| e.to_string())?;
    if output.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_and_deletes() {
        let folder = std::env::temp_dir().join(format!("disk-space-monitor-trash-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("a/b")).unwrap();
        std::fs::create_dir_all(folder.join("c")).unwrap();
        std::fs::write(folder.join("a/b/x"), "x").unwrap();
        move_to(&folder.join("a"), &folder.join("c")).unwrap();
        assert!(folder.join("c/a/b/x").exists() && !folder.join("a").exists());
        std::fs::create_dir_all(folder.join("a")).unwrap();
        assert!(move_to(&folder.join("a"), &folder.join("c")).is_err());
        delete(&folder.join("c")).unwrap();
        assert!(!folder.join("c").exists());
        assert!(delete(&folder.join("c")).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }

    /// Leaves a tiny file in the recycle bin: cargo test -- --ignored
    #[test]
    #[ignore = "uses the recycle bin"]
    fn moves_a_file() {
        let path = std::env::temp_dir().join("Disk Space Monitor test, may go.txt");
        std::fs::write(&path, "test").unwrap();
        trash(&path).unwrap();
        assert!(!path.exists());
        assert!(trash(&path).is_err());
    }
}
