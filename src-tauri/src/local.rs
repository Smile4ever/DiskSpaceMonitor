//! The folder on this computer that a cloud account is synced with, if there is one.
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// How Google calls the folder with the files of an account, in the languages of this app.
const MY_DRIVE: [&str; 19] = [
    "my drive",
    "google drive",
    "mijn drive",
    "meine ablage",
    "mon drive",
    "mi unidad",
    "il mio drive",
    "o meu disco",
    "meu drive",
    "mój dysk",
    "min enhet",
    "мой диск",
    "мій диск",
    "drive saya",
    "drive của tôi",
    "マイドライブ",
    "我的云端硬盘",
    "मेरी ड्राइव",
    "আমার ড্রাইভ",
];

/// The folders of Google Drive directly in these places: a copy in the folder of the user, or a disk that
/// the program of Google makes. With several accounts the mail address can be behind the name.
fn drive(places: &[PathBuf]) -> Vec<PathBuf> {
    let known = |name: &str| {
        let name = name.to_lowercase();
        MY_DRIVE.iter().any(|m| name.strip_prefix(m).is_some_and(|rest| rest.is_empty() || rest.starts_with(" (")))
    };
    let entries = places.iter().filter_map(|p| std::fs::read_dir(p).ok()).flatten().flatten();
    entries.filter(|e| known(&e.file_name().to_string_lossy())).map(|e| e.path()).collect()
}

/// The folder of an account of which the app cannot see the files, so that `fits` cannot tell. Only when there
/// is no doubt: the mail address is in the path, or there is one folder and `alone` one account.
pub fn only(folders: Vec<PathBuf>, user: Option<&str>, alone: bool) -> Option<PathBuf> {
    let path = |f: &PathBuf| f.to_string_lossy().to_lowercase();
    if let Some(user) = user.map(str::to_lowercase).filter(|u| u.contains('@')) {
        let whole =
            |f: &PathBuf| path(f).split(['/', '\\', '(', ')']).any(|p| p.strip_prefix("googledrive-").unwrap_or(p) == user);
        if let Some(found) = folders.iter().find(|f| whole(f)) {
            return Some(found.clone());
        }
    }
    match folders.as_slice() {
        [one] if alone && !path(one).contains('@') => Some(one.clone()),
        _ => None,
    }
}

/// Where the program of a service usually keeps its folder. Not of which account it is: see `best`.
/// `google`: the disks that the program of Google made.
pub fn folders(service: &str, home: &Path, google: &[PathBuf]) -> Vec<PathBuf> {
    let set = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    let mut found: Vec<PathBuf> = match service {
        "dropbox" => {
            let places = [
                set("LOCALAPPDATA").map(|f| f.join("Dropbox")),
                set("APPDATA").map(|f| f.join("Dropbox")),
                Some(home.join(".dropbox")),
            ];
            let texts = places.into_iter().flatten().filter_map(|f| std::fs::read_to_string(f.join("info.json")).ok());
            texts.flat_map(|t| dropbox(&t)).collect()
        }
        "onedrive" => ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"]
            .into_iter()
            .filter_map(set)
            .chain([home.join("OneDrive")])
            .collect(),
        "drive" => {
            // On macOS there is a folder for each account here.
            let mac = std::fs::read_dir(home.join("Library/CloudStorage")).into_iter().flatten().flatten();
            let mac = mac.filter(|e| e.file_name().to_string_lossy().starts_with("GoogleDrive-")).map(|e| e.path());
            drive(&google.iter().cloned().chain([home.to_path_buf()]).chain(mac).collect::<Vec<_>>())
        }
        "box" => vec![home.join("Box"), home.join("Box Sync")],
        "yandex" => vec![home.join("Yandex.Disk"), home.join("YandexDisk")],
        "mega" => vec![home.join("MEGA"), home.join("MEGAsync")],
        _ => Vec::new(),
    };
    let mut seen = HashSet::new();
    found.retain(|f| f.is_dir() && seen.insert(f.clone()));
    found
}

/// The folders in the settings of Dropbox: one for a personal account and one for work.
fn dropbox(text: &str) -> Vec<PathBuf> {
    let value: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
    value.as_object().into_iter().flatten().filter_map(|(_, a)| a["path"].as_str().map(PathBuf::from)).collect()
}

/// The names directly in a folder, in small letters.
pub fn names(folder: &Path) -> HashSet<String> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|e| e.file_name().to_string_lossy().to_lowercase()).collect()
}

/// Whether a folder with these names is that of the account `mine`, and not of one of the `others`.
/// Not everything has to be on this computer, nor in the list: that has no empty folders.
pub fn fits(folder: &HashSet<String>, mine: &HashSet<String>, others: &[Arc<HashSet<String>>]) -> bool {
    let same = |account: &HashSet<String>| account.intersection(folder).count();
    let score = same(mine);
    score > 0 && score * 2 >= folder.len().min(mine.len()) && others.iter().all(|o| same(o) < score)
}

