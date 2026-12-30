//! The commands behind "What takes up space": lists, the map, and what you can do with files.
use crate::clean::{account, cloud_files, find, guard, index, lock, synced_folder, synced_path, with_progress, Clean};
use crate::cloud::Account;
use crate::files::CloudFiles;
use crate::index::{Event, Index};
use crate::local;
use crate::map::{self, Colours, Map, Options, Own, Spot, Tone};
use crate::monitor::{Disk, Kind};
use crate::scan::{Changes, Folder, Guard, Item, Listing, Progress, Sum, GB};
use crate::shell::{self, Look};
use crate::trash;
use crate::{rights, saved, tidy, twins};
use rayon::prelude::*;
use serde::Serialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_dialog::DialogExt;

const GONE: &str = "This folder is gone.";
/// More rows than anybody reads.
const MOST: usize = 5000;

type Types = Arc<(HashMap<String, Sum>, Colours)>;

#[derive(Default)]
pub struct Explore {
    /// Lists that were opened from a file, by the name the window has for them.
    saved: Mutex<HashMap<String, Arc<Folder>>>,
    /// The kinds of files of a whole disk, as long as nothing on it changes.
    types: Mutex<HashMap<String, (Sum, Types)>>,
    /// What the window shows now, with its number.
    map: Mutex<Option<(u64, Map)>>,
    /// Long work of one tab: files that are the same, permissions or deleted files.
    work: Mutex<Arc<Progress>>,
    #[cfg(windows)]
    phones: Mutex<HashMap<String, Arc<crate::phones::Phone>>>,
    /// The deleted files that were found last, and on which disk.
    #[cfg(windows)]
    lost: Mutex<Option<(String, Vec<crate::lost::Lost>)>>,
    /// Where the window wants to save deleted files.
    save_to: Mutex<Option<PathBuf>>,
    /// A folder that the app was started with.
    pub asked: Mutex<Option<PathBuf>>,
}

/// Where a list comes from.
enum Source {
    Disk(PathBuf, Disk, Arc<Index>),
    Cloud(Arc<CloudFiles>),
    /// An account that is synced with this folder on a disk, given as the names below the root.
    Synced(PathBuf, Vec<String>, Arc<Index>),
    Saved(Arc<Folder>),
    #[cfg(windows)]
    Phone(Arc<crate::phones::Phone>),
}

impl Source {
    fn of(app: &AppHandle, place: &str) -> Result<Self, String> {
        if let Some(folder) = lock(&app.state::<Explore>().saved).get(place) {
            return Ok(Self::Saved(folder.clone()));
        }
        if let Some(account) = account(app, place)? {
            if let Some(synced) = Self::synced(app, &account) {
                return Ok(synced);
            }
            return cloud_files(app, &account.remote).map(Self::Cloud);
        }
        #[cfg(windows)]
        if place.starts_with(crate::phones::PREFIX) {
            find(app, place)?;
            let explore = app.state::<Explore>();
            let mut phones = lock(&explore.phones);
            return Ok(Self::Phone(
                phones.entry(place.into()).or_insert_with(|| Arc::new(crate::phones::Phone::new(place))).clone(),
            ));
        }
        let (root, disk) = find(app, place)?;
        let index = index(app, root.clone(), disk.kind == Kind::Fixed);
        Ok(Self::Disk(root, disk, index))
    }

    /// Dropbox or Google Drive on this computer goes before its list: that follows every change at once. Not when a part of
    /// the account is not synced, or left out by the filter, because then it would not show everything.
    fn synced(app: &AppHandle, account: &Account) -> Option<Self> {
        if !["dropbox", "drive"].contains(&account.service.id) {
            return None;
        }
        let (place, below) = place_of(app, &synced_folder(app, account)?)?;
        let (root, _) = find(app, &place).ok().filter(|(_, d)| d.kind == Kind::Fixed)?;
        let index = index(app, root.clone(), true);
        // Without permission to see the files there is no list to compare with, or to show instead.
        if !account.lists {
            return Some(Self::Synced(root, below, index));
        }
        let all = cloud_files(app, &account.remote).ok()?.known()?.sum;
        let here = index.ready(|tree| tree.at(&below).map(|f| f.as_in_cloud().sum()))??;
        // The list can be an hour old, so it does not have to be exact.
        let most = |here: u64, all: u64| here >= all - all / 100;
        let complete = most(here.files.into(), all.files.into()) && most(here.logical, all.logical);
        complete.then_some(Self::Synced(root, below, index))
    }

    fn progress(&self) -> Arc<Progress> {
        match self {
            Self::Synced(_, _, index) | Self::Disk(_, _, index) => index.progress(),
            Self::Cloud(files) => files.progress(),
            Self::Saved(_) => Arc::default(),
            #[cfg(windows)]
            Self::Phone(phone) => phone.progress(),
        }
    }

    fn with<T>(&self, fresh: bool, progress: &Arc<Progress>, work: impl FnOnce(&Folder) -> T) -> Result<T, String> {
        match self {
            Self::Disk(_, _, index) => index.with(fresh, progress, work),
            Self::Cloud(files) => files.with(fresh, progress, |_, tree| work(tree)),
            Self::Synced(_, folder, index) => index
                .with(fresh, progress, |tree| tree.at(folder).map(Folder::as_in_cloud))?
                .map(|tree| work(&tree))
                .ok_or_else(|| GONE.into()),
            Self::Saved(folder) => Ok(work(folder)),
            #[cfg(windows)]
            Self::Phone(phone) => phone.tree(fresh, progress).map(|tree| work(&tree)),
        }
    }

    /// One folder, as last read.
    fn at<T>(&self, below: &[String], work: impl FnOnce(&Folder) -> T) -> Result<T, String> {
        self.with(false, &Arc::default(), |tree| tree.at(below).map(work))?.ok_or_else(|| GONE.into())
    }
}

/// Everything here can take a while.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work).await.map_err(|e| e.to_string())?
}

