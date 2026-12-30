//! Shadow copies: older states of a disk that Windows keeps, for restore points and backups.
use std::path::Path;
use windows::core::{w, BSTR, HSTRING, PCWSTR};
use windows::Win32::Storage::FileSystem::GetVolumeNameForVolumeMountPointW;
use windows::Win32::System::Com::{
    CoCreateInstance, CoSetProxyBlanket, CLSCTX_INPROC_SERVER, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY, WBEM_FLAG_RETURN_IMMEDIATELY,
    WBEM_FLAG_RETURN_WBEM_COMPLETE, WBEM_INFINITE,
};

#[derive(Debug)]
pub struct Shadow {
    pub id: String,
    /// In seconds since 1970.
    pub made: i64,
}

#[derive(Debug, Default)]
pub struct Shadows {
    pub list: Vec<Shadow>,
    /// The room that all of them take together, in bytes.
    pub used: u64,
}

type Done<T> = Result<T, String>;

fn text(e: windows::core::Error) -> String {
    match e.code().0 as u32 {
        // Access denied, in the ways that Windows says it.
        0x8004_1003 | 0x8007_0005 | 0x8004_1062 => "Only an administrator may do this.".into(),
        // Shadow copies do not even start for somebody else.
        0x8004_1014 if !crate::shell::elevated() => "Only an administrator may do this.".into(),
        code => format!("Windows: {} ({code:08X})", e.message()),
    }
}

struct Wmi(IWbemServices);

impl Wmi {
    fn open() -> Done<Self> {
        // SAFETY: COM is started by `with_com` around every use.
        unsafe {
            let locator: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).map_err(text)?;
            let none = BSTR::new();
            let services =
                locator.ConnectServer(&BSTR::from(r"ROOT\CIMV2"), &none, &none, &none, 0, &none, None).map_err(text)?;
            let (level, act) = (RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE);
            CoSetProxyBlanket(&services, RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE, PCWSTR::null(), level, act, None, EOAC_NONE)
                .map_err(text)?;
            Ok(Self(services))
        }
    }

    /// These fields of everything of one kind.
    fn all<const N: usize>(&self, class: &str, fields: [PCWSTR; N]) -> Done<Vec<[String; N]>> {
        let question = BSTR::from(format!("SELECT * FROM {class}"));
        // SAFETY: as above; the answers live as long as they are read.
        unsafe {
            let flags = WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY;
            let found = self.0.ExecQuery(&BSTR::from("WQL"), &question, flags, None).map_err(text)?;
            let mut result = Vec::new();
            loop {
                let (mut one, mut count) = ([None], 0);
                found.Next(WBEM_INFINITE, &mut one, &mut count).ok().map_err(text)?;
                let Some(object) = one[0].take() else { return Ok(result) };
                result.push(fields.map(|f| field(&object, f)));
            }
        }
    }
}

fn field(object: &IWbemClassObject, name: PCWSTR) -> String {
    let mut value = VARIANT::default();
    // SAFETY: the value outlives the call.
    let known = unsafe { object.Get(name, 0, &mut value, None, None) }.is_ok();
    if known && !value.is_empty() {
        value.to_string()
    } else {
        String::new()
    }
}

/// Such as 20261228140000.123456+060: with the minutes to the time of Greenwich.
fn time(text: &str) -> i64 {
    let read = || {
        let time = jiff::civil::DateTime::strptime("%Y%m%d%H%M%S", text.get(..14)?).ok()?;
        Some(
            time.to_zoned_datetime(jiff::tz::TimeZone::UTC).ok()?.timestamp().as_second()
                - text.get(21..)?.parse::<i64>().ok()? * 60,
        )
    };
    read().unwrap_or(0)
}

/// How Windows itself calls a disk: \\?\Volume{...}\
fn volume(root: &Path) -> Done<String> {
    let mut name = [0u16; 64];
    // SAFETY: the buffer is passed with its length.
    unsafe { GetVolumeNameForVolumeMountPointW(&HSTRING::from(root), &mut name) }.map_err(text)?;
    Ok(String::from_utf16_lossy(&name[..name.iter().position(|c| *c == 0).unwrap_or(0)]))
}

