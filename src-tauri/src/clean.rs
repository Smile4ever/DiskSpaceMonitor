//! The commands behind "Free up space".
use crate::claude::{self, Judgement, Verdict};
use crate::cloud;
use crate::files::CloudFiles;
use crate::filter::Filter;
use crate::index::Index;
use crate::language;
use crate::local;
use crate::monitor::{Disk, Kind};
use crate::scan::{self, Entry, Guard, Listing, Progress};
use crate::trash::trash;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

#[derive(Clone, Debug, Serialize)]
pub struct Item {
    id: usize,
    path: PathBuf,
    size: f64,
    folder: bool,
    changed: Option<String>,
    synced: bool,
    /// Other people lose it too.
    shared: bool,
    /// Whether this app can remove it.
    movable: bool,
    /// The account, when it is not on this computer.
    #[serde(skip)]
    cloud: Option<String>,
    /// None without Claude: then the size is all we know, and nothing can be ticked.
    verdict: Option<Verdict>,
    what: String,
    advice: String,
}

/// Cloud accounts are smaller than disks.
const SMALLEST_IN_CLOUD: u64 = 2 * 1024 * 1024;

#[derive(Default)]
pub struct Clean {
    /// What the window shows. Only this can be thrown away.
    items: Mutex<Vec<Item>>,
    progress: Mutex<Arc<Progress>>,
    busy: AtomicBool,
    indexes: Mutex<HashMap<PathBuf, Arc<Index>>>,
    /// A reading of a drive that is not followed; stops when nobody waits for it.
    pub browsing: Mutex<Arc<Progress>>,
    clouds: Mutex<HashMap<String, Arc<CloudFiles>>>,
    chat: Mutex<Arc<Progress>>,
}

/// The window calls an account "cloud dropbox-2"; a disk never has such a name.
pub fn account(app: &AppHandle, place: &str) -> Result<Option<cloud::Account>, String> {
    let Some(remote) = place.strip_prefix("cloud ") else { return Ok(None) };
    let mut accounts = cloud::accounts(&own_folder(app)?).into_iter();
    accounts.find(|a| a.remote == remote).map(Some).ok_or_else(|| "This account is not connected any more.".into())
}

/// Next to the program, when somebody made this folder there: then nothing is kept elsewhere on the computer.
pub fn portable() -> Option<PathBuf> {
    let folder = std::env::current_exe().ok()?.with_file_name("Disk Space Monitor data");
    folder.is_dir().then_some(folder)
}

pub fn own_folder(app: &AppHandle) -> Result<PathBuf, String> {
    if let Some(folder) = portable() {
        return Ok(folder);
    }
    app.path().app_local_data_dir().map_err(|e| e.to_string())
}

pub fn cloud_files(app: &AppHandle, remote: &str) -> Result<Arc<CloudFiles>, String> {
    let folder = own_folder(app)?;
    if cloud::accounts(&folder).iter().any(|a| a.remote == remote && !a.lists) {
        return Err("The app can only see how much is free in this account, not which files there are.".into());
    }
    let clean = app.state::<Clean>();
    let mut clouds = lock(&clean.clouds);
    Ok(clouds.entry(remote.into()).or_insert_with(|| Arc::new(CloudFiles::new(&folder, remote))).clone())
}

/// When an account is disconnected.
pub fn forget_cloud(app: &AppHandle, remote: &str) {
    if let Ok(files) = cloud_files(app, remote) {
        files.remove();
    }
    lock(&app.state::<Clean>().clouds).remove(remote);
    crate::explore::forget(app, &format!("cloud {remote}"));
}

/// Keeps the lists of files of all accounts up to date, so that nobody has to wait for them.
/// Says whether every account has a list. One by one: rclone writes to one settings file.
pub fn prepare_clouds(app: &AppHandle) -> bool {
    let Ok(folder) = own_folder(app) else { return false };
    let mut all = true;
    for account in cloud::accounts(&folder).iter().filter(|a| a.lists) {
        all &= cloud_files(app, &account.remote).is_ok_and(|f| f.prepare());
    }
    all
}

/// After something was plugged in or taken out: the same letter can be another stick now.
pub fn forget_loose(app: &AppHandle) {
    lock(&app.state::<Clean>().indexes).retain(|_, index| index.follows());
}