/// Where something is on this computer. The names cannot lead out of the disk or the synced folder.
fn path(app: &AppHandle, place: &str, below: &[String]) -> Result<PathBuf, String> {
    let found = match Source::of(app, place)? {
        Source::Disk(root, ..) => local::inside(&root, below),
        Source::Cloud(..) | Source::Synced(..) => synced_path(app, place, below),
        Source::Saved(_) => None,
        #[cfg(windows)]
        Source::Phone(_) => None,
    };
    found.ok_or_else(|| "This file is gone.".into())
}

#[tauri::command]
pub async fn browse(app: AppHandle, disk: String, below: Vec<String>, fresh: bool) -> Result<Listing, String> {
    blocking(move || {
        let source = Source::of(&app, &disk)?;
        let progress = Arc::new(Progress::default());
        // A disk that is followed is read to the end, for the next time.
        if !matches!(&source, Source::Synced(..)) && !matches!(&source, Source::Disk(_, d, _) if d.kind == Kind::Fixed) {
            *lock(&app.state::<Clean>().browsing) = progress.clone();
        }
        // Maybe the window was closed during a pause.
        source.progress().pause.store(false, Relaxed);
        let shown = Source::of(&app, &disk)?;
        let now = move || shown.progress();
        with_progress(&app, now, || source.with(fresh, &progress, |tree| tree.browse(&below)))?.ok_or_else(|| GONE.into())
    })
    .await
}

#[tauri::command(async)]
pub fn pause(app: AppHandle, disk: String, on: bool) -> Result<(), String> {
    Source::of(&app, &disk)?.progress().pause.store(on, Relaxed);
    Ok(())
}

/// Reads one folder again, with everything in it.
#[tauri::command]
pub async fn reread(app: AppHandle, disk: String, below: Vec<String>) -> Result<(), String> {
    blocking(move || {
        let Source::Disk(root, _, index) = Source::of(&app, &disk)? else { return Ok(()) };
        changed(&root, &index, &[below])
    })
    .await
}

fn changed(root: &Path, index: &Index, items: &[Vec<String>]) -> Result<(), String> {
    let mut changes = Changes::default();
    for item in items {
        let path = item.iter().fold(root.to_path_buf(), |p, n| p.join(n));
        if let Some(parent) = path.parent().filter(|_| !item.is_empty()) {
            changes.folders.insert(parent.into());
            changes.replaced.insert(path);
        }
    }
    index.reread(&changes)
}

fn types_of(app: &AppHandle, place: &str, source: &Source) -> Result<Types, String> {
    let explore = app.state::<Explore>();
    let known = lock(&explore.types).get(place).cloned();
    let (sum, types) = source.with(false, &Arc::default(), |tree| match known {
        Some((sum, types)) if sum == tree.sum() => (sum, types),
        _ => {
            let types = tree.types();
            let colours = map::colours(&types);
            (tree.sum(), Arc::new((types, colours)))
        }
    })?;
    lock(&explore.types).insert(place.into(), (sum, types.clone()));
    Ok(types)
}

#[derive(Serialize)]
pub struct Type {
    extension: String,
    colour: String,
    size: f64,
    logical: f64,
    files: u32,
}

/// The extensions in a folder, the largest first. The colours are those of the whole disk.
#[tauri::command]
pub async fn types(app: AppHandle, disk: String, below: Vec<String>, tone: Tone, own: Option<Own>) -> Result<Vec<Type>, String> {
    blocking(move || {
        let source = Source::of(&app, &disk)?;
        let all = types_of(&app, &disk, &source)?;
        let here = if below.is_empty() { None } else { Some(source.at(&below, Folder::types)?) };
        let row = |(extension, sum): (&String, &Sum)| Type {
            extension: extension.clone(),
            colour: map::hex(&all.1, extension, tone, own.as_ref()),
            size: sum.size as f64 / GB,
            logical: sum.logical as f64 / GB,
            files: sum.files,
        };
        Ok(map::ranking(here.as_ref().unwrap_or(&all.0)).into_iter().map(row).collect())
    })
    .await
}

/// Draws the map: the length of a text in four bytes, that text with
/// the names on the map and how many levels it has, and the pixels.
#[tauri::command]
pub async fn draw(
    app: AppHandle,
    disk: String,
    below: Vec<String>,
    number: u64,
    options: Options,
) -> Result<tauri::ipc::Response, String> {
    blocking(move || {
        let source = Source::of(&app, &disk)?;
        let colours = types_of(&app, &disk, &source)?;
        let bytes = |gb: f64| (gb.max(0.0) * GB) as u64;
        let (map, pixels) = source.at(&below, |folder| {
            let mut extra = Vec::new();
            if let (Source::Disk(_, disk, _), true) = (&source, below.is_empty()) {
                if options.free {
                    extra.push(("free", bytes(disk.free)));
                }
                if options.unknown {
                    extra.push(("unknown", bytes(disk.total - disk.free).saturating_sub(folder.sum().size)));
                }
            }
            map::draw(folder, &extra, &colours.1, &options)
        })?;
        let text = serde_json::to_vec(&(&map.labels, map.levels)).map_err(|e| e.to_string())?;
        let mut answer = Vec::with_capacity(4 + text.len() + pixels.len());
        answer.extend((text.len() as u32).to_le_bytes());
        answer.extend(text);
        answer.extend(pixels);
        *lock(&app.state::<Explore>().map) = Some((number, map));
        Ok(tauri::ipc::Response::new(answer))
    })
    .await
}

fn on_map<T>(app: &AppHandle, number: u64, work: impl FnOnce(&Map) -> T) -> Option<T> {
    lock(&app.state::<Explore>().map).as_ref().filter(|(n, _)| *n == number).map(|(_, map)| work(map))
}

/// What is at a pixel of the map.
#[tauri::command(async)]
pub fn point(app: AppHandle, number: u64, x: f32, y: f32) -> Option<Spot> {
    on_map(&app, number, |map| map.point(x, y)).flatten()
}

