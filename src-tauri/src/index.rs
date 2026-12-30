//! Keeps the sizes of a disk in memory and follows changes, so that only the first reading is a full one.
use crate::filter::Filter;
use crate::scan::{self, Changes, Entry, Folder, Listing, Progress};
use serde::Serialize;
use std::collections::VecDeque;
#[cfg(any(windows, target_os = "macos"))]
use std::path::Path;
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::{Duration, Instant};

/// Linux limits how many folders a program may follow, too few for a whole disk.
pub const FOLLOWS: bool = cfg!(any(windows, target_os = "macos"));
/// Above this, reading everything is as quick.
#[cfg(any(windows, target_os = "macos"))]
const MOST: usize = 50_000;
/// Now and then a full reading, in case the system ever kept a change to itself.
const OLDEST: Duration = Duration::from_secs(24 * 60 * 60);
/// How many changes the window can look back.
#[cfg(any(windows, target_os = "macos"))]
const SEEN: usize = 1000;

/// Something that happened on the disk.
#[derive(Clone, Debug, Serialize)]
pub struct Event {
    /// Counts up, so that the window can ask for what is new.
    pub number: u64,
    /// In milliseconds since 1970.
    pub time: i64,
    /// made, changed, renamed or deleted.
    pub what: &'static str,
    pub path: PathBuf,
}

/// The last things that happened.
#[derive(Default)]
struct Log {
    events: VecDeque<Event>,
    #[cfg(any(windows, target_os = "macos"))]
    count: u64,
}

#[cfg(any(windows, target_os = "macos"))]
impl Log {
    fn add(&mut self, what: &'static str, path: &Path) {
        // One write gives several signals.
        if self.events.back().is_some_and(|e| e.what == what && e.path == path) {
            return;
        }
        if self.events.len() == SEEN {
            self.events.pop_front();
        }
        self.count += 1;
        let time = chrono::Local::now().timestamp_millis();
        self.events.push_back(Event { number: self.count, time, what, path: path.into() });
    }
}

#[derive(Default)]
struct Pending {
    changes: Changes,
    /// Changes were lost: read everything again.
    all: bool,
}

/// After this long without a question, a tree is packed: together, millions of files take much memory.
pub const REST: Duration = Duration::from_secs(5 * 60);

enum Content {
    Open(Folder),
    Packed(Vec<Vec<u8>>),
}

struct Tree {
    content: Content,
    read: Instant,
    used: Instant,
}

impl Tree {
    fn new(folder: Folder) -> Self {
        Self { content: Content::Open(folder), read: Instant::now(), used: Instant::now() }
    }

    /// Unpacks it first when needed, which is much quicker than reading the disk.
    fn folder(&mut self) -> Result<&mut Folder, String> {
        self.used = Instant::now();
        if let Content::Packed(packed) = &self.content {
            self.content = Content::Open(Folder::unpack(packed).map_err(|e| e.to_string())?);
        }
        match &mut self.content {
            Content::Open(folder) => Ok(folder),
            Content::Packed(_) => Err("This folder is gone.".into()),
        }
    }

    fn pack(&mut self) {
        if let Content::Open(folder) = &self.content {
            match folder.pack() {
                Ok(packed) => self.content = Content::Packed(packed),
                Err(e) => eprintln!("list of files not packed: {e}"),
            }
        }
    }
}

pub struct Index {
    root: PathBuf,
    filter: Filter,
    /// Stays available while the disk is read in full.
    tree: Mutex<Option<Tree>>,
    /// Held during a reading, so that there is one at a time.
    reading: Mutex<()>,
    pending: Arc<Mutex<Pending>>,
    log: Arc<Mutex<Log>>,
    progress: Mutex<Arc<Progress>>,
    /// None when following does not work here. Stops following when dropped.
    #[cfg(any(windows, target_os = "macos"))]
    watcher: Option<notify::RecommendedWatcher>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(any(windows, target_os = "macos"))]
fn follow(root: &Path, pending: Arc<Mutex<Pending>>, log: Arc<Mutex<Log>>) -> notify::Result<notify::RecommendedWatcher> {
    use notify::event::{Event, EventKind, ModifyKind};
    use notify::Watcher;
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
        if let Ok(event) = &event {
            let what = match event.kind {
                EventKind::Create(_) => "made",
                EventKind::Remove(_) => "deleted",
                EventKind::Modify(ModifyKind::Name(_)) => "renamed",
                EventKind::Modify(_) => "changed",
                _ => "",
            };
            let mut log = lock(&log);
            event.paths.iter().filter(|_| !what.is_empty()).for_each(|p| log.add(what, p));
        }
        let mut pending = lock(&pending);
        let Ok(event) = event else {
            pending.all = true;
            return;
        };
        if event.need_rescan() {
            pending.all = true;
        }
        if pending.all || matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        let replaced = !matches!(event.kind, EventKind::Modify(ModifyKind::Data(_) | ModifyKind::Metadata(_) | ModifyKind::Any));
        for path in event.paths {
            if let Some(parent) = path.parent() {
                if !pending.changes.folders.contains(parent) {
                    pending.changes.folders.insert(parent.into());
                }
            }
            if replaced {
                pending.changes.replaced.insert(path);
            }
        }
        if pending.changes.folders.len() + pending.changes.replaced.len() > MOST {
            *pending = Pending { all: true, ..Pending::default() };
        }
    })?;
    watcher.watch(root, notify::RecursiveMode::Recursive)?;
    Ok(watcher)
}