pub fn index(app: &AppHandle, root: PathBuf, follow: bool) -> Arc<Index> {
    let rules = app.state::<crate::App>().state().settings.filter.clone();
    let filter = || Filter::new(&rules, jiff::Timestamp::now().as_second()).unwrap_or_default();
    lock(&app.state::<Clean>().indexes)
        .entry(root.clone())
        .or_insert_with(|| Arc::new(Index::new(root, follow, filter())))
        .clone()
}

/// Makes the trees that nobody looks at small.
pub fn rest(app: &AppHandle) {
    // Not under the lock, because packing takes a moment.
    let indexes: Vec<Arc<Index>> = lock(&app.state::<Clean>().indexes).values().cloned().collect();
    indexes.iter().for_each(|index| index.rest());
    let clouds: Vec<Arc<CloudFiles>> = lock(&app.state::<Clean>().clouds).values().cloned().collect();
    clouds.iter().for_each(|files| files.rest());
}

/// After the filter changed: what was read before does not count any more.
pub fn forget_disks(app: &AppHandle) {
    for (_, index) in lock(&app.state::<Clean>().indexes).drain() {
        index.progress().cancel.store(true, Relaxed);
    }
}

/// Reads the disk of the user ahead of time, slowly, so that the first analysis is quick too.
pub fn prepare(app: &AppHandle) {
    let Ok(home) = app.path().home_dir() else { return };
    if let Some(root) = home.ancestors().last().filter(|_| crate::index::FOLLOWS) {
        index(app, root.into(), true).prepare();
    }
}

pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Ends the busy state, however the work ends.
struct Busy(AppHandle);
impl Busy {
    fn start(app: &AppHandle) -> Result<Self, String> {
        if app.state::<Clean>().busy.swap(true, Relaxed) {
            return Err("Still busy.".into());
        }
        Ok(Self(app.clone()))
    }
}
impl Drop for Busy {
    fn drop(&mut self) {
        self.0.state::<Clean>().busy.store(false, Relaxed);
    }
}

pub fn guard(app: &AppHandle) -> Result<Guard, String> {
    let home = app.path().home_dir().map_err(|e| e.to_string())?;
    Ok(Guard::new(&home, &own_folder(app)?))
}

fn item(id: usize, e: &Entry) -> Item {
    Item {
        id,
        path: e.path.clone(),
        size: e.size as f64 / (1024.0 * 1024.0 * 1024.0),
        folder: e.folder,
        changed: e.changed.clone(),
        synced: scan::synced(&e.path),
        shared: false,
        movable: false,
        cloud: None,
        verdict: None,
        what: String::new(),
        advice: String::new(),
    }
}

/// Checks the answer: only entries from the list, once, no overlap, and nothing protected to tick.
fn combine(entries: &[Entry], judgements: Vec<Judgement>, protects: impl Fn(&Path) -> bool) -> Vec<Item> {
    let mut items: Vec<Item> = Vec::new();
    for j in judgements {
        let Some(entry) = entries.get(j.number) else { continue };
        if items.iter().any(|i| i.id == j.number) {
            continue;
        }
        let verdict = if protects(&entry.path) { Verdict::Manual } else { j.verdict };
        let movable = verdict != Verdict::Manual;
        items.push(Item { verdict: Some(verdict), movable, what: j.what, advice: j.advice, ..item(j.number, entry) });
    }
    // Of a folder and something inside it, keep the smaller choice.
    let paths: Vec<PathBuf> = items.iter().map(|i| i.path.clone()).collect();
    items.retain(|i| !paths.iter().any(|p| *p != i.path && scan::inside(p, &i.path)));
    items
}

#[tauri::command]
pub async fn analyse(app: AppHandle, disk: String, ai: bool) -> Result<Vec<Item>, String> {
    tauri::async_runtime::spawn_blocking(move || run(&app, &disk, ai)).await.map_err(|e| e.to_string())?
}

pub fn find(app: &AppHandle, disk: &str) -> Result<(PathBuf, Disk), String> {
    let found = crate::all_disks(app).into_iter().find(|d| d.id == disk).ok_or("This disk is not there any more.")?;
    Ok((if cfg!(windows) { PathBuf::from(format!("{disk}\\")) } else { PathBuf::from(disk) }, found))
}

/// Tells the window how far the reading is.
pub fn with_progress<T>(app: &AppHandle, now: impl Fn() -> Arc<Progress> + Send + 'static, work: impl FnOnce() -> T) -> T {
    let done = Arc::new(AtomicBool::new(false));
    let reporter = {
        let (app, done) = (app.clone(), done.clone());
        std::thread::spawn(move || {
            while !done.load(Relaxed) {
                let progress = now();
                let _ = app.emit("scanned", (progress.files.load(Relaxed), progress.bytes.load(Relaxed)));
                std::thread::sleep(Duration::from_millis(300));
            }
        })
    };
    let result = work();
    done.store(true, Relaxed);
    let _ = reporter.join();
    result
}