/// Where these are on the map.
#[tauri::command(async)]
pub fn locate(app: AppHandle, number: u64, paths: Vec<Vec<String>>) -> Vec<Spot> {
    on_map(&app, number, |map| paths.iter().filter_map(|p| map.locate(p)).collect()).unwrap_or_default()
}

#[derive(Serialize)]
pub struct Results {
    items: Vec<Item>,
    /// Also of what does not fit in the list.
    count: usize,
    size: f64,
}

/// Collects what fits, the largest first.
fn collect(folder: &Folder, above: &[String], most: usize, fits: impl Fn(&str, bool, &Sum) -> bool) -> Results {
    let mut found: Vec<(Vec<&str>, &str, bool, Sum)> = Vec::new();
    let (mut count, mut size) = (0, 0);
    folder.each(&mut Vec::new(), &mut |below, name, folder, sum| {
        if !fits(name, folder.is_some(), &sum) {
            return;
        }
        count += 1;
        // A folder counts with what is in it, so together that would be too much.
        size += if folder.is_some() { 0 } else { sum.size };
        found.push((below.to_vec(), name, folder.is_some(), sum));
        // Now and then only the largest stay, so that millions of files fit.
        if found.len() > most * 20 {
            found.sort_by_key(|f| std::cmp::Reverse((f.3.size, f.3.logical)));
            found.truncate(most);
        }
    });
    found.sort_by_key(|f| std::cmp::Reverse((f.3.size, f.3.logical)));
    found.truncate(most);
    let item = |(below, name, folder, sum): (Vec<&str>, &str, bool, Sum)| {
        let below: Vec<&str> = above.iter().map(String::as_str).chain(below).collect();
        Item::new(&below, name, folder, &sum)
    };
    Results { items: found.into_iter().map(item).collect(), count, size: size as f64 / GB }
}

/// The largest files in a folder and everything below.
#[tauri::command]
pub async fn largest(app: AppHandle, disk: String, below: Vec<String>) -> Result<Results, String> {
    blocking(move || Source::of(&app, &disk)?.at(&below, |f| collect(f, &below, 1000, |_, folder, _| !folder))).await
}

#[derive(serde::Deserialize)]
pub struct Wish {
    text: String,
    /// The text is a regular expression.
    regex: bool,
    case: bool,
    /// all, files or folders.
    what: String,
    /// In MB; 0 is no limit.
    smallest: f64,
    largest: f64,
    /// A part of the name of the account.
    owner: String,
}

impl Wish {
    fn pattern(&self) -> Result<regex::Regex, String> {
        let text = self.text.trim();
        let pattern = if self.regex {
            text.to_string()
        } else if text.contains(['*', '?']) {
            format!("^{}$", regex::escape(text).replace(r"\*", ".*").replace(r"\?", "."))
        } else {
            regex::escape(text)
        };
        let builder = regex::RegexBuilder::new(&pattern).case_insensitive(!self.case).build();
        builder.map_err(|_| "This is no valid regular expression.".into())
    }
}

#[tauri::command]
pub async fn search(app: AppHandle, disk: String, below: Vec<String>, wish: Wish) -> Result<Results, String> {
    blocking(move || {
        let pattern = wish.pattern()?;
        let bytes = |mb: f64| (mb.max(0.0) * 1024.0 * 1024.0) as u64;
        let (smallest, largest) = (bytes(wish.smallest), if wish.largest > 0.0 { bytes(wish.largest) } else { u64::MAX });
        let fits = |name: &str, folder: bool, sum: &Sum| {
            let kind = match wish.what.as_str() {
                "files" => !folder,
                "folders" => folder,
                _ => true,
            };
            kind && (smallest..=largest).contains(&sum.logical) && pattern.is_match(name)
        };
        let source = Source::of(&app, &disk)?;
        let owner = wish.owner.trim().to_lowercase();
        let Source::Disk(root, ..) = &source else { return source.at(&below, |f| collect(f, &below, MOST, fits)) };
        if owner.is_empty() {
            return source.at(&below, |f| collect(f, &below, MOST, fits));
        }
        // Only the disk knows whose it is, so the rest comes first.
        let mut found = source.at(&below, |f| collect(f, &below, 20 * MOST, fits))?;
        let items = std::mem::take(&mut found.items);
        let theirs = |i: &Item| {
            let path = i.below.iter().chain([&i.name]).fold(root.clone(), |p, n| p.join(n));
            shell::owner(&path).is_some_and(|o| o.to_lowercase().contains(&owner))
        };
        found.items = crate::scan::pool(8)?.install(|| items.into_par_iter().filter(theirs).collect());
        found.count = found.items.len();
        found.size = found.items.iter().filter(|i| !i.folder).map(|i| i.size).sum();
        found.items.truncate(MOST);
        Ok(found)
    })
    .await
}

/// Files with the same content. Reads them, but only those that are as long as another one.
#[tauri::command]
pub async fn duplicates(app: AppHandle, disk: String, below: Vec<String>, smallest: f64) -> Result<Vec<twins::Group>, String> {
    blocking(move || {
        let source = Source::of(&app, &disk)?;
        let Source::Disk(root, ..) = &source else { return Err("Only for the disks of this computer.".into()) };
        let progress = begin(&app);
        let list = source.at(&below, |f| twins::candidates(f, &below, (smallest.max(0.0) * 1024.0 * 1024.0) as u64))?;
        let count: usize = list.iter().map(|l| l.1.len()).sum();
        let pool = crate::scan::pool(4)?;
        let mut groups = telling(&app, &progress, count, || pool.install(|| twins::find(root, list, &progress)))?;
        groups.truncate(MOST);
        Ok(groups)
    })
    .await
}

/// Starts long work, and ends what was going on.
fn begin(app: &AppHandle) -> Arc<Progress> {
    let progress = Arc::new(Progress::default());
    let before = std::mem::replace(&mut *lock(&app.state::<Explore>().work), progress.clone());
    before.cancel.store(true, Relaxed);
    progress
}