impl Index {
    /// `follow` keeps the disk in use, so not for one that somebody wants to take out.
    pub fn new(root: PathBuf, follow_changes: bool, filter: Filter) -> Self {
        #[cfg(not(any(windows, target_os = "macos")))]
        let _ = follow_changes;
        let pending = Arc::new(Mutex::new(Pending::default()));
        let log = Arc::new(Mutex::new(Log::default()));
        Self {
            #[cfg(any(windows, target_os = "macos"))]
            watcher: follow_changes
                .then(|| follow(&root, pending.clone(), log.clone()).map_err(|e| eprintln!("changes not followed: {e}")).ok())
                .flatten(),
            root,
            filter,
            tree: Mutex::new(None),
            reading: Mutex::new(()),
            pending,
            log,
            progress: Mutex::default(),
        }
    }

    /// What happened after the event with this number.
    pub fn events(&self, after: u64) -> Vec<Event> {
        lock(&self.log).events.iter().filter(|e| e.number > after).cloned().collect()
    }

    pub fn follows(&self) -> bool {
        #[cfg(any(windows, target_os = "macos"))]
        return self.watcher.is_some();
        #[cfg(not(any(windows, target_os = "macos")))]
        false
    }

    /// Of the reading that is going on, also when it was started ahead of time.
    pub fn progress(&self) -> Arc<Progress> {
        lock(&self.progress).clone()
    }

    /// Waits for a reading that is going on, unless cancelled.
    fn start(&self, progress: &Progress) -> Result<MutexGuard<'_, ()>, String> {
        loop {
            match self.reading.try_lock() {
                Ok(guard) => return Ok(guard),
                Err(TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
                Err(TryLockError::WouldBlock) if progress.cancel.load(Relaxed) => return Err("Cancelled.".into()),
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
            }
        }
    }

    /// Brings the tree up to date. `ready`: a tree that came while waiting is good enough.
    fn refresh(&self, ready: bool, progress: &Arc<Progress>) -> Result<(), String> {
        let _reading = self.start(progress)?;
        if ready && lock(&self.tree).is_some() {
            return Ok(());
        }
        *lock(&self.progress) = progress.clone();
        let threads = std::thread::available_parallelism().map_or(2, |n| (n.get() * 3 / 4).max(1));
        let pool = scan::pool(threads)?;
        // Take the changes before reading: what changes meanwhile counts for the next time.
        let pending = std::mem::take(&mut *lock(&self.pending));
        if self.follows() && !pending.all {
            let mut tree = lock(&self.tree);
            if let Some(tree) = tree.as_mut().filter(|t| t.read.elapsed() < OLDEST) {
                let folder = tree.folder()?;
                pool.install(|| folder.update(&self.root, &pending.changes, &self.filter, progress));
                return self.finish(progress);
            }
        }
        let folder = pool.install(|| self.read(progress))?;
        self.finish(progress)?;
        *lock(&self.tree) = Some(Tree::new(folder));
        Ok(())
    }

    fn read(&self, progress: &Progress) -> Result<Folder, String> {
        #[cfg(windows)]
        if let Some(linux) = crate::wsl::name(&self.root) {
            return crate::wsl::read(&linux, &self.root, &self.filter, progress);
        }
        // An administrator may read the table of the disk itself, which is much faster.
        #[cfg(windows)]
        if crate::shell::elevated() {
            match crate::ntfs::read_disk(&self.root, &self.filter, progress) {
                Ok(folder) => return Ok(folder),
                Err(e) => eprintln!("read folder by folder: {e}"),
            }
            progress.files.store(0, Relaxed);
            progress.bytes.store(0, Relaxed);
        }
        Ok(scan::read_disk(&self.root, &self.filter, progress))
    }

    /// A cancelled reading is not complete; then the next one reads everything.
    fn finish(&self, progress: &Progress) -> Result<(), String> {
        if progress.cancel.load(Relaxed) {
            lock(&self.pending).all = true;
            return Err("Cancelled.".into());
        }
        Ok(())
    }

