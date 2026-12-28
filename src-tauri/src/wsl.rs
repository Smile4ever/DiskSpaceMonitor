//! Linux inside Windows (WSL): its own disk, read by Linux itself. Through `\\wsl.localhost` it would take
//! minutes, and count the disks of Windows and files that do not exist, such as those in /proc.
use crate::filter::Filter;
use crate::monitor::{Disk, Kind};
use crate::process;
use crate::scan::{Folder, Progress, Sum};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const SHARE: &str = r"\\wsl.localhost\";
/// Asking wakes Linux up, and then it would never go to sleep.
const AGAIN: Duration = Duration::from_secs(60 * 60);
/// What a file needs: number, names, blocks, size, change and path. This also works with BusyBox.
const LIST: [&str; 10] = ["find", "/", "-xdev", "-type", "f", "-exec", "stat", "-c", "%i %h %b %s %Y %n", "{}"];

/// The name in `\\wsl.localhost\name\`.
pub fn name(root: &Path) -> Option<String> {
    let text = root.to_string_lossy().into_owned();
    let rest = text.strip_prefix(SHARE)?.trim_end_matches('\\');
    (!rest.is_empty() && !rest.contains('\\')).then(|| rest.to_string())
}

fn command(name: &str) -> Command {
    let mut command = Command::new("wsl.exe");
    command.args(["-d", name, "-u", "root", "-e"]).env("WSL_UTF8", "1");
    command
}

/// Without this the program only offers to install Linux.
fn installed() -> bool {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegCloseKey, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ};
    let mut key = HKEY::default();
    // SAFETY: the key is closed right away.
    unsafe {
        let path = w!(r"Software\Microsoft\Windows\CurrentVersion\Lxss");
        let found = RegOpenKeyExW(HKEY_CURRENT_USER, path, None, KEY_READ, &mut key).is_ok();
        if found {
            let _ = RegCloseKey(key);
        }
        found
    }
}

/// Older versions answer in UTF-16, of which every second byte is 0.
fn names(text: &str) -> Vec<String> {
    let text = text.replace(['\0', '\r', '\u{feff}', '\u{fffd}'], "");
    // Docker keeps its own things in these.
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("docker-desktop")).map(Into::into).collect()
}

/// The ones that run now: measuring does not start anything.
pub fn list() -> Vec<Disk> {
    static KNOWN: Mutex<Option<HashMap<String, (Instant, Disk)>>> = Mutex::new(None);
    if !installed() {
        return Vec::new();
    }
    let go = AtomicBool::new(false);
    let mut running = Command::new("wsl.exe");
    running.args(["--list", "--running", "--quiet"]).env("WSL_UTF8", "1");
    let Ok(answer) = process::run(&mut running, String::new(), Duration::from_secs(20), &go) else { return Vec::new() };
    if !answer.success {
        return Vec::new();
    }
    let mut known = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let known = known.get_or_insert_default();
    let names = names(&answer.text);
    known.retain(|name, (time, _)| names.contains(name) && time.elapsed() < AGAIN);
    for name in &names {
        if !known.contains_key(name) {
            let answer = process::run(command(name).args(["df", "-Pk", "/"]), String::new(), Duration::from_secs(20), &go);
            let space = answer.ok().and_then(|a| crate::disks::parse_df(&a.text).pop());
            if let Some(space) = space {
                known.insert(
                    name.clone(),
                    (Instant::now(), Disk { id: format!("{SHARE}{name}"), label: "WSL".into(), kind: Kind::Network, ..space }),
                );
            }
        }
    }
    names.iter().filter_map(|n| known.get(n).map(|(_, d)| d.clone())).collect()
}

/// Everything on the disk of this Linux.
pub fn read(name: &str, root: &Path, filter: &Filter, progress: &Progress) -> Result<Folder, String> {
    let limit = Duration::from_secs(15 * 60);
    let output = process::run(command(name).args(LIST).arg("+"), String::new(), limit, &progress.cancel)?;
    // A file that went away meanwhile is an error too, so only an empty answer is one here.
    if output.text.is_empty() {
        let reason = output.errors.replace('\0', "");
        return Err(format!("WSL: {}", reason.trim().chars().take(300).collect::<String>()));
    }
    Ok(tree(&output.text, root, filter, progress))
}

fn tree(text: &str, root: &Path, filter: &Filter, progress: &Progress) -> Folder {
    let mut tree = Folder::default();
    let mut seen = HashSet::new();
    let mut folders: HashMap<PathBuf, bool> = HashMap::new();
    for line in text.lines() {
        let mut parts = line.splitn(6, ' ');
        let mut number = || parts.next().and_then(|p| p.parse::<u64>().ok());
        let (Some(id), Some(links), Some(blocks), Some(logical), Some(changed)) =
            (number(), number(), number(), number(), number())
        else {
            continue;
        };
        let Some(path) = parts.next().and_then(|p| p.strip_prefix('/')) else { continue };
        let mut names: Vec<&str> = path.split('/').collect();
        let Some(file) = names.pop().filter(|n| !n.is_empty()) else { continue };
        let folder = names.iter().fold(root.to_path_buf(), |path, name| path.join(name));
        let counts = *folders.entry(folder.clone()).or_insert_with(|| {
            let below = folder.ancestors().take(names.len());
            filter.within(&folder) && !below.into_iter().any(|f| filter.skips_folder(f))
        });
        let changed = u32::try_from(changed).unwrap_or(0);
        let all = blocks * 512;
        if !counts || !filter.takes(&folder, file, all, changed) {
            continue;
        }
        // A file with several names counts once.
        let size = if links > 1 && !seen.insert(id) { 0 } else { all };
        progress.files.fetch_add(1, Relaxed);
        progress.bytes.fetch_add(size, Relaxed);
        tree.add(&names, file, &Sum { size, logical, changed, ..Sum::default() });
    }
    tree.add_up_all();
    tree
}