/// Tells the window how far the work is. `count`: how many files it will be, or 0.
fn telling<T>(app: &AppHandle, progress: &Progress, count: usize, work: impl FnOnce() -> T) -> T {
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Relaxed) {
                let _ = app.emit("worked", (progress.files.load(Relaxed), count, progress.bytes.load(Relaxed) as f64 / GB));
                std::thread::sleep(std::time::Duration::from_millis(300));
            }
        });
        let result = work();
        done.store(true, Relaxed);
        result
    })
}

#[tauri::command]
pub fn cancel_work(app: AppHandle) {
    lock(&app.state::<Explore>().work).cancel.store(true, Relaxed);
}

/// Every name of one file.
#[tauri::command]
pub async fn names(app: AppHandle, disk: String, below: Vec<String>) -> Result<Results, String> {
    blocking(move || {
        Source::of(&app, &disk)?.with(false, &Arc::default(), |tree| {
            let found = tree.names_of(&below);
            let size = found.iter().map(|f| f.2.size).sum::<u64>() as f64 / GB;
            let items: Vec<Item> = found.iter().map(|(above, name, sum)| Item::new(above, name, false, sum)).collect();
            Results { count: items.len(), items, size }
        })
    })
    .await
}

/// How much was last changed when: the files newer than the first limit, up to the second, and so on.
#[tauri::command]
pub async fn ages(app: AppHandle, disk: String, below: Vec<String>, days: Vec<f64>) -> Result<Vec<(f64, u64)>, String> {
    blocking(move || {
        let now = jiff::Timestamp::now().as_second() as f64;
        let mut found = vec![(0u64, 0u64); days.len() + 1];
        Source::of(&app, &disk)?.at(&below, |folder| {
            folder.each(&mut Vec::new(), &mut |_, _, folder, sum| {
                // What has no date counts as new.
                let age = if sum.changed > 0 { (now - f64::from(sum.changed)) / 86400.0 } else { 0.0 };
                if folder.is_none() {
                    let at = &mut found[days.iter().filter(|d| age >= **d).count()];
                    *at = (at.0 + sum.size, at.1 + 1);
                }
            });
        })?;
        Ok(found.into_iter().map(|(size, files)| (size as f64 / GB, files)).collect())
    })
    .await
}

#[derive(Serialize)]
pub struct Access {
    below: Vec<String>,
    folder: bool,
    #[serde(flatten)]
    right: rights::Right,
}

#[derive(Serialize)]
pub struct Accesses {
    rows: Vec<Access>,
    /// There were more than fit.
    more: bool,
    /// Of these the list could not be read.
    closed: usize,
}

/// Who may do what: everything about the folder itself, and of what is in it only where that is different.
#[tauri::command]
pub async fn permissions(app: AppHandle, disk: String, below: Vec<String>, files: bool) -> Result<Accesses, String> {
    const MOST: usize = 50_000;
    blocking(move || {
        let source = Source::of(&app, &disk)?;
        let Source::Disk(root, ..) = &source else { return Err("Only for the disks of this computer.".into()) };
        let progress = begin(&app);
        let mut list: Vec<(Vec<String>, bool)> = vec![(below.clone(), true)];
        source.at(&below, |tree| {
            tree.each(&mut Vec::new(), &mut |above, name, folder, _| {
                if files || folder.is_some() {
                    let path =
                        below.iter().map(String::as_str).chain(above.iter().copied()).chain([name]).map(Into::into).collect();
                    list.push((path, folder.is_some()));
                }
            });
        })?;
        let (count, closed) = (list.len(), std::sync::atomic::AtomicUsize::new(0));
        let look = |(path, folder): (Vec<String>, bool)| {
            if !progress.goes_on() {
                return Vec::new();
            }
            progress.files.fetch_add(1, Relaxed);
            let full = path.iter().fold(root.clone(), |p, n| p.join(n));
            let Ok(found) = rights::of(&full) else {
                closed.fetch_add(1, Relaxed);
                return Vec::new();
            };
            let top = path.len() == below.len();
            let own = found.into_iter().filter(|r| top || !r.inherited);
            own.map(|right| Access { below: path.clone(), folder, right }).collect()
        };
        let pool = crate::scan::pool(8)?;
        let mut rows: Vec<Access> =
            telling(&app, &progress, count, || pool.install(|| list.into_par_iter().flat_map_iter(look).collect()));
        if progress.cancel.load(Relaxed) {
            return Err("Cancelled.".into());
        }
        let more = rows.len() > MOST;
        rows.truncate(MOST);
        Ok(Accesses { rows, more, closed: closed.load(Relaxed) })
    })
    .await
}

#[derive(Serialize)]
pub struct Gone {
    /// Its place in the list.
    number: usize,
    path: Vec<String>,
    size: f64,
    changed: Option<u32>,
    /// low, medium or high.
    chance: &'static str,
}

/// The older states that Windows keeps of a disk: when they were made, and the room they take in GB.
#[tauri::command]
pub async fn shadows(app: AppHandle, disk: String) -> Result<(Vec<(String, i64)>, f64), String> {
    blocking(move || {
        #[cfg(windows)]
        {
            let found = crate::shadows::list(&find(&app, &disk)?.0)?;
            Ok((found.list.into_iter().map(|s| (s.id, s.made)).collect(), found.used as f64 / GB))
        }
        #[cfg(not(windows))]
        {
            let _ = (app, disk);
            Err(shell::NOT_HERE.into())
        }
    })
    .await
}

/// The window asked already. Gives how many went.
#[tauri::command]
pub async fn remove_shadows(app: AppHandle, disk: String, ids: Vec<String>) -> Result<usize, String> {
    blocking(move || {
        #[cfg(windows)]
        {
            let done = crate::shadows::remove(&find(&app, &disk)?.0, &ids);
            crate::check(&app);
            done
        }
        #[cfg(not(windows))]
        {
            let _ = (app, disk, ids);
            Err(shell::NOT_HERE.into())
        }
    })
    .await
}