#[tauri::command]
pub fn cancel_browse(app: AppHandle) {
    lock(&app.state::<Clean>().browsing).cancel.store(true, Relaxed);
}

#[tauri::command(async)]
pub fn reveal_folder(app: AppHandle, disk: String, below: Vec<String>) -> Result<(), String> {
    if let Some(account) = account(&app, &disk)? {
        return open_cloud(&account, &format!("/{}", below.join("/")), true);
    }
    let path = below.iter().fold(find(&app, &disk)?.0, |path, name| path.join(name));
    local::show(&path)
}

/// Where an item of a cloud account is on this computer, when it is synced.
pub fn synced_path(app: &AppHandle, disk: &str, below: &[String]) -> Option<PathBuf> {
    local::inside(&synced_folder(app, &account(app, disk).ok()??)?, below)
}

/// The folder on this computer that an account is synced with.
pub fn synced_folder(app: &AppHandle, account: &cloud::Account) -> Option<PathBuf> {
    let accounts = cloud::accounts(&own_folder(app).ok()?);
    let others: Vec<_> = accounts.iter().filter(|a| a.service.id == account.service.id && a.remote != account.remote).collect();
    let google = crate::all_disks(app).into_iter().filter(|d| d.kind == Kind::Fixed && d.label.contains("Google"));
    let google: Vec<_> = google.filter_map(|d| find(app, &d.id).ok()).map(|(root, _)| root).collect();
    let folders = local::folders(account.service.id, &app.path().home_dir().ok()?, &google);
    if !account.lists {
        return local::only(folders, account.user.as_deref(), others.is_empty());
    }
    let top = |remote: &str| Some(cloud_files(app, remote).ok()?.known()?.top);
    let mine = top(&account.remote)?;
    let others: Vec<_> = others.iter().filter_map(|a| top(&a.remote)).collect();
    folders.into_iter().find(|f| local::fits(&local::names(f), &mine, &others))
}

#[tauri::command(async)]
pub fn has_local(app: AppHandle, disk: String, below: Vec<String>) -> bool {
    synced_path(&app, &disk, &below).is_some()
}

