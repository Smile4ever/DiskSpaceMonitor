//! Phones, tablets and cameras on a cable. They have no letter: Windows talks to them (MTP). Only reads.
use crate::monitor::{Disk, Kind};
use crate::scan::{Folder, Progress, Sum};
use crate::shell::with_com;
use std::collections::HashMap;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, PoisonError};
use windows::core::{HSTRING, PWSTR};
use windows::Win32::Devices::PortableDevices::{
    IPortableDevice, IPortableDeviceContent, IPortableDeviceKeyCollection, IPortableDeviceManager, IPortableDeviceProperties,
    IPortableDeviceValues, PortableDeviceFTM, PortableDeviceKeyCollection, PortableDeviceManager, PortableDeviceValues,
    WPD_CLIENT_DESIRED_ACCESS, WPD_CLIENT_NAME, WPD_CONTENT_TYPE_FOLDER, WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT,
    WPD_OBJECT_CONTENT_TYPE, WPD_OBJECT_DATE_MODIFIED, WPD_OBJECT_NAME, WPD_OBJECT_ORIGINAL_FILE_NAME, WPD_OBJECT_SIZE,
    WPD_STORAGE_CAPACITY, WPD_STORAGE_FREE_SPACE_IN_BYTES,
};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Variant::VT_DATE;

/// In front of the name that Windows has for the device, as the window calls it.
pub const PREFIX: &str = "phone ";
const GB: f64 = 1024.0 * 1024.0 * 1024.0;
const READ: u32 = 0x8000_0000;

type Done<T> = windows::core::Result<T>;

/// Takes over a text of Windows.
fn take(text: PWSTR) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: Windows made it for us, ends it with a zero, and we free it once.
    unsafe {
        let result = String::from_utf16_lossy(text.as_wide());
        CoTaskMemFree(Some(text.0.cast()));
        result
    }
}

/// The devices that have no letter: a USB stick is here too, but the app knows it already.
fn devices() -> Done<Vec<(String, String)>> {
    // SAFETY: COM is started by the callers; the buffers are as long as is said.
    unsafe {
        let manager: IPortableDeviceManager = CoCreateInstance(&PortableDeviceManager, None, CLSCTX_INPROC_SERVER)?;
        manager.RefreshDeviceList()?;
        let mut count = 0;
        manager.GetDevices(std::ptr::null_mut(), &mut count)?;
        let mut ids = vec![PWSTR::null(); count as usize];
        if count > 0 {
            manager.GetDevices(ids.as_mut_ptr(), &mut count)?;
        }
        let mut result = Vec::new();
        for id in ids.into_iter().map(take).filter(|i| !i.is_empty() && !i.to_lowercase().contains("wpdbusenum")) {
            let mut name = [0u16; 256];
            let mut length = name.len() as u32;
            let known = manager.GetDeviceFriendlyName(&HSTRING::from(&id), PWSTR(name.as_mut_ptr()), &mut length).is_ok();
            let end = name.iter().position(|c| *c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&name[..end]);
            result.push((id, if known && !name.is_empty() { name } else { "MTP".into() }));
        }
        Ok(result)
    }
}

/// What is known about one thing on the device.
#[derive(Default)]
struct About {
    name: String,
    folder: bool,
    size: u64,
    changed: u32,
    /// Only of a storage: how large it is, and how much is free.
    space: Option<(u64, u64)>,
}

/// `days` since the end of 1899, as in a spreadsheet.
fn seconds(days: f64) -> u32 {
    let seconds = (days - 25569.0) * 86400.0;
    if seconds > 0.0 && seconds < f64::from(u32::MAX) {
        seconds as u32
    } else {
        0
    }
}

struct Device {
    device: IPortableDevice,
    content: IPortableDeviceContent,
    properties: IPortableDeviceProperties,
    keys: IPortableDeviceKeyCollection,
}