#[tauri::command]
pub async fn make_shadow(app: AppHandle, disk: String) -> Result<(), String> {
    blocking(move || {
        #[cfg(windows)]
        return crate::shadows::make(&find(&app, &disk)?.0);
        #[cfg(not(windows))]
        {
            let _ = (app, disk);
            Err(shell::NOT_HERE.into())
        }
    })
    .await
}

/// Looks for deleted files on a disk. Gives how many there are.
#[tauri::command]
pub async fn find_lost(app: AppHandle, disk: String) -> Result<usize, String> {
    blocking(move || {
        #[cfg(windows)]
        {
            let (root, _) = find(&app, &disk)?;
            if !shell::elevated() {
                return Err("Only an administrator may look for deleted files.".into());
            }
            let progress = begin(&app);
            let mut raw = crate::ntfs::open(&root)?;
            let found = telling(&app, &progress, 0, || crate::lost::find(&mut raw, &progress))?;
            let count = found.len();
            *lock(&app.state::<Explore>().lost) = Some((disk, found));
            Ok(count)
        }
        #[cfg(not(windows))]
        {
            let _ = (app, disk);
            Err(shell::NOT_HERE.into())
        }
    })
    .await
}

/// The deleted files with this text in their path, the largest first.
#[tauri::command]
pub async fn lost(app: AppHandle, text: String) -> Result<(Vec<Gone>, usize), String> {
    blocking(move || {
        #[cfg(windows)]
        {
            use crate::lost::Chance;
            let text = text.trim().to_lowercase();
            let state = app.state::<Explore>();
            let all = lock(&state.lost);
            let Some((_, all)) = all.as_ref() else { return Ok((Vec::new(), 0)) };
            let fits = |f: &crate::lost::Lost| text.is_empty() || f.path.join("\\").to_lowercase().contains(&text);
            let found: Vec<usize> = (0..all.len()).into_par_iter().filter(|i| fits(&all[*i])).collect();
            let row = |number: &usize| {
                let f = &all[*number];
                let chance = match f.chance {
                    Chance::Low => "low",
                    Chance::Medium => "medium",
                    Chance::High => "high",
                };
                let changed = Some(f.changed).filter(|c| *c > 0);
                Gone { number: *number, path: f.path.clone(), size: f.size as f64 / GB, changed, chance }
            };
            Ok((found.iter().take(MOST).map(row).collect(), found.len()))
        }
        #[cfg(not(windows))]
        {
            let _ = (app, text);
            Ok((Vec::new(), 0))
        }
    })
    .await
}

/// Asks where deleted files should go. Gives the folder, and whether that is on the disk they were on.
#[tauri::command]
pub async fn save_lost_to(app: AppHandle, disk: String) -> Result<Option<(String, bool)>, String> {
    blocking(move || {
        let Some(folder) = app.dialog().file().blocking_pick_folder() else { return Ok(None) };
        let folder = folder.into_path().map_err(|e| e.to_string())?;
        let same = place_of(&app, &folder).is_some_and(|p| p.0 == disk);
        let name = folder.to_string_lossy().into_owned();
        *lock(&app.state::<Explore>().save_to) = Some(folder);
        Ok(Some((name, same)))
    })
    .await
}

/// Copies deleted files to the folder that was chosen.
#[tauri::command]
pub async fn save_lost(app: AppHandle, numbers: Vec<usize>) -> Result<Outcome, String> {
    blocking(move || {
        #[cfg(windows)]
        {
            let state = app.state::<Explore>();
            let folder = lock(&state.save_to).clone().ok_or(GONE)?;
            let progress = begin(&app);
            let all = lock(&state.lost);
            let Some((disk, all)) = all.as_ref() else { return Ok(Outcome::default()) };
            let mut raw = crate::ntfs::open(&find(&app, disk)?.0)?;
            let mut outcome = Outcome::default();
            telling(&app, &progress, numbers.len(), || {
                for file in numbers.iter().filter_map(|n| all.get(*n)) {
                    progress.files.fetch_add(1, Relaxed);
                    match file.save(&mut raw, &folder, &progress) {
                        Ok(()) => outcome.done += 1,
                        Err(e) => outcome.failed.push((file.path.last().cloned().unwrap_or_default(), e)),
                    }
                    if !progress.goes_on() {
                        break;
                    }
                }
            });
            Ok(outcome)
        }
        #[cfg(not(windows))]
        {
            let _ = (app, numbers);
            Err(shell::NOT_HERE.into())
        }
    })
    .await
}

/// Saves what a tab shows as a table. The first row has the names. False when no file was chosen.
#[tauri::command]
pub async fn save_table(app: AppHandle, name: String, rows: Vec<Vec<String>>) -> Result<bool, String> {
    blocking(move || {
        let Some((file, as_json)) = ask_file(&app, name)? else { return Ok(false) };
        std::fs::write(file, saved::table_text(&rows, as_json)).map_err(|e| format!("Not saved: {e}"))?;
        Ok(true)
    })
    .await
}

/// Where to save a list, and whether as JSON.
fn ask_file(app: &AppHandle, name: String) -> Result<Option<(PathBuf, bool)>, String> {
    let dialog = app.dialog().file().add_filter("CSV", &["csv"]).add_filter("JSON", &["json"]);
    let Some(file) = dialog.set_file_name(name).blocking_save_file() else { return Ok(None) };
    let file = file.into_path().map_err(|e| e.to_string())?;
    let as_json = file.extension().is_some_and(|e| e.eq_ignore_ascii_case("json"));
    Ok(Some((file, as_json)))
}

