//! The folder on this computer that a cloud account is synced with, if there is one.
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

/// Where the program of a service usually keeps its folder. Not of which account it is: see `best`.
pub fn folders(service: &str, home: &Path) -> Vec<PathBuf> {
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
pub fn fits(folder: &HashSet<String>, mine: &HashSet<String>, others: &[HashSet<String>]) -> bool {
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
        assert!(fits(&folder, &set(&["photos", "work", "archive", "music"]), &[set(&["other"])]));
        assert!(!fits(&folder, &set(&["other"]), &[]));
        assert!(!fits(&folder, &set(&[]), &[]));
        // Too little in common, and two accounts that look the same.
        assert!(!fits(&set(&["photos", "a", "b", "c"]), &set(&["photos", "d", "e", "f"]), &[]));
        assert!(!fits(&folder, &set(&["photos", "work"]), &[set(&["photos", "work"])]));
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