impl Drop for Device {
    fn drop(&mut self) {
        // SAFETY: open since `open`.
        let _ = unsafe { self.device.Close() };
    }
}

impl Device {
    fn open(id: &str) -> Done<Self> {
        // SAFETY: COM is started by the callers.
        unsafe {
            let about: IPortableDeviceValues = CoCreateInstance(&PortableDeviceValues, None, CLSCTX_INPROC_SERVER)?;
            about.SetStringValue(&WPD_CLIENT_NAME, windows::core::w!("Disk Space Monitor"))?;
            about.SetUnsignedIntegerValue(&WPD_CLIENT_DESIRED_ACCESS, READ)?;
            let device: IPortableDevice = CoCreateInstance(&PortableDeviceFTM, None, CLSCTX_INPROC_SERVER)?;
            device.Open(&HSTRING::from(id), &about)?;
            let content = device.Content()?;
            let properties = content.Properties()?;
            let keys: IPortableDeviceKeyCollection = CoCreateInstance(&PortableDeviceKeyCollection, None, CLSCTX_INPROC_SERVER)?;
            const KEYS: [PROPERTYKEY; 7] = [
                WPD_OBJECT_NAME,
                WPD_OBJECT_ORIGINAL_FILE_NAME,
                WPD_OBJECT_CONTENT_TYPE,
                WPD_OBJECT_SIZE,
                WPD_OBJECT_DATE_MODIFIED,
                WPD_STORAGE_CAPACITY,
                WPD_STORAGE_FREE_SPACE_IN_BYTES,
            ];
            for key in &KEYS {
                keys.Add(key)?;
            }
            Ok(Self { device, content, properties, keys })
        }
    }

    fn inside(&self, id: &str) -> Done<Vec<String>> {
        let mut result = Vec::new();
        // SAFETY: the buffer is as long as is said; the texts are freed by `take`.
        unsafe {
            let found = self.content.EnumObjects(0, &HSTRING::from(id), None)?;
            loop {
                let (mut ids, mut count) = ([PWSTR::null(); 64], 0);
                found.Next(&mut ids, &mut count).ok()?;
                if count == 0 {
                    return Ok(result);
                }
                result.extend(ids.into_iter().take(count as usize).map(take));
            }
        }
    }

    fn about(&self, id: &str) -> Done<About> {
        // SAFETY: only reads values that live as long as `values`.
        unsafe {
            let values = self.properties.GetValues(&HSTRING::from(id), &self.keys)?;
            let text = |key| values.GetStringValue(key).map(take).unwrap_or_default();
            let number = |key| values.GetUnsignedLargeIntegerValue(key).ok();
            let kind = values.GetGuidValue(&WPD_OBJECT_CONTENT_TYPE).unwrap_or_default();
            let time = values.GetValue(&WPD_OBJECT_DATE_MODIFIED).ok().filter(|v| v.vt() == VT_DATE);
            let name =
                Some(text(&WPD_OBJECT_ORIGINAL_FILE_NAME)).filter(|n| !n.is_empty()).unwrap_or_else(|| text(&WPD_OBJECT_NAME));
            Ok(About {
                name: name.replace(['/', '\\'], "_"),
                folder: kind == WPD_CONTENT_TYPE_FOLDER || kind == WPD_CONTENT_TYPE_FUNCTIONAL_OBJECT,
                size: number(&WPD_OBJECT_SIZE).unwrap_or(0),
                changed: time.map_or(0, |t| seconds(t.Anonymous.Anonymous.Anonymous.date)),
                space: number(&WPD_STORAGE_CAPACITY).zip(number(&WPD_STORAGE_FREE_SPACE_IN_BYTES)),
            })
        }
    }

    /// Of all storages together: how large, and how much is free. 0 while the phone is locked.
    fn space(&self) -> Done<(u64, u64)> {
        let storages = self.inside("DEVICE")?;
        let spaces = storages.iter().filter_map(|s| self.about(s).ok()?.space);
        Ok(spaces.fold((0, 0), |all, s| (all.0 + s.0, all.1 + s.1)))
    }