/// The small jobs on files and folders.
#[tauri::command]
pub async fn tidy(app: AppHandle, disk: String, items: Vec<Vec<String>>, what: String) -> Result<Outcome, String> {
    blocking(move || {
        let items = topmost(items);
        match what.as_str() {
            "unmark" => act(&app, &disk, &items, tidy::unmark),
            #[cfg(windows)]
            "compact" => act(&app, &disk, &items, crate::vhd::compact),
            "sparsify" => act(&app, &disk, &items, tidy::sparsify),
            // Each folder gets the date of the newest file in it, and so do the folders below.
            "date" => {
                let source = Source::of(&app, &disk)?;
                let mut outcome = Outcome::default();
                for item in &items {
                    let mut dates = vec![(item.clone(), source.at(item, |f| f.sum().changed)?)];
                    source.at(item, |folder| {
                        folder.each(&mut Vec::new(), &mut |above, name, folder, sum| {
                            if folder.is_some() {
                                let path = above.iter().copied().chain([name]).map(Into::into);
                                dates.push((item.iter().cloned().chain(path).collect(), sum.changed));
                            }
                        });
                    })?;
                    dates.retain(|d| d.1 > 0);
                    // The deepest first: that changes nothing above it any more.
                    dates.sort_by_key(|d| std::cmp::Reverse(d.0.len()));
                    let known: HashMap<PathBuf, u32> =
                        dates.iter().filter_map(|(p, d)| Some((path(&app, &disk, p).ok()?, *d))).collect();
                    let paths: Vec<Vec<String>> = dates.into_iter().map(|d| d.0).collect();
                    let done = act(&app, &disk, &paths, |p| tidy::date(p, *known.get(p).ok_or(GONE)?))?;
                    outcome.done += done.done;
                    outcome.failed.extend(done.failed);
                }
                Ok(outcome)
            }
            _ => Err("Not started.".into()),
        }
    })
    .await
}

/// The folder that the app was started with, such as from the menu of File Explorer.
#[tauri::command(async)]
pub fn asked(app: AppHandle) -> Option<(String, Vec<String>)> {
    let folder = lock(&app.state::<Explore>().asked).take()?;
    place_of(&app, &folder)
}

/// What happened on a disk after the event with this number.
#[tauri::command(async)]
pub fn events(app: AppHandle, disk: String, after: u64) -> Result<Vec<Event>, String> {
    match Source::of(&app, &disk)? {
        Source::Disk(_, _, index) if index.follows() => Ok(index.events(after)),
        _ => Err("Only for the disks inside this computer.".into()),
    }
}

#[derive(serde::Deserialize)]
pub struct Named {
    below: Vec<String>,
    folder: bool,
    /// Whether the file itself has an icon, such as a program.
    real: bool,
}

/// The icons and descriptions that the system has for these files.
#[tauri::command]
pub async fn looks(app: AppHandle, disk: String, items: Vec<Named>, large: bool) -> Result<Vec<Look>, String> {
    blocking(move || {
        // On a thread of its own: the pool keeps its threads, and what the icons need is set per thread.
        let look = |item: &Named| {
            let real = item.real.then(|| path(&app, &disk, &item.below).ok()).flatten();
            let name = item.below.last().map(String::as_str).unwrap_or("x");
            match &real {
                Some(path) => shell::look(path, item.folder, true, large),
                None => shell::look(Path::new(name), item.folder, false, large),
            }
        };
        std::thread::scope(|scope| {
            let work = scope.spawn(|| shell::with_com(|| items.iter().map(look).collect()));
            work.join().map_err(|_| "Not started.".into())
        })
    })
    .await
}

#[tauri::command]
pub async fn owners(app: AppHandle, disk: String, paths: Vec<Vec<String>>) -> Result<Vec<Option<String>>, String> {
    blocking(move || Ok(paths.iter().map(|p| path(&app, &disk, p).ok().and_then(|p| shell::owner(&p))).collect())).await
}

#[tauri::command(async)]
pub fn properties(app: AppHandle, disk: String, below: Vec<String>) -> Result<(), String> {
    let path = path(&app, &disk, &below)?;
    let (tell, told) = std::sync::mpsc::channel();
    app.run_on_main_thread(move || drop(tell.send(shell::properties(&path)))).map_err(|e| e.to_string())?;
    told.recv().map_err(|e| e.to_string())?
}

/// The menu that File Explorer has for these. Gives what was chosen; "delete" is left to the window.
#[tauri::command(async)]
pub fn explorer_menu(app: AppHandle, disk: String, items: Vec<Vec<String>>) -> Result<Option<String>, String> {
    #[cfg(windows)]
    {
        let paths = items.iter().map(|i| path(&app, &disk, i)).collect::<Result<Vec<_>, _>>()?;
        let guard = guard(&app)?;
        let stays = paths.iter().any(|p| guard.protects(p));
        let (tell, told) = std::sync::mpsc::channel();
        app.run_on_main_thread(move || drop(tell.send(crate::explorer_menu::show(&paths, stays)))).map_err(|e| e.to_string())?;
        told.recv().map_err(|e| e.to_string())?
    }
    #[cfg(not(windows))]
    {
        let _ = (app, disk, items);
        Err(shell::NOT_HERE.into())
    }
}

#[tauri::command(async)]
pub fn prompt(app: AppHandle, disk: String, below: Vec<String>, power: bool) -> Result<(), String> {
    let path = path(&app, &disk, &below)?;
    let folder = if path.is_dir() { path } else { path.parent().ok_or(GONE)?.into() };
    shell::prompt(&folder, power)
}

/// Runs a command that the user made in the settings.
#[tauri::command(async)]
pub fn run_command(app: AppHandle, disk: String, below: Vec<String>, number: usize) -> Result<(), String> {
    let path = path(&app, &disk, &below)?;
    let commands = app.state::<crate::App>().state().settings.commands.clone();
    shell::run(&commands.get(number).ok_or("There is no command.")?.line, &path)
}

#[derive(Default, Serialize)]
pub struct Outcome {
    done: usize,
    /// The name, and why not.
    failed: Vec<(String, String)>,
}

/// The path of something that may be changed or deleted; says why not otherwise.
pub fn allowed(root: &Path, item: &[String], guard: &Guard) -> Result<PathBuf, String> {
    // Without a name it would be the disk itself.
    if item.is_empty() {
        return Err("protected".into());
    }
    let path = local::inside(root, item).ok_or("This file is gone.")?;
    if guard.protects(&path) {
        return Err("protected".into());
    }
    Ok(path)
}