/// Opens a file with its own program, as the file manager does: a program starts.
#[tauri::command(async)]
pub fn open_file(app: AppHandle, disk: String, below: Vec<String>) -> Result<(), String> {
    let path = if account(&app, &disk)?.is_some() {
        synced_path(&app, &disk, &below)
    } else {
        local::inside(&find(&app, &disk)?.0, &below)
    };
    let path = path.filter(|p| p.is_file()).ok_or("This file is gone.")?;
    tauri_plugin_opener::open_path(path, None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command(async)]
pub fn reveal_local(app: AppHandle, disk: String, below: Vec<String>) -> Result<(), String> {
    local::show(&synced_path(&app, &disk, &below).ok_or("This folder is gone.")?)
}

/// The website of the service; for Dropbox at the right folder.
fn open_cloud(account: &cloud::Account, path: &str, folder: bool) -> Result<(), String> {
    let escape = |text: &str| {
        let byte = |b: u8| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' | b'/' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        };
        text.bytes().map(byte).collect::<String>()
    };
    let url = match account.service.id {
        "dropbox" if folder => format!("https://www.dropbox.com/home{}", escape(path.trim_end_matches('/'))),
        "dropbox" => {
            let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
            format!("https://www.dropbox.com/home{}?preview={}", escape(parent), escape(name))
        }
        "drive" => "https://drive.google.com/drive/quota".into(),
        "box" => "https://app.box.com/".into(),
        "pcloud" => "https://my.pcloud.com/".into(),
        cloud::MEGA => "https://mega.nz/fm".into(),
        "yandex" => "https://disk.yandex.com/".into(),
        _ if account.service.storage => return Err("This storage has no website.".into()),
        _ => "https://onedrive.live.com/".into(),
    };
    tauri_plugin_opener::open_url(url, None::<&str>).map_err(|e| e.to_string())
}

fn run(app: &AppHandle, disk: &str, ai: bool) -> Result<Vec<Item>, String> {
    let _busy = Busy::start(app)?;
    let clean = app.state::<Clean>();
    lock(&clean.items).clear();
    let progress = Arc::new(Progress::default());
    *lock(&clean.progress) = progress.clone();

    let account = account(app, disk)?;
    let home = app.path().home_dir().map_err(|e| e.to_string())?;
    let program = if ai {
        Some(claude::find(&home).ok_or("Claude Code is not installed. You can still list the largest items.")?)
    } else {
        None
    };
    let place = account.as_ref().map_or_else(claude::this_computer, |a| claude::cloud(a.service.name));
    let files = account.as_ref().map(|a| cloud_files(app, &a.remote)).transpose()?;
    let entries = if let Some(files) = &files {
        let shown = files.clone();
        with_progress(
            app,
            move || shown.progress(),
            || files.with(true, &progress, |_, tree| tree.largest(Path::new("/"), SMALLEST_IN_CLOUD)),
        )?
    } else {
        let (root, found) = find(app, disk)?;
        if found.kind != Kind::Fixed {
            return Err("Only for the disks inside this computer and cloud storage.".into());
        }
        let index = index(app, root, true);
        let shown = index.clone();
        with_progress(app, move || shown.progress(), || index.largest(&progress))?
    };

    let mut items: Vec<Item> = match program {
        None => entries.iter().take(60).enumerate().map(|(id, e)| item(id, e)).collect(),
        Some(program) => {
            let _ = app.emit("asking", entries.len());
            let guard = guard(app)?;
            let protects = |path: &Path| account.is_none() && guard.protects(path);
            let answer = claude::judge(&program, &own_folder(app)?, &place, language::name(), &entries, &progress.cancel)?;
            combine(&entries, answer, protects)
        }
    };
    if let (Some(account), Some(files)) = (&account, &files) {
        for item in &mut items {
            let path = cloud::slashes(&item.path);
            item.shared = files.with(false, &progress, |f, _| f.shared(&path))?;
            item.path = path.into();
            item.movable &= account.service.can_delete;
            item.synced = false;
            item.cloud = Some(account.remote.clone());
        }
    }
    *lock(&clean.items) = items.clone();
    Ok(items)
}

#[tauri::command]
pub fn cancel_analysis(app: AppHandle) {
    lock(&app.state::<Clean>().progress).cancel.store(true, Relaxed);
}

/// The names in a path that Claude gave, below the root of this place. None when it is somewhere else.
fn parts(path: &str, root: &str) -> Option<Vec<String>> {
    let path = path.trim().replace('\\', "/");
    let root = root.trim_end_matches('/');
    let start = path.get(..root.len()).filter(|s| s.eq_ignore_ascii_case(root))?;
    let names: Vec<String> = path[start.len()..].split('/').filter(|n| !n.is_empty()).map(Into::into).collect();
    (!names.iter().any(|n| n == ".." || n == ".")).then_some(names)
}

/// What Claude gets to see of a folder: names, sizes and dates.
fn describe(path: &str, listing: &Listing, mut files: Vec<(String, u64, Option<String>)>) -> String {
    const SHOWN: usize = 40;
    let clean = |name: &str| name.replace(char::is_control, " ");
    let mut text = format!("{} ({:.2} GB):\n", clean(path), listing.total);
    let folders: Vec<_> = listing.items.iter().filter(|i| i.folder).collect();
    for folder in folders.iter().take(SHOWN) {
        text += &format!("folder | {:.3} GB | {}\n", folder.size, clean(&folder.name));
    }
    files.sort_by_key(|f| std::cmp::Reverse(f.1));
    for (name, size, month) in files.iter().take(SHOWN) {
        text += &format!("file | {:.1} MB | {} | {}\n", *size as f64 / 1048576.0, month.as_deref().unwrap_or("?"), clean(name));
    }
    if folders.len() > SHOWN || files.len() > SHOWN {
        text += &format!(
            "and {} more folders and {} more files\n",
            folders.len().saturating_sub(SHOWN),
            files.len().saturating_sub(SHOWN)
        );
    }
    text
}

fn files_in(path: &Path) -> Vec<(String, u64, Option<String>)> {
    let row = |e: std::fs::DirEntry| {
        let meta = e.metadata().ok().filter(|m| m.is_file())?;
        let month =
            meta.modified().ok().and_then(|t| jiff::ZonedDateTime::try_from(t).ok()).map(|t| t.strftime("%Y-%m").to_string());
        Some((e.file_name().to_string_lossy().into_owned(), meta.len(), month))
    };
    std::fs::read_dir(path).into_iter().flatten().flatten().filter_map(row).collect()
}

/// The name as it is in the list, its size in GB and whether it is a folder.
fn known(names: &[String], browse: impl Fn(&[String]) -> Option<Listing>) -> Result<(Vec<String>, f64, bool), String> {
    let (name, above) = names.split_last().ok_or("this is everything")?;
    let mut items = browse(above).ok_or("not in the list")?.items;
    let at = items.iter().position(|i| i.name == *name);
    let at = at.or_else(|| items.iter().position(|i| i.name.to_lowercase() == name.to_lowercase())).ok_or("not in the list")?;
    let item = items.swap_remove(at);
    Ok((above.iter().cloned().chain([item.name]).collect(), item.size, item.folder))
}

/// A question about the files of a place. `below` is the folder the user looks at.
#[tauri::command]
pub async fn chat(
    app: AppHandle,
    disk: String,
    below: Vec<String>,
    messages: Vec<claude::Message>,
) -> Result<claude::Reply, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let progress = Arc::new(Progress::default());
        // A new question replaces one that is still going on.
        let before = std::mem::replace(&mut *lock(&app.state::<Clean>().chat), progress.clone());
        before.cancel.store(true, Relaxed);
        let home = app.path().home_dir().map_err(|e| e.to_string())?;
        let program = claude::find(&home).ok_or("Claude Code is not installed.")?;

        let account = account(&app, &disk)?;
        let folder = own_folder(&app)?;
        type Look<'a> = &'a dyn Fn(&str) -> String;
        type Check<'a> = &'a dyn Fn(&str) -> Result<claude::Offer, String>;
        let ask = |name: &str, start: &str, entries: Vec<Entry>, look: Look, offer: Check| {
            let here = format!("{start}/{}", below.join("/"));
            let context = format!(
                "{name}\nThe user now looks at this folder:\n{}\nThe largest files and folders:\n{}",
                look(&here),
                claude::list(&entries[..entries.len().min(150)])
            );
            let look = |path: &str| {
                let _ = app.emit("looking", path);
                look(path)
            };
            claude::chat(&program, &folder, &context, &messages, look, offer, &progress.cancel)
        };
        if let Some(account) = account {
            let files = cloud_files(&app, &account.remote)?;
            let entries = files.with(false, &progress, |_, tree| tree.largest(Path::new("/"), SMALLEST_IN_CLOUD))?;
            let look = |path: &str| {
                let found = parts(path, "").and_then(|names| {
                    let (list, direct) = files
                        .with(false, &progress, |f, tree| (tree.browse(&names), f.direct(&format!("/{}", names.join("/")))))
                        .ok()?;
                    Some(describe(path, &list?, direct))
                });
                found.unwrap_or_else(|| format!("{path}: no such folder"))
            };
            let offer = |path: &str| {
                if !account.service.can_delete {
                    return Err("the app may only read in this account; the user can delete on its website".into());
                }
                let names = parts(path, "").ok_or("not in this account")?;
                files.with(false, &progress, |f, tree| {
                    let (path, size, folder) = known(&names, |above| tree.browse(above))?;
                    let shared = f.shared(&format!("/{}", path.join("/")));
                    Ok(claude::Offer { path, size, folder, synced: false, shared })
                })?
            };
            return ask(&claude::cloud(account.service.name), "", entries, &look, &offer);
        }
        let (root, found) = find(&app, &disk)?;
        let index = index(&app, root.clone(), found.kind == Kind::Fixed);
        let entries = index.known(&progress)?;
        let start = disk.trim_end_matches('/');
        let look = |path: &str| {
            let found = parts(path, start).and_then(|names| {
                // Only folders of the index, so no links to somewhere else.
                let list = index.browse(&names, false, &progress).ok()?;
                let full = names.iter().fold(root.clone(), |p, n| p.join(n));
                Some(describe(path, &list, files_in(&full)))
            });
            found.unwrap_or_else(|| format!("{path}: no such folder, or a file"))
        };
        let guard = guard(&app)?;
        let offer = |path: &str| {
            let names = parts(path, start).ok_or("not on this disk")?;
            let full = crate::explore::allowed(&root, &names, &guard).map_err(|e| match e.as_str() {
                "protected" => "the system or this app needs it, or it is a personal folder as a whole".to_string(),
                _ => "it does not exist".to_string(),
            })?;
            let (path, size, folder) = known(&names, |above| index.browse(above, false, &progress).ok())?;
            Ok(claude::Offer { path, size, folder, synced: scan::synced(&full), shared: false })
        };
        ask(&claude::this_computer(), start, entries, &look, &offer)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub fn cancel_chat(app: AppHandle) {
    lock(&app.state::<Clean>().chat).cancel.store(true, Relaxed);
}

#[derive(Serialize)]
pub struct Outcome {
    moved: Vec<usize>,
    failed: Vec<(usize, String)>,
}

#[tauri::command]
pub async fn move_to_trash(app: AppHandle, ids: Vec<usize>) -> Result<Outcome, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _busy = Busy::start(&app)?;
        let guard = guard(&app)?;
        let clean = app.state::<Clean>();
        let chosen: Vec<Item> = lock(&clean.items).iter().filter(|i| ids.contains(&i.id)).cloned().collect();
        let mut in_cloud = false;
        let mut outcome = Outcome { moved: Vec::new(), failed: Vec::new() };
        for item in chosen {
            // Check again: the list may be old by now.
            let allowed = item.movable && matches!(item.verdict, Some(Verdict::Safe | Verdict::Ask));
            let result = match &item.cloud {
                _ if !allowed => Err("protected".into()),
                Some(remote) => cloud_files(&app, remote).and_then(|f| f.delete(&cloud::slashes(&item.path))),
                None if guard.protects(&item.path) => Err("protected".into()),
                None => trash(&item.path),
            };
            in_cloud |= item.cloud.is_some();
            match result {
                Ok(()) => outcome.moved.push(item.id),
                Err(e) => outcome.failed.push((item.id, e)),
            }
        }
        lock(&clean.items).retain(|i| !outcome.moved.contains(&i.id));
        if in_cloud {
            crate::check_clouds(&app, None);
        } else {
            crate::check(&app);
        }
        Ok(outcome)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command(async)]