    /// After the app itself changed something, or to look at one folder again.
    pub fn reread(&self, changes: &Changes) -> Result<(), String> {
        let progress = Arc::default();
        let _reading = self.start(&progress)?;
        let pool = scan::pool(2)?;
        if let Some(tree) = lock(&self.tree).as_mut() {
            let folder = tree.folder()?;
            pool.install(|| folder.update(&self.root, changes, &self.filter, &progress));
        }
        Ok(())
    }

    /// Something from the tree as last read; None when that would mean waiting for a first reading.
    pub fn ready<T>(&self, work: impl FnOnce(&Folder) -> T) -> Option<T> {
        lock(&self.tree).as_mut()?.folder().ok().map(|folder| work(folder))
    }

    /// Packs the tree when nobody asked for it lately.
    pub fn rest(&self) {
        // Never waits: a tree that is in use now does not have to be packed.
        if let Some(tree) = self.tree.try_lock().ok().as_mut().and_then(|t| t.as_mut()) {
            if tree.used.elapsed() >= REST {
                tree.pack();
            }
        }
    }

    pub fn prepare(&self) {
        if self.follows() {
            if let Err(e) = self.refresh(true, &Arc::default()) {
                eprintln!("disk not read ahead: {e}");
            }
        }
    }

    /// The largest files and folders as they are now.
    pub fn largest(&self, progress: &Arc<Progress>) -> Result<Vec<Entry>, String> {
        self.with(true, progress, |tree| tree.largest(&self.root, scan::SMALLEST))
    }

    /// The largest files and folders as last read.
    pub fn known(&self, progress: &Arc<Progress>) -> Result<Vec<Entry>, String> {
        self.with(false, progress, |tree| tree.largest(&self.root, scan::SMALLEST))
    }

    /// With everything as last read; `fresh` brings it up to date first.
    pub fn with<T>(&self, fresh: bool, progress: &Arc<Progress>, work: impl FnOnce(&Folder) -> T) -> Result<T, String> {
        if fresh || lock(&self.tree).is_none() {
            self.refresh(!fresh, progress)?;
        }
        lock(&self.tree).as_mut().ok_or("This folder is gone.")?.folder().map(|folder| work(folder))
    }

    /// One folder.
    pub fn browse(&self, below: &[String], fresh: bool, progress: &Arc<Progress>) -> Result<Listing, String> {
        self.with(fresh, progress, |tree| tree.browse(below))?.ok_or_else(|| "This folder is gone.".into())
    }
}

#[cfg(all(test, any(windows, target_os = "macos")))]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn follows_changes() {
        let dir = std::env::temp_dir().join(format!("disk-space-monitor-index-{}", std::process::id()));
        fs::create_dir_all(dir.join("old")).unwrap();
        let dir = if cfg!(windows) { dir } else { dir.canonicalize().unwrap() };
        for i in 0..50 {
            fs::write(dir.join(format!("old/{i}")), "x").unwrap();
        }
        let index = Index::new(dir.clone(), true, Filter::default());
        let read = || {
            let progress = Arc::default();
            let found = index.largest(&progress).unwrap();
            (found, progress.files.load(Relaxed))
        };
        assert_eq!(read().1, 50);
        // When changes were lost, the old answer is there at once and a fresh one reads everything.
        lock(&index.pending).all = true;
        let progress = Arc::default();
        assert_eq!(index.browse(&[], false, &progress).unwrap().items.len(), 1);
        assert_eq!(progress.files.load(Relaxed), 0);
        index.browse(&[], true, &progress).unwrap();
        assert_eq!(progress.files.load(Relaxed), 50);

        // Changes also reach a tree that was packed meanwhile.
        lock(&index.tree).as_mut().unwrap().pack();
        assert!(matches!(lock(&index.tree).as_ref().unwrap().content, Content::Packed(_)));
        assert_eq!(index.browse(&["old".into()], false, &progress).unwrap().items.len(), 50);
        lock(&index.tree).as_mut().unwrap().pack();
        fs::create_dir_all(dir.join("new/deep")).unwrap();
        fs::write(dir.join("new/deep/big"), vec![1u8; 101 << 20]).unwrap();
        std::thread::sleep(Duration::from_secs(2));
        let events = index.events(0);
        assert!(events.iter().any(|e| e.what == "made" && e.path == dir.join("new")));
        assert!(index.events(events.last().unwrap().number).is_empty());
        let (found, files) = read();
        assert_eq!(found[0].path, dir.join("new").join("deep").join("big"));
        assert!(files < 50, "read {files} files again");

        fs::rename(dir.join("new"), dir.join("moved")).unwrap();
        std::thread::sleep(Duration::from_secs(2));
        assert_eq!(read().0[0].path, dir.join("moved").join("deep").join("big"));
        fs::remove_dir_all(dir.join("moved")).unwrap();
        std::thread::sleep(Duration::from_secs(2));
        assert!(read().0.is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}