/// Which of these have to stay, by their place in the list.
#[tauri::command(async)]
pub fn protected(app: AppHandle, disk: String, items: Vec<Vec<String>>) -> Result<Vec<usize>, String> {
    let Source::Disk(root, ..) = Source::of(&app, &disk)? else { return Ok(Vec::new()) };
    let guard = guard(&app)?;
    let stays = |item: &[String]| allowed(&root, item, &guard).is_err_and(|e| e == "protected");
    Ok(items.iter().enumerate().filter(|(_, item)| stays(item)).map(|(i, _)| i).collect())
}

/// Does something with each of these, apart from what the system needs, and looks at them again.
fn act(
    app: &AppHandle,
    place: &str,
    items: &[Vec<String>],
    work: impl Fn(&Path) -> Result<(), String>,
) -> Result<Outcome, String> {
    let Source::Disk(root, _, index) = Source::of(app, place)? else {
        return Err("Only for the disks of this computer.".into());
    };
    let guard = guard(app)?;
    let mut outcome = Outcome::default();
    for item in items {
        match allowed(&root, item, &guard).and_then(|path| work(&path)) {
            Ok(()) => outcome.done += 1,
            Err(e) => outcome.failed.push((item.last().cloned().unwrap_or_default(), e)),
        }
    }
    changed(&root, &index, items)?;
    crate::check(app);
    Ok(outcome)
}

/// Of a folder and something in it only the folder: with that the other one is gone too.
fn topmost(mut items: Vec<Vec<String>>) -> Vec<Vec<String>> {
    items.sort();
    let mut kept: Vec<Vec<String>> = Vec::new();
    for item in items {
        if !kept.last().is_some_and(|k| item.starts_with(k)) {
            kept.push(item);
        }
    }
    kept
}

/// To the recycle bin, or for good. The window asked already.
#[tauri::command]
pub async fn remove(app: AppHandle, disk: String, items: Vec<Vec<String>>, forever: bool) -> Result<Outcome, String> {
    blocking(move || {
        let items = topmost(items);
        if let Some(account) = account(&app, &disk)? {
            let (files, source) = (cloud_files(&app, &account.remote)?, Source::of(&app, &disk)?);
            let mut outcome = Outcome::default();
            for item in &items {
                match files.delete(&format!("/{}", item.join("/"))) {
                    Ok(()) => outcome.done += 1,
                    Err(e) => outcome.failed.push((item.last().cloned().unwrap_or_default(), e)),
                }
            }
            if let Source::Synced(root, folder, index) = source {
                // Dropbox deletes it here too, a moment later.
                let items: Vec<_> = items.iter().map(|item| [folder.as_slice(), item].concat()).collect();
                let failed = outcome.failed.len();
                let start = Instant::now();
                let left = || items.iter().filter(|item| local::inside(&root, item).is_some()).count();
                while left() > failed && start.elapsed() < Duration::from_secs(10) {
                    std::thread::sleep(Duration::from_millis(200));
                }
                changed(&root, &index, &items)?;
            }
            crate::check_clouds(&app, None);
            return Ok(outcome);
        }
        act(&app, &disk, &items, |path| if forever { trash::delete(path) } else { trash::trash(path) })
    })
    .await
}

/// Asks for a folder and moves these to it. None when no folder was chosen.
#[tauri::command]
pub async fn move_items(app: AppHandle, disk: String, items: Vec<Vec<String>>) -> Result<Option<Outcome>, String> {
    blocking(move || {
        let Some(folder) = app.dialog().file().blocking_pick_folder() else { return Ok(None) };
        let folder = folder.into_path().map_err(|e| e.to_string())?;
        let outcome = act(&app, &disk, &topmost(items), |path| trash::move_to(path, &folder))?;
        // The other disk, or the other folder, has something new.
        if let Some((place, below)) = place_of(&app, &folder) {
            if let (Ok(Source::Disk(root, _, index)), true) = (Source::of(&app, &place), !below.is_empty()) {
                changed(&root, &index, &[below])?;
            }
        }
        Ok(Some(outcome))
    })
    .await
}

#[tauri::command]
pub async fn compress(app: AppHandle, disk: String, items: Vec<Vec<String>>, how: String) -> Result<Outcome, String> {
    blocking(move || act(&app, &disk, &topmost(items), |path| shell::compress(path, &how))).await
}

/// Replaces `items` by second names of `keep`, after checking that the content is the same.
#[tauri::command]
pub async fn link(app: AppHandle, disk: String, keep: Vec<String>, items: Vec<Vec<String>>) -> Result<Outcome, String> {
    blocking(move || {
        let keep = path(&app, &disk, &keep)?;
        act(&app, &disk, &items, |path| twins::link(&keep, path))
    })
    .await
}

/// How many items are in the recycle bin of a disk, and their size in GB.
#[tauri::command]
pub async fn recycle_bin(app: AppHandle, disk: String) -> Result<Option<(u64, f64)>, String> {
    blocking(move || Ok(shell::bin(&find(&app, &disk)?.0).map(|(count, size)| (count, size as f64 / GB)))).await
}

#[tauri::command]
pub async fn empty_recycle_bin(app: AppHandle, disk: String) -> Result<(), String> {
    blocking(move || {
        shell::empty_bin(&find(&app, &disk)?.0)?;
        crate::check(&app);
        Ok(())
    })
    .await
}

#[tauri::command(async)]
pub fn tool(name: String, disk: String) -> Result<(), String> {
    shell::tool(&name, &disk)
}

#[tauri::command(async)]
pub fn is_elevated() -> bool {
    shell::elevated()
}

#[tauri::command(async)]
pub fn elevate(app: AppHandle) -> Result<(), String> {
    shell::elevate()?;
    app.exit(0);
    Ok(())
}

/// Whether something disappears from other devices too when one of these goes.
#[tauri::command(async)]
pub fn synced(app: AppHandle, disk: String, items: Vec<Vec<String>>) -> bool {
    items.iter().filter_map(|i| path(&app, &disk, i).ok()).any(|p| crate::scan::synced(&p))
}