/// The path of an item below this folder. A name from the cloud must not lead out of it.
pub fn inside(folder: &Path, below: &[String]) -> Option<PathBuf> {
    let plain = |name: &String| {
        let mut parts = Path::new(name).components();
        matches!((parts.next(), parts.next()), (Some(Component::Normal(n)), None) if n == name.as_str())
    };
    if !below.iter().all(plain) {
        return None;
    }
    Some(below.iter().fold(folder.to_path_buf(), |path, name| path.join(name))).filter(|p| p.exists())
}

/// Opens a folder in the file manager; of a file the folder it is in. Never starts the file itself.
pub fn show(path: &Path) -> Result<(), String> {
    // A program on macOS is a folder too: opening that would start it.
    let program = cfg!(target_os = "macos") && path.extension().is_some();
    if path.parent().is_none() || (path.is_dir() && !program) {
        return tauri_plugin_opener::open_path(path, None::<&str>).map_err(|e| e.to_string());
    }
    tauri_plugin_opener::reveal_item_in_dir(path).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(names: &[&str]) -> HashSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn finds_the_account_of_a_folder() {
        let folder = set(&["photos", "work", "desktop.ini"]);
        assert!(fits(&folder, &set(&["photos", "work", "archive", "music"]), &[set(&["other"]).into()]));
        assert!(!fits(&folder, &set(&["other"]), &[]));
        assert!(!fits(&folder, &set(&[]), &[]));
        // Too little in common, and two accounts that look the same.
        assert!(!fits(&set(&["photos", "a", "b", "c"]), &set(&["photos", "d", "e", "f"]), &[]));
        assert!(!fits(&folder, &set(&["photos", "work"]), &[set(&["photos", "work"]).into()]));
    }

    #[test]
    fn finds_google_drive() {
        let home = std::env::temp_dir().join(format!("disk-space-monitor-drive-{}", std::process::id()));
        let disk = home.join("disk");
        std::fs::create_dir_all(disk.join("Mijn Drive")).unwrap();
        std::fs::create_dir_all(disk.join("Gedeelde drives")).unwrap();
        std::fs::create_dir_all(home.join("My Drives")).unwrap();
        assert_eq!(folders("drive", &home, std::slice::from_ref(&disk)), [disk.join("Mijn Drive")]);
        std::fs::create_dir_all(home.join("My Drive (a@example.org)")).unwrap();
        assert_eq!(folders("drive", &home, &[disk]).len(), 2);
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn takes_only_a_certain_folder() {
        let paths = |names: &[&str]| names.iter().map(PathBuf::from).collect::<Vec<_>>();
        let (plain, two) = (paths(&["G:/My Drive"]), paths(&["/h/My Drive (b@x.org)", "/h/My Drive (a@x.org)"]));
        assert_eq!(only(plain.clone(), Some("a@x.org"), true), Some(plain[0].clone()));
        assert_eq!(only(plain.clone(), Some("a@x.org"), false), None);
        assert_eq!(only(two.clone(), Some("A@x.org"), false), Some(two[1].clone()));
        assert_eq!(only(two.clone(), Some("c@x.org"), true), None);
        assert_eq!(only(two[..1].to_vec(), Some("a@x.org"), true), None);
        let mac = paths(&["/h/Library/CloudStorage/GoogleDrive-a@x.org/My Drive"]);
        assert_eq!(only(mac.clone(), Some("a@x.org"), false), Some(mac[0].clone()));
        assert_eq!(only(Vec::new(), None, true), None);
    }

    #[test]
    fn stays_inside_the_folder() {
        let folder = std::env::temp_dir().join(format!("disk-space-monitor-local-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("a").join("b")).unwrap();
        let find = |below: &[&str]| inside(&folder, &below.iter().map(|b| b.to_string()).collect::<Vec<_>>());
        assert_eq!(find(&["a", "b"]), Some(folder.join("a").join("b")));
        assert_eq!(find(&[]), Some(folder.clone()));
        for wrong in ["..", "/", "a/b", "a/..", ".", "gone", ""] {
            assert_eq!(find(&[wrong]), None, "{wrong}");
        }
        assert_eq!(names(&folder), set(&["a"]));
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn reads_the_folders_of_dropbox() {
        let text = r#"{"personal":{"path":"/home/a/Dropbox","host":1},"business":{"path":"/home/a/Dropbox (Work)"}}"#;
        assert_eq!(dropbox(text).len(), 2);
        assert!(dropbox("oops").is_empty());
    }
}
