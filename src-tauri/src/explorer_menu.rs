//! The menu that File Explorer itself has for files and folders, with what other programs added to it.
use std::cell::RefCell;
use std::path::PathBuf;
use windows::core::{w, Interface, HSTRING, PCSTR, PSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_SFUIObject, IContextMenu, IContextMenu2, IContextMenu3, SHCreateShellItemArrayFromIDLists, SHParseDisplayName,
    CMF_NORMAL, CMINVOKECOMMANDINFO, GCS_VERBW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, CreateWindowExW, DefWindowProcW, DeleteMenu, DestroyMenu, DestroyWindow, GetCursorPos, GetMenuItemCount,
    GetMenuItemID, PostMessageW, RegisterClassW, SetForegroundWindow, TrackPopupMenuEx, HMENU, MF_BYPOSITION, SW_SHOWNORMAL,
    TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WM_NULL, WNDCLASSW,
    WS_EX_TOOLWINDOW, WS_POPUP,
};

/// The numbers that Windows may give to the items.
const FIRST: u32 = 1;
const LAST: u32 = 0x7FFF;

thread_local! {
    /// The menu that is open now: it draws some of its items itself.
    static OPEN: RefCell<Option<IContextMenu>> = const { RefCell::new(None) };
}

unsafe extern "system" fn window(own: HWND, message: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if matches!(message, WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR) {
        if let Some(menu) = OPEN.with(|o| o.borrow().clone()) {
            let mut answer = LRESULT(0);
            if let Ok(menu) = menu.cast::<IContextMenu3>() {
                if menu.HandleMenuMsg2(message, w, l, Some(&mut answer)).is_ok() {
                    return answer;
                }
            } else if let Ok(menu) = menu.cast::<IContextMenu2>() {
                if menu.HandleMenuMsg(message, w, l).is_ok() {
                    return LRESULT(isize::from(message != WM_INITMENUPOPUP));
                }
            }
        }
    }
    DefWindowProcW(own, message, w, l)
}

struct Menu {
    about: IContextMenu,
    items: HMENU,
}

impl Drop for Menu {
    fn drop(&mut self) {
        // SAFETY: made by `Menu::of`, and used by nobody else.
        let _ = unsafe { DestroyMenu(self.items) };
    }
}

impl Menu {
    fn of(paths: &[PathBuf]) -> windows::core::Result<Self> {
        let mut ids: Vec<*const ITEMIDLIST> = Vec::new();
        // SAFETY: every list of names is freed after its last use.
        unsafe {
            let found = paths.iter().try_for_each(|path| {
                let mut id = std::ptr::null_mut();
                SHParseDisplayName(&HSTRING::from(path.as_path()), None, &mut id, 0, None)?;
                ids.push(id);
                Ok(())
            });
            let menu = found
                .and_then(|()| SHCreateShellItemArrayFromIDLists(&ids))
                .and_then(|all| all.BindToHandler::<_, IContextMenu>(None, &BHID_SFUIObject));
            ids.iter().for_each(|id| CoTaskMemFree(Some(id.cast())));
            let menu = Self { about: menu?, items: CreatePopupMenu()? };
            menu.about.QueryContextMenu(menu.items, 0, FIRST, LAST, CMF_NORMAL).ok()?;
            Ok(menu)
        }
    }

    /// How programs call an item, whatever the language is, such as "delete".
    fn verb(&self, item: u32) -> String {
        let mut name = [0u16; 128];
        if (FIRST..=LAST).contains(&item) {
            // SAFETY: Windows gets the length of the buffer, in letters of two bytes.
            let to = PSTR(name.as_mut_ptr().cast());
            let _ = unsafe { self.about.GetCommandString((item - FIRST) as usize, GCS_VERBW, None, to, name.len() as u32 - 1) };
        }
        String::from_utf16_lossy(&name[..name.iter().position(|c| *c == 0).unwrap_or(0)]).to_lowercase()
    }