/// What Linux itself needs: nothing in these folders may go, nor the folder of a user as a whole.
pub fn protects(path: &Path) -> bool {
    let text = path.to_string_lossy();
    let Some(rest) = text.strip_prefix(SHARE).or_else(|| text.strip_prefix(r"\\wsl$\")) else { return false };
    let below: Vec<&str> = rest.split('\\').skip(1).filter(|p| !p.is_empty()).collect();
    match below[..] {
        [] => true,
        ["home" | "root" | "tmp" | "srv"] | ["home", _] => true,
        ["home" | "root" | "tmp" | "srv", ..] => false,
        ["var", "cache" | "log" | "tmp", _, ..] => false,
        // Something that somebody put at the top.
        [first, ..] => [
            "bin",
            "boot",
            "dev",
            "etc",
            "init",
            "lib",
            "lost+found",
            "media",
            "mnt",
            "opt",
            "proc",
            "run",
            "sbin",
            "snap",
            "sys",
            "usr",
            "var",
        ]
        .iter()
        .any(|s| first == *s || (*s == "lib" && first.starts_with("lib"))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filter::Rules;

    #[test]
    fn knows_names() {
        assert_eq!(names("U\0b\0u\0n\0t\0u\0\r\0\n\0docker-desktop\nDebian\r\n"), ["Ubuntu", "Debian"]);
        assert_eq!(name(Path::new(r"\\wsl.localhost\Ubuntu-24.04\")).as_deref(), Some("Ubuntu-24.04"));
        assert_eq!(name(Path::new(r"C:\")), None);
        assert_eq!(name(Path::new(r"\\wsl.localhost\Ubuntu\home")), None);
    }

    #[test]
    fn keeps_linux_whole() {
        for (path, stays) in [
            ("", true),
            ("usr", true),
            (r"usr\share\x", true),
            ("lib64", true),
            ("home", true),
            (r"home\me", true),
            (r"home\me\big", false),
            (r"var\cache", true),
            (r"var\cache\apt", false),
            (r"var\lib\x", true),
            ("mine", false),
        ] {
            assert_eq!(protects(Path::new(&format!(r"\\wsl.localhost\Ubuntu\{path}"))), stays, "{path}");
        }
        assert!(!protects(Path::new(r"C:\usr")));
    }

    #[test]
    fn reads_the_answer_of_linux() {
        let text = "1 1 8 100 1700000000 /home/me/a b.txt\n2 2 16 8000 1700000000 /home/me/one\n2 2 16 8000 1700000000 /two\nstat: oops\n3 1 8 1 1700000000 /home/me/node_modules/x\n";
        let root = Path::new(r"\\wsl.localhost\U\");
        let filter = Filter::new(&Rules { skip_folders: "node_modules".into(), ..Rules::default() }, 0).unwrap();
        let all = tree(text, root, &filter, &Progress::default());
        let sum = all.sum();
        assert_eq!((sum.files, sum.size, sum.logical), (3, 24 * 512, 16100));
        assert!(all.at(&["home".into(), "me".into(), "node_modules".into()]).is_none());
        assert_eq!(tree(text, root, &Filter::default(), &Progress::default()).sum().files, 4);
    }

    /// The same commands, with the Linux tools that Git for Windows has.
    #[test]
    #[ignore = "needs Git for Windows"]
    fn the_question_is_right() {
        let folder = std::env::temp_dir().join(format!("disk-space-monitor-wsl-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("in side")).unwrap();
        std::fs::write(folder.join("in side/a b.txt"), "12345").unwrap();
        let bin = Path::new(r"C:\Program Files\Git\usr\bin");
        let mut command = Command::new(bin.join("find.exe"));
        command.current_dir(&folder).env("PATH", bin).env("MSYS_NO_PATHCONV", "1").arg(".").args(&LIST[2..]).arg("+");
        let output = process::run(&mut command, String::new(), Duration::from_secs(20), &AtomicBool::new(false)).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        let text = output.text.replace(" ./", " /");
        let all = tree(&text, Path::new(r"\\wsl.localhost\U\"), &Filter::default(), &Progress::default());
        assert_eq!((all.sum().files, all.sum().logical), (1, 5), "{text} {}", output.errors);
        assert!(all.at(&["in side".into()]).is_some());
    }
}
