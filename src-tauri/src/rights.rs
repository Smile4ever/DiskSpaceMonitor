//! Who may do what with a file or folder.
use serde::Serialize;
use std::path::Path;

/// One line of the list that Windows keeps with a file or folder.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Right {
    pub account: String,
    /// Otherwise it forbids.
    pub allows: bool,
    pub mask: u32,
    /// Comes from the folder above.
    pub inherited: bool,
    /// Whether it counts for this folder itself, for the folders in it, and for the files in it.
    pub here: bool,
    pub folders: bool,
    pub files: bool,
}

#[cfg(not(windows))]
pub fn of(_: &Path) -> Result<Vec<Right>, String> {
    Err(crate::shell::NOT_HERE.into())
}

#[cfg(windows)]
pub fn of(path: &Path) -> Result<Vec<Right>, String> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Authorization::{GetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows::Win32::Security::{GetAce, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID};
    const FILES: u8 = 1;
    const FOLDERS: u8 = 2;
    const NOT_HERE: u8 = 8;
    const INHERITED: u8 = 16;
    let (mut list, mut descriptor) = (std::ptr::null_mut::<ACL>(), PSECURITY_DESCRIPTOR::default());
    // SAFETY: the list and everything in it lie in the descriptor, which is freed after its last use.
    // Every line starts with its own length, and Windows checked them.
    unsafe {
        let name = HSTRING::from(path);
        let answer = GetNamedSecurityInfoW(
            &name,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut list),
            None,
            &mut descriptor,
        );
        answer.ok().map_err(|e| e.message())?;
        let mut found = Vec::new();
        if list.is_null() {
            // Without a list everybody may do everything.
            let account = crate::shell::everyone();
            found.push(Right {
                account,
                allows: true,
                mask: 0x1F_01FF,
                inherited: false,
                here: true,
                folders: true,
                files: true,
            });
        } else {
            for i in 0..u32::from((*list).AceCount) {
                let mut ace = std::ptr::null_mut();
                if GetAce(list, i, &mut ace).is_err() {
                    continue;
                }
                let head = *ace.cast::<ACE_HEADER>();
                // Allowed or denied, also with a condition; the other kinds do not occur with files.
                let allows = match head.AceType {
                    0 | 9 => true,
                    1 | 10 => false,
                    _ => continue,
                };
                let mask = ace.cast::<u8>().add(4).cast::<u32>().read_unaligned();
                let account = crate::shell::account(PSID(ace.cast::<u8>().add(8).cast())).unwrap_or_default();
                let flags = head.AceFlags;
                found.push(Right {
                    account,
                    allows,
                    mask,
                    inherited: flags & INHERITED != 0,
                    here: flags & NOT_HERE == 0,
                    folders: flags & FOLDERS != 0,
                    files: flags & FILES != 0,
                });
            }
        }
        LocalFree(Some(HLOCAL(descriptor.0)));
        Ok(found)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn reads_who_may_do_what() {
        let folder = std::env::temp_dir().join(format!("disk-space-monitor-rights-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("file"), "").unwrap();
        // S-1-1-0 is everybody, in any language. Only reading, for this folder and everything in it.
        let done = std::process::Command::new("icacls").arg(&folder).args(["/grant", "*S-1-1-0:(OI)(CI)R"]).output().unwrap();
        assert!(done.status.success());
        let everyone = crate::shell::everyone();
        let find = |path: &Path| of(path).unwrap().into_iter().find(|r| r.account == everyone).unwrap();
        let expected = Right {
            account: everyone.clone(),
            allows: true,
            mask: 0x12_0089,
            inherited: false,
            here: true,
            folders: true,
            files: true,
        };
        assert_eq!(find(&folder), expected);
        assert!(find(&folder.join("file")).inherited);
        assert!(of(&folder.join("gone")).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
