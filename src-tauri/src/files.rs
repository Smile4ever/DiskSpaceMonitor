//! The list of files in a cloud account. Dropbox tells what changed since the last time; for the
//! other services rclone lists everything again. Only names, sizes and dates; nothing is downloaded.
use crate::cloud::{self, Account, Rclone};
use crate::scan::{Folder, Progress, Sum};
use chrono::DateTime;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{mpsc, Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// For services that cannot tell what changed: how old a list may get before it is read ahead again.
const OLDEST: Duration = Duration::from_secs(6 * 60 * 60);

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Item {
    name: String,
    /// None for a folder.
    size: Option<u64>,
    changed: Option<i64>,
    #[serde(default)]
    shared: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Files {
    /// Where Dropbox continues.
    cursor: Option<String>,
    /// By path; for Dropbox in small letters, as it ignores the difference.
    items: BTreeMap<String, Item>,
}

fn seconds(text: Option<&str>) -> Option<i64> {
    DateTime::parse_from_rfc3339(text?).ok().map(|t| t.timestamp())
}

fn below<'a>(items: &'a BTreeMap<String, Item>, path: &str) -> impl Iterator<Item = (&'a String, &'a Item)> {
    let (path, inside) = (path.to_string(), format!("{path}/"));
    items
        .range(path.clone()..)
        .take_while(move |(k, _)| k.starts_with(&path))
        .filter(move |(k, _)| k.len() + 1 == inside.len() || k.starts_with(&inside))
}

impl Files {
    fn forget(&mut self, path: &str) {
        let gone: Vec<String> = below(&self.items, path).map(|(k, _)| k.clone()).collect();
        for key in gone {
            self.items.remove(&key);
        }
    }

    /// One page of Dropbox.
    fn apply(&mut self, page: &Value, progress: &Progress) {
        for entry in page["entries"].as_array().into_iter().flatten() {
            let Some(path) = entry["path_lower"].as_str() else { continue };
            let kind = entry[".tag"].as_str().unwrap_or_default();
            if kind == "deleted" {
                self.forget(path);
                continue;
            }
            let size = entry["size"].as_u64().filter(|_| kind == "file");
            // A file can take the place of a folder.
            if size.is_some() {
                self.forget(path);
                progress.files.fetch_add(1, Relaxed);
                progress.bytes.fetch_add(size.unwrap_or(0), Relaxed);
            }
            let item = Item {
                name: entry["name"].as_str().unwrap_or(path).into(),
                size,
                changed: seconds(entry["server_modified"].as_str()),
                shared: entry.get("sharing_info").is_some(),
            };
            self.items.insert(path.into(), item);
        }
        self.cursor = page["cursor"].as_str().map(Into::into);
    }

    fn read_dropbox(&mut self, account: &Account, progress: &Progress) -> Result<(), String> {
        loop {
            if progress.cancel.load(Relaxed) {
                return Err("Cancelled.".into());
            }
            let answer = match &self.cursor {
                Some(cursor) => cloud::dropbox(account, "files/list_folder/continue", &json!({ "cursor": cursor })),
                None => cloud::dropbox(account, "files/list_folder", &json!({ "path": "", "recursive": true, "limit": 2000 })),
            };
            let page = match answer {
                // Dropbox does not remember this list any more.
                Err(e) if e.contains("reset") && self.cursor.is_some() => {
                    *self = Self::default();
                    continue;
                }
                page => page?,
            };
            self.apply(&page, progress);
            if page["has_more"] != true {
                return Ok(());
            }
        }
    }

    fn from_rclone(text: &str) -> Result<Self, String> {
        #[derive(Deserialize)]
        #[serde(rename_all = "PascalCase")]
        struct Row {
            path: String,
            name: String,
            size: i64,
            mod_time: Option<String>,
        }
        // Line by line, because the end is missing when a folder was left out.
        let rows = text.lines().map(|l| l.trim().trim_end_matches(',')).filter(|l| l.starts_with('{'));
        let rows: Result<Vec<Row>, _> = rows.map(serde_json::from_str).collect();
        let rows = rows.map_err(|_| "rclone gave no usable list.")?;
        if !text.trim_start().starts_with('[') {
            return Err("rclone gave no usable list.".into());
        }
        let item = |r: Row| {
            // Documents of Google itself have no size: -1.
            let size = Some(r.size.max(0) as u64);
            (format!("/{}", r.path), Item { name: r.name, size, changed: seconds(r.mod_time.as_deref()), shared: false })
        };
        Ok(Self { cursor: None, items: rows.into_iter().map(item).collect() })
    }

    pub fn tree(&self) -> Folder {
        let mut tree = Folder::default();
        for (path, item) in &self.items {
            let Some(size) = item.size else { continue };
            // The name as the user knows it, for every folder on the way.
            let ends = path.char_indices().skip(1).filter(|(_, c)| *c == '/').map(|(i, _)| i);
            let mut names: Vec<&str> = Vec::new();
            let mut start = 1;
            for end in ends {
                names.push(self.items.get(&path[..end]).map_or(&path[start..end], |i| &i.name));
                start = end + 1;
            }
            let changed = item.changed.and_then(|t| u32::try_from(t).ok()).unwrap_or(0);
            tree.add(&names, &item.name, &Sum { size, logical: size, changed, ..Sum::default() });
        }
        tree.add_up_all();
        tree
    }

    fn within(&self, path: &str) -> impl Iterator<Item = &Item> {
        let start = path.trim_end_matches('/').to_lowercase();
        // Only Dropbox writes its paths in small letters.
        let start = if self.cursor.is_some() { start } else { path.trim_end_matches('/').to_string() };
        let inside =
            move |key: &str| key.strip_prefix(&start).and_then(|r| r.strip_prefix('/')).is_some_and(|r| !r.contains('/'));
        self.items.iter().filter(move |(k, _)| inside(k)).map(|(_, i)| i)
    }

    /// The files directly in a folder: name, size and month.
    pub fn direct(&self, path: &str) -> Vec<(String, u64, Option<String>)> {
        let month = |t: i64| DateTime::from_timestamp(t, 0).map(|t| t.format("%Y-%m").to_string());
        self.within(path).filter_map(|i| Some((i.name.clone(), i.size?, i.changed.and_then(month)))).collect()
    }

    /// The names at the top of the account, in small letters.
    pub fn top(&self) -> HashSet<String> {
        self.items.keys().filter_map(|k| k.trim_start_matches('/').split('/').next()).map(str::to_lowercase).collect()
    }

    /// Whether other people lose something too when this goes.
    pub fn shared(&self, path: &str) -> bool {
        self.cursor.is_some() && below(&self.items, &path.to_lowercase()).any(|(_, i)| i.shared)
    }
}

/// Enough to recognise the folder that the account is synced with.
#[derive(Clone)]
pub struct Known {
    /// The names at the top.
    pub top: Arc<HashSet<String>>,
    pub sum: Sum,
}

pub struct CloudFiles {
    remote: String,
    folder: PathBuf,
    /// Empty while nobody looks: then the list is only in the file. See `now`.
    now: Mutex<Option<(Files, Folder)>>,
    used: Mutex<Instant>,
    /// The file has the same list.
    saved: AtomicBool,
    /// What there is, also while the list itself is not in memory.
    known: Mutex<Option<Known>>,
    /// Held during a reading, so that there is one at a time.
    reading: Mutex<()>,
    /// Of the reading that is going on, also when it was started ahead of time.
    progress: Mutex<Arc<Progress>>,
    /// Since this start of the app.
    read: Mutex<Option<Instant>>,
    /// The account was disconnected: a reading that is still going on must not leave a list behind.
    gone: Mutex<bool>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn store(folder: &Path, remote: &str) -> PathBuf {
    folder.join(format!("files-{remote}.json"))
}

impl CloudFiles {
    /// Starts with the list of the last time, if there is one.
    pub fn new(folder: &Path, remote: &str) -> Self {
        Self {
            remote: remote.into(),
            folder: folder.into(),
            now: Mutex::default(),
            used: Mutex::new(Instant::now()),
            saved: AtomicBool::new(false),
            known: Mutex::default(),
            reading: Mutex::default(),
            progress: Mutex::default(),
            read: Mutex::default(),
            gone: Mutex::default(),
        }
    }

    /// The list, from the file when it is not in memory.
    fn now(&self) -> MutexGuard<'_, Option<(Files, Folder)>> {
        let mut now = lock(&self.now);
        *lock(&self.used) = Instant::now();
        if now.is_none() {
            let text = fs::read(store(&self.folder, &self.remote)).ok();
            if let Some(files) = text.and_then(|text| serde_json::from_slice::<Files>(&text).ok()) {
                self.saved.store(true, Relaxed);
                *now = Some(self.with_tree(files));
            }
        }
        now
    }

    fn with_tree(&self, files: Files) -> (Files, Folder) {
        let tree = files.tree();
        *lock(&self.known) = Some(Known { top: Arc::new(files.top()), sum: tree.sum() });
        (files, tree)
    }

    /// Leaves the list to the file when nobody asked for it lately.
    pub fn rest(&self) {
        if let Ok(mut now) = self.now.try_lock() {
            if self.saved.load(Relaxed) && lock(&self.used).elapsed() >= crate::index::REST {
                *now = None;
            }
        }
    }

    /// When an account is disconnected.
    pub fn remove(&self) {
        let mut gone = lock(&self.gone);
        *gone = true;
        lock(&self.progress).cancel.store(true, Relaxed);
        let _ = fs::remove_file(store(&self.folder, &self.remote));
    }

    pub fn progress(&self) -> Arc<Progress> {
        lock(&self.progress).clone()
    }

    /// Reads the list before anybody asks for it. Says whether there is one now.
    pub fn prepare(&self) -> bool {
        let recent = lock(&self.read).is_some_and(|t| t.elapsed() < OLDEST);
        if !(recent && self.account().is_ok_and(|a| a.service.id != "dropbox")) {
            if let Err(e) = self.refresh(false) {
                eprintln!("list of files not read ahead: {e}");
            }
        }
        self.now().is_some()
    }

    fn account(&self) -> Result<Account, String> {
        let mut accounts = cloud::accounts(&self.folder).into_iter();
        accounts.find(|a| a.remote == self.remote).ok_or_else(|| "This account is not connected any more.".into())
    }

    fn keep(&self, files: Files) {
        let gone = lock(&self.gone);
        if *gone {
            return;
        }
        // Only to be quicker the next time, so an error does no harm.
        let mut now = lock(&self.now);
        let saved = serde_json::to_vec(&files).map_err(Into::into).and_then(|t| fs::write(store(&self.folder, &self.remote), t));
        self.saved.store(saved.is_ok(), Relaxed);
        if let Err(e) = saved {
            eprintln!("list of files not saved: {e}");
        }
        *lock(&self.used) = Instant::now();
        *now = Some(self.with_tree(files));
    }

    /// `ready`: a list that came while waiting is good enough.
    fn refresh(&self, ready: bool) -> Result<(), String> {
        let _reading = lock(&self.reading);
        if ready && self.now().is_some() {
            return Ok(());
        }
        let progress = Arc::new(Progress::default());
        *lock(&self.progress) = progress.clone();
        let rclone = Rclone::find(&self.folder).ok_or("rclone is missing. Install this app again.")?;
        let files = if self.account()?.service.id == "dropbox" {
            // Also renews the access when it has run out.
            match rclone.space(&self.remote, "") {
                Err(e) if e != cloud::NO_LIMIT => return Err(e),
                _ => {}
            }
            let mut files = self.now().as_ref().map(|(f, _)| f.clone()).unwrap_or_default();
            files.read_dropbox(&self.account()?, &progress)?;
            files
        } else {
            Files::from_rclone(&rclone.list(&self.account()?, &progress.cancel)?)?
        };
        self.keep(files);
        *lock(&self.read) = Some(Instant::now());
        Ok(())
    }

    /// With the list as last read, which is read first when there is none. Cancelling only ends the
    /// waiting: the reading goes on, so that it is not for nothing.
    pub fn with<T>(
        self: &Arc<Self>,
        fresh: bool,
        waiting: &Progress,
        work: impl FnOnce(&Files, &Folder) -> T,
    ) -> Result<T, String> {
        if fresh || self.now().is_none() {
            let (done, answer) = mpsc::channel();
            let me = self.clone();
            std::thread::spawn(move || done.send(me.refresh(!fresh)));
            loop {
                match answer.recv_timeout(Duration::from_millis(50)) {
                    Ok(result) => break result?,
                    Err(mpsc::RecvTimeoutError::Timeout) if !waiting.cancel.load(Relaxed) => {}
                    Err(mpsc::RecvTimeoutError::Timeout) => return Err("Cancelled.".into()),
                    Err(e) => return Err(e.to_string()),
                }
            }
        }
        self.now().as_ref().map(|(files, tree)| work(files, tree)).ok_or_else(|| "There is no list.".into())
    }

    /// What is in the account, if the list was read already.
    pub fn known(&self) -> Option<Known> {
        let known = lock(&self.known).clone();
        known.or_else(|| {
            drop(self.now());
            lock(&self.known).clone()
        })
    }

    /// Only Dropbox and storage with keys: in the others the app only reads.
    pub fn delete(&self, path: &str) -> Result<(), String> {
        let account = self.account()?;
        if !account.service.can_delete || path.trim_matches('/').is_empty() || !path.starts_with('/') {
            return Err("protected".into());
        }
        // Only Dropbox ignores the difference between capitals and small letters.
        let key = if account.service.storage { path.to_string() } else { path.to_lowercase() };
        if account.service.storage {
            let rclone = Rclone::find(&self.folder).ok_or("rclone is missing. Install this app again.")?;
            let file = self.now().as_ref().is_some_and(|(f, _)| f.items.contains_key(&key));
            rclone.delete(&account, path, !file)?;
        } else {
            cloud::dropbox(&account, "files/delete_v2", &json!({ "path": path }))?;
        }
        // A reading that is going on would put it back in the list.
        let _reading = lock(&self.reading);
        let files = self.now().as_ref().map(|(f, _)| f.clone());
        if let Some(mut files) = files {
            files.forget(&key);
            self.keep(files);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: u64 = 1024 * 1024;

    fn page(entries: Value) -> Value {
        json!({ "entries": entries, "cursor": "c", "has_more": false })
    }

    #[test]
    fn follows_dropbox() {
        let (mut files, progress) = (Files::default(), Progress::default());
        files.apply(
            &page(json!([
                { ".tag": "folder", "name": "Films", "path_lower": "/films" },
                { ".tag": "file", "name": "Big.MP4", "path_lower": "/films/big.mp4", "size": 20 * MB, "server_modified": "2020-05-01T10:00:00Z" },
                { ".tag": "file", "name": "other", "path_lower": "/films2", "size": 5, "sharing_info": {} },
            ])),
            &progress,
        );
        assert_eq!(progress.files.load(Relaxed), 2);
        let found = files.tree().largest(Path::new("/"), MB);
        assert_eq!(found.len(), 1);
        assert_eq!(cloud::slashes(&found[0].path), "/Films/Big.MP4");
        assert_eq!(found[0].changed.as_deref(), Some("2020-05"));
        assert_eq!(files.direct("/Films"), [("Big.MP4".to_string(), 20 * MB, Some("2020-05".to_string()))]);
        assert_eq!(files.tree().browse(&["Films".into()]).unwrap().items[0].name, "Big.MP4");
        assert!(files.shared("/Films2"));
        assert!(!files.shared("/Films"));

        files.apply(&page(json!([{ ".tag": "deleted", "name": "Films", "path_lower": "/films" }])), &progress);
        assert_eq!(files.items.keys().collect::<Vec<_>>(), ["/films2"]);
    }

    #[test]
    fn reads_rclone() {
        let text = "[\n{\"Path\":\"A/b.txt\",\"Name\":\"b.txt\",\"Size\":5,\"ModTime\":\"2024-01-02T03:04:05.000Z\",\"IsDir\":false},\n{\"Path\":\"Doc\",\"Name\":\"Doc\",\"Size\":-1}\n";
        let files = Files::from_rclone(text).unwrap();
        let top = files.tree().browse(&[]).unwrap();
        assert_eq!((top.items.len(), top.items[0].name.as_str()), (2, "A"));
        assert!(Files::from_rclone("[\n]\n").unwrap().items.is_empty());
        assert!(Files::from_rclone("oops").is_err());
        assert!(Files::from_rclone("[\n{\"Path\":\n").is_err());
    }

    #[test]
    fn leaves_the_list_to_the_file() {
        let folder = std::env::temp_dir().join(format!("disk-space-monitor-rest-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let files = CloudFiles::new(&folder, "test");
        assert!(files.known().is_none());
        files.keep(Files::from_rclone("[\n{\"Path\":\"A/b\",\"Name\":\"b\",\"Size\":5}\n]").unwrap());
        // Somebody just looked at it.
        files.rest();
        assert!(lock(&files.now).is_some());
        if let Some(before) = Instant::now().checked_sub(crate::index::REST) {
            *lock(&files.used) = before;
            files.rest();
            assert!(lock(&files.now).is_none());
        }
        assert_eq!(files.known().unwrap().sum.files, 1);
        assert_eq!(files.now().as_ref().unwrap().1.sum().logical, 5);
        files.remove();
        fs::remove_dir_all(folder).unwrap();
    }

    /// Only reads. Uses the accounts that are connected in the app: cargo test -- --ignored --nocapture
    #[test]
    #[ignore = "needs a connected account"]
    fn lists_the_accounts() {
        let Some(own) = std::env::var_os("DSM_DATA").map(PathBuf::from) else { return };
        let folder = std::env::temp_dir().join(format!("disk-space-monitor-files-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        fs::copy(own.join("rclone.conf"), folder.join("rclone.conf")).unwrap();
        let result = std::panic::catch_unwind(|| {
            for account in cloud::accounts(&folder) {
                let files = Arc::new(CloudFiles::new(&folder, &account.remote));
                // Who stops waiting does not stop the reading; the next one waits for the same.
                let impatient = Progress::default();
                impatient.cancel.store(true, Relaxed);
                assert_eq!(files.with(false, &impatient, |_, _| ()), Err("Cancelled.".into()));
                let start = Instant::now();
                files.with(false, &Progress::default(), |_, _| ()).unwrap();
                println!("{} first: {:?}", account.service.name, start.elapsed());
                {
                    let (start, progress) = (Instant::now(), Progress::default());
                    let (total, found) = files
                        .with(true, &progress, |_, t| (t.browse(&[]).unwrap().total, t.largest(Path::new("/"), 2 * MB).len()))
                        .unwrap();
                    println!("{} again: {total:.2} GB, {found} entries, {:?}", account.service.name, start.elapsed());
                }
                // A new start uses the saved list.
                let again = CloudFiles::new(&folder, &account.remote);
                assert!(again.now().is_some() && again.known().is_some());
                assert!(files.prepare());
                // After disconnecting, a late reading leaves nothing behind.
                files.remove();
                files.keep(Files::default());
                assert!(!store(&folder, &account.remote).exists());
            }
        });
        fs::remove_dir_all(folder).unwrap();
        assert!(result.is_ok());
    }
}