fn read(wmi: &Wmi, volume: &str) -> Done<Shadows> {
    let mut list: Vec<Shadow> = wmi
        .all("Win32_ShadowCopy", [w!("ID"), w!("InstallDate"), w!("VolumeName")])?
        .into_iter()
        .filter(|[_, _, on]| on.eq_ignore_ascii_case(volume))
        .map(|[id, made, _]| Shadow { id, made: time(&made) })
        .collect();
    list.sort_by_key(|s| std::cmp::Reverse(s.made));
    // Here the disk is part of a longer text, with every \ twice.
    let on = volume.replace('\\', r"\\").to_lowercase();
    let stores = wmi.all("Win32_ShadowStorage", [w!("Volume"), w!("UsedSpace")]).unwrap_or_default();
    let used = stores.iter().filter(|[v, _]| v.to_lowercase().contains(&on)).filter_map(|[_, u]| u.parse::<u64>().ok()).sum();
    Ok(Shadows { list, used })
}

pub fn list(root: &Path) -> Done<Shadows> {
    crate::shell::with_com(|| read(&Wmi::open()?, &volume(root)?))
}

/// Only copies of this disk. The window asked first. Returns how many went.
pub fn remove(root: &Path, ids: &[String]) -> Done<usize> {
    crate::shell::with_com(|| {
        let wmi = Wmi::open()?;
        let known = read(&wmi, &volume(root)?)?.list;
        let mut done = 0;
        for shadow in known.iter().filter(|s| ids.contains(&s.id)) {
            let path = BSTR::from(format!("Win32_ShadowCopy.ID=\"{}\"", shadow.id));
            // SAFETY: COM is started.
            unsafe { wmi.0.DeleteInstance(&path, WBEM_FLAG_RETURN_WBEM_COMPLETE, None, None) }.map_err(text)?;
            done += 1;
        }
        Ok(done)
    })
}

pub fn make(root: &Path) -> Done<()> {
    crate::shell::with_com(|| {
        let wmi = Wmi::open()?;
        let class = BSTR::from("Win32_ShadowCopy");
        // SAFETY: COM is started, and everything lives longer than the calls.
        unsafe {
            let mut about = None;
            let now = WBEM_FLAG_RETURN_WBEM_COMPLETE;
            wmi.0.GetObject(&class, now, None, Some(&mut about), None).map_err(text)?;
            let mut question = None;
            about.ok_or("Not started.")?.GetMethod(w!("Create"), 0, &mut question, std::ptr::null_mut()).map_err(text)?;
            let question: IWbemClassObject = question.ok_or("Not started.")?.SpawnInstance(0).map_err(text)?;
            let root = VARIANT::from(root.to_string_lossy().as_ref());
            question.Put(w!("Volume"), 0, &root, 0).map_err(text)?;
            question.Put(w!("Context"), 0, &VARIANT::from("ClientAccessible"), 0).map_err(text)?;
            let mut answer = None;
            wmi.0.ExecMethod(&class, &BSTR::from("Create"), now, None, &question, Some(&mut answer), None).map_err(text)?;
            match answer.map(|a| field(&a, w!("ReturnValue"))).as_deref() {
                Some("0") => Ok(()),
                Some("1") => Err("Only an administrator may do this.".into()),
                code => Err(format!("Windows made no shadow copy ({}).", code.unwrap_or("?"))),
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_times() {
        assert_eq!(time("20261228140000.123456+060"), 1_798_462_800);
        assert_eq!(time("20261228130000.000000+000"), 1_798_462_800);
        assert_eq!(time("oops"), 0);
    }

    /// Only reads. Without the rights of an administrator Windows keeps the copies to itself.
    #[test]
    fn asks_windows() {
        let root = Path::new(r"C:\");
        assert!(volume(root).unwrap().starts_with(r"\\?\Volume{"));
        crate::shell::with_com(|| {
            let found = Wmi::open().unwrap().all("Win32_OperatingSystem", [w!("Caption"), w!("InstallDate")]).unwrap();
            assert!(found.len() == 1 && found[0][0].contains("Windows") && time(&found[0][1]) > 1_500_000_000, "{found:?}");
        });
        match list(root) {
            Ok(all) => println!("{} copies, {} bytes", all.list.len(), all.used),
            Err(e) => {
                assert!(!crate::shell::elevated());
                assert_eq!(e, "Only an administrator may do this.");
            }
        }
        // Does not exist, so nothing goes.
        assert!(remove(root, &["{none}".into()]).map_or(true, |n| n == 0));
    }
}