    fn each(&self) -> Vec<(i32, String)> {
        // SAFETY: plain calls.
        let all = unsafe { GetMenuItemCount(Some(self.items)) };
        (0..all).map(|i| (i, self.verb(unsafe { GetMenuItemID(self.items, i) }))).collect()
    }

    /// Nothing that takes away what has to stay.
    fn keep(&self) {
        for (i, _) in self.each().iter().rev().filter(|(_, v)| takes_away(v)) {
            // SAFETY: a plain call.
            let _ = unsafe { DeleteMenu(self.items, *i as u32, MF_BYPOSITION) };
        }
    }
}

fn takes_away(verb: &str) -> bool {
    matches!(verb, "delete" | "cut")
}

/// Windows only has a menu for things in one folder. Shows it at the pointer, and does what is chosen. Gives how that is called; "delete" is left to the app,
/// which asks first and knows what has to stay. Only on the thread of the windows, which keeps
/// what the menu opens alive.
pub fn show(paths: &[PathBuf], stays: bool) -> Result<Option<String>, String> {
    let text = |e: windows::core::Error| e.message();
    let menu = Menu::of(paths).map_err(text)?;
    if stays {
        menu.keep();
    }
    // SAFETY: the window lives as long as the menu is open; the class stays registered.
    unsafe {
        let class = WNDCLASSW { lpfnWndProc: Some(window), lpszClassName: w!("DiskSpaceMonitorMenu"), ..WNDCLASSW::default() };
        // The second time it is there already.
        RegisterClassW(&class);
        let own = CreateWindowExW(WS_EX_TOOLWINDOW, class.lpszClassName, None, WS_POPUP, 0, 0, 0, 0, None, None, None, None)
            .map_err(text)?;
        let mut at = POINT::default();
        let _ = GetCursorPos(&mut at);
        // Otherwise the menu stays open when somebody clicks elsewhere.
        let _ = SetForegroundWindow(own);
        OPEN.with(|o| *o.borrow_mut() = Some(menu.about.clone()));
        let item = TrackPopupMenuEx(menu.items, (TPM_RETURNCMD | TPM_RIGHTBUTTON).0, at.x, at.y, own, None).0 as u32;
        OPEN.with(|o| *o.borrow_mut() = None);
        let _ = PostMessageW(Some(own), WM_NULL, WPARAM(0), LPARAM(0));
        let verb = menu.verb(item);
        let result = if item < FIRST {
            Ok(None)
        } else if stays && takes_away(&verb) {
            Err("protected".into())
        } else if verb == "delete" {
            Ok(Some(verb))
        } else {
            let wish = CMINVOKECOMMANDINFO {
                cbSize: size_of::<CMINVOKECOMMANDINFO>() as u32,
                // A number instead of a name.
                lpVerb: PCSTR((item - FIRST) as usize as *const u8),
                nShow: SW_SHOWNORMAL.0,
                ..CMINVOKECOMMANDINFO::default()
            };
            menu.about.InvokeCommand(&wish).map(|()| Some(verb)).map_err(text)
        };
        let _ = DestroyWindow(own);
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes the menu, but does not show it.
    #[test]
    fn has_what_explorer_has() {
        let folder = std::env::temp_dir().join(format!("disk-space-monitor-menu-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("inside")).unwrap();
        let (a, b) = (folder.join("a.txt"), folder.join("b.txt"));
        std::fs::write(&a, "a").unwrap();
        std::fs::write(&b, "b").unwrap();
        crate::shell::with_com(|| {
            // One, two together, and a file with a folder.
            for paths in [vec![a.clone()], vec![a.clone(), b.clone()], vec![b.clone(), folder.join("inside")]] {
                let menu = Menu::of(&paths).unwrap_or_else(|e| panic!("{paths:?} {e}"));
                let has = |verb: &str| menu.each().iter().any(|(_, v)| v == verb);
                assert!(has("properties") && has("delete") && has("copy"), "{:?}", menu.each());
                menu.keep();
                assert!(has("properties") && !has("delete") && !has("cut"));
            }
            assert!(Menu::of(&[folder.join("gone.txt")]).is_err());
        });
        std::fs::remove_dir_all(folder).unwrap();
    }
}