pub fn reveal(app: AppHandle, id: usize) -> Result<(), String> {
    let item = lock(&app.state::<Clean>().items).iter().find(|i| i.id == id).cloned().ok_or("Not in the list any more.")?;
    if let Some(remote) = &item.cloud {
        let account = account(&app, &format!("cloud {remote}"))?.ok_or("Unknown account.")?;
        return open_cloud(&account, &cloud::slashes(&item.path), item.folder);
    }
    local::show(&item.path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_paths() {
        assert_eq!(parts("C:\\Users\\Test\\", "C:"), Some(vec!["Users".to_string(), "Test".into()]));
        assert_eq!(parts("c:/", "C:"), Some(vec![]));
        assert_eq!(parts("D:\\x", "C:"), None);
        assert_eq!(parts("C:\\a\\..\\b", "C:"), None);
        assert_eq!(parts("/A/b", ""), Some(vec!["A".to_string(), "b".into()]));
    }

    /// Shows how long a whole disk takes: cargo test -- --ignored --nocapture
    #[test]
    #[ignore = "reads the whole disk"]
    fn measures_this_computer() {
        let index = Index::new(PathBuf::from(if cfg!(windows) { "C:\\" } else { "/" }), true, Default::default());
        let mut found = Vec::new();
        for round in ["first", "again"] {
            let (start, progress) = (std::time::Instant::now(), Arc::new(Progress::default()));
            found = index.largest(&progress).unwrap();
            let gb = progress.bytes.load(Relaxed) >> 30;
            println!("{round}: {} files, {gb} GB read, {:?}", progress.files.load(Relaxed), start.elapsed());
            std::thread::sleep(Duration::from_secs(10));
        }
        assert!(!found.is_empty());
    }

    #[test]
    fn checks_the_answer() {
        let home = PathBuf::from(if cfg!(windows) { "C:\\Users\\Test" } else { "/home/test" });
        let system = if cfg!(windows) { "C:\\Windows\\WinSxS" } else { "/usr/lib" };
        let entry = |path: PathBuf| Entry { path, size: 1 << 30, folder: true, changed: None };
        let entries = [entry(system.into()), entry(home.join("a")), entry(home.join("a/b")), entry(home.join("ab"))];
        let judge = |number, verdict| Judgement { number, verdict, what: String::new(), advice: String::new() };
        let answer = [0, 1, 2, 2, 3, 99].map(|n| judge(n, Verdict::Safe)).into();
        let items = combine(&entries, answer, |p| Guard::new(&home, &home.join("own")).protects(p));
        let result: Vec<_> = items.iter().map(|i| (i.id, i.verdict.unwrap())).collect();
        assert_eq!(result, [(0, Verdict::Manual), (2, Verdict::Safe), (3, Verdict::Safe)]);
    }
}