    fn read(&self, id: &str, above: &mut Vec<String>, tree: &mut Folder, progress: &Progress) -> Done<()> {
        for id in self.inside(id)? {
            if progress.cancel.load(Relaxed) {
                break;
            }
            // Something that just went, or that the phone does not explain.
            let Ok(about) = self.about(&id) else { continue };
            if about.name.is_empty() {
                continue;
            }
            if about.folder && above.len() < 100 {
                above.push(about.name);
                let _ = self.read(&id, above, tree, progress);
                above.pop();
            } else if !about.folder {
                progress.files.fetch_add(1, Relaxed);
                progress.bytes.fetch_add(about.size, Relaxed);
                let folders: Vec<&str> = above.iter().map(String::as_str).collect();
                tree.add(
                    &folders,
                    &about.name,
                    &Sum { size: about.size, logical: about.size, changed: about.changed, ..Sum::default() },
                );
            }
        }
        Ok(())
    }
}

/// What is plugged in now. Opens a device only once, as that can take a while.
pub fn list() -> Vec<Disk> {
    static KNOWN: Mutex<Option<HashMap<String, Disk>>> = Mutex::new(None);
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let known = known.get_or_insert_default();
    with_com(|| {
        let now = devices().unwrap_or_default();
        known.retain(|id, _| now.iter().any(|(i, _)| i == id));
        for (id, name) in &now {
            if known.contains_key(id) {
                continue;
            }
            // Of a phone that is locked nothing can be seen yet: then the next time.
            let Some((total, free)) = Device::open(id).and_then(|d| d.space()).ok().filter(|s| s.0 > 0) else { continue };
            let (total, free) = (total as f64 / GB, free as f64 / GB);
            known.insert(id.clone(), Disk { id: format!("{PREFIX}{id}"), label: name.clone(), kind: Kind::Device, free, total });
        }
        now.iter().filter_map(|(id, _)| known.get(id).cloned()).collect()
    })
}

/// The files on one device, as last read.
#[derive(Default)]
pub struct Phone {
    id: String,
    tree: Mutex<Option<Arc<Folder>>>,
    progress: Mutex<Arc<Progress>>,
}

impl Phone {
    pub fn new(place: &str) -> Self {
        Self { id: place.trim_start_matches(PREFIX).into(), ..Self::default() }
    }

    pub fn progress(&self) -> Arc<Progress> {
        self.progress.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub fn tree(&self, fresh: bool, progress: &Arc<Progress>) -> Result<Arc<Folder>, String> {
        // Held while reading, so that there is one reading at a time.
        let mut tree = self.tree.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(tree) = tree.as_ref().filter(|_| !fresh) {
            return Ok(tree.clone());
        }
        *self.progress.lock().unwrap_or_else(PoisonError::into_inner) = progress.clone();
        let mut read = Folder::default();
        with_com(|| Device::open(&self.id).and_then(|d| d.read("DEVICE", &mut Vec::new(), &mut read, progress)))
            .map_err(|e| format!("Windows: {}", e.message()))?;
        if progress.cancel.load(Relaxed) {
            return Err("Cancelled.".into());
        }
        read.add_up_all();
        let read = Arc::new(read);
        *tree = Some(read.clone());
        Ok(read)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_dates() {
        assert_eq!(seconds(25569.0), 0);
        assert_eq!(seconds(46384.5), 1_798_459_200);
        assert_eq!(seconds(-1.0), 0);
    }

    /// Shows what is plugged in, if anything.
    #[test]
    fn asks_windows() {
        with_com(|| println!("{} devices", devices().unwrap().len()));
        println!("{} with files", list().len());
        assert!(Phone::new("phone none").tree(false, &Arc::default()).is_err());
    }
}