/// The disk that a folder is on, and the names from there.
fn place_of(app: &AppHandle, folder: &Path) -> Option<(String, Vec<String>)> {
    let disks = crate::all_disks(app).into_iter().filter_map(|d| {
        let root = find(app, &d.id).ok()?.0;
        folder.strip_prefix(&root).ok().map(|rest| (root.as_os_str().len(), d.id, rest.to_path_buf()))
    });
    let (_, id, rest) = disks.max_by_key(|d| d.0)?;
    Some((id, rest.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect()))
}

/// Asks for a folder to look at.
#[tauri::command]
pub async fn pick_folder(app: AppHandle) -> Result<Option<(String, Vec<String>)>, String> {
    blocking(move || {
        let Some(folder) = app.dialog().file().blocking_pick_folder() else { return Ok(None) };
        let folder = folder.into_path().map_err(|e| e.to_string())?;
        place_of(&app, &folder).map(Some).ok_or_else(|| "This disk is not there any more.".into())
    })
    .await
}

/// Saves everything in a folder as a table. False when no file was chosen.
#[tauri::command]
pub async fn save_list(app: AppHandle, disk: String, below: Vec<String>, name: String) -> Result<bool, String> {
    blocking(move || {
        let source = Source::of(&app, &disk)?;
        let Some((file, as_json)) = ask_file(&app, name)? else { return Ok(false) };
        let (start, separator) = match &source {
            Source::Disk(root, ..) => (root.to_string_lossy().into_owned(), std::path::MAIN_SEPARATOR),
            _ => (String::new(), '/'),
        };
        let start = below.iter().fold(start.trim_end_matches(separator).to_string(), |path, n| format!("{path}{separator}{n}"));
        let text = source.at(&below, |folder| saved::write(folder, &start, separator, as_json))?;
        std::fs::write(file, text).map_err(|e| format!("Not saved: {e}"))?;
        Ok(true)
    })
    .await
}

/// Opens a list that was saved: its key, and the path of the folder. None when no file was chosen.
#[tauri::command]
pub async fn load_list(app: AppHandle) -> Result<Option<(String, String)>, String> {
    blocking(move || {
        let Some(file) = app.dialog().file().add_filter("CSV, JSON", &["csv", "json"]).blocking_pick_file() else {
            return Ok(None);
        };
        let text = std::fs::read_to_string(file.into_path().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let (start, folder) = saved::read(&text)?;
        let explore = app.state::<Explore>();
        // One at a time: such a list can be as large as a whole disk.
        let mut all = lock(&explore.saved);
        all.clear();
        lock(&explore.types).remove("saved");
        all.insert("saved".into(), Arc::new(folder));
        Ok(Some(("saved".into(), start)))
    })
    .await
}

/// For a place that is not a disk any more, or an account that was disconnected.
pub fn forget(app: &AppHandle, place: &str) {
    lock(&app.state::<Explore>().types).remove(place);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&[&str]]) -> Vec<Vec<String>> {
        list.iter().map(|l| l.iter().map(|n| n.to_string()).collect()).collect()
    }

    #[test]
    fn leaves_out_what_goes_along() {
        let items = names(&[&["a", "b"], &["ab"], &["a"], &["c", "d"], &["a", "b", "c"]]);
        assert_eq!(topmost(items), names(&[&["a"], &["ab"], &["c", "d"]]));
    }

    #[test]
    fn searches() {
        let mut tree = Folder::default();
        for (folders, name, size) in [(&["Films"][..], "Trip.MP4", 50), (&["Films"], "trip.txt", 5), (&[], "a+b", 1)] {
            tree.add(folders, name, &Sum { size, logical: size, ..Sum::default() });
        }
        tree.add_up_all();
        let look = |text: &str, regex, case| {
            let wish =
                Wish { text: text.into(), regex, case, what: "all".into(), smallest: 0.0, largest: 0.0, owner: String::new() };
            let pattern = wish.pattern()?;
            let found = collect(&tree, &["top".into()], 10, |name, _, _| pattern.is_match(name));
            Ok::<_, String>(found.items.into_iter().map(|i| (i.below.join("/"), i.name)).collect::<Vec<_>>())
        };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(look("trip", false, false).unwrap(), [pair("top/Films", "Trip.MP4"), pair("top/Films", "trip.txt")]);
        assert_eq!(look("trip", false, true).unwrap().len(), 1);
        assert_eq!(look("*.mp4", false, false).unwrap().len(), 1);
        assert_eq!(look("+", false, false).unwrap(), [pair("top", "a+b")]);
        assert_eq!(look("^(films|a.b)$", true, false).unwrap().len(), 2);
        assert!(look("(", true, false).is_err());
    }

    /// Only asks; nothing is deleted.
    #[test]
    fn refuses_what_the_system_needs() {
        let home = std::env::temp_dir().join(format!("disk-space-monitor-home-{}", std::process::id()));
        std::fs::create_dir_all(home.join("Documents/old")).unwrap();
        let guard = Guard::new(&home, &home.join("own"));
        let ask = |item: &[&str]| allowed(&home, &names(&[item])[0], &guard);
        assert_eq!(ask(&["Documents", "old"]), Ok(home.join("Documents").join("old")));
        for wrong in [&[][..], &["Documents"]] {
            assert_eq!(ask(wrong), Err("protected".into()));
        }
        for gone in [&["gone"][..], &[".."], &["Documents", ".."], &["Documents/old"]] {
            assert_eq!(ask(gone), Err("This file is gone.".into()));
        }
        if cfg!(windows) {
            let root = Path::new("C:\\");
            for wrong in [&["Windows"][..], &["Windows", "System32"], &["Users"], &["Program Files"]] {
                assert_eq!(allowed(root, &names(&[wrong])[0], &guard), Err("protected".into()), "{wrong:?}");
            }
        }
        std::fs::remove_dir_all(home).unwrap();
    }
}
