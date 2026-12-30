//! Reads what is on a disk, finds what takes the most room, and what must never be thrown away.
use crate::filter::Filter;
use jiff::{tz::TimeZone, Timestamp};
use rayon::prelude::*;
use serde::Serialize;
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::{self, BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MB: u64 = 1024 * 1024;
/// Smaller files and folders are no suggestion to clean up.
pub const SMALLEST: u64 = 100 * MB;
const MOST: usize = 350;
/// A packed folder has every kind of value apart: that packs twice as small.
const COLUMNS: usize = 7;
/// Of zstd: higher is hardly smaller, and much slower.
const LEVEL: i32 = 3;
/// After every name. This byte is never in a text.
const END: u8 = 0xFF;
pub const GB: f64 = 1024.0 * 1024.0 * 1024.0;
/// Attributes of Windows: the file is only online, and opening it would download it.
pub const ONLINE: u32 = 0x1000 | 0x4_0000 | 0x40_0000;
/// Attributes of this app, which Windows does not use: the file has more names, and its room is
/// counted at another one of them.
const NAMES: u32 = 0x4000_0000;
const ELSEWHERE: u32 = 0x8000_0000;

#[derive(Default)]
pub struct Progress {
    pub cancel: AtomicBool,
    pub pause: AtomicBool,
    pub files: AtomicU64,
    pub bytes: AtomicU64,
}

impl Progress {
    /// Waits as long as it is paused. Says whether to go on.
    pub fn goes_on(&self) -> bool {
        while self.pause.load(Relaxed) && !self.cancel.load(Relaxed) {
            std::thread::sleep(Duration::from_millis(50));
        }
        !self.cancel.load(Relaxed)
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub size: u64,
    pub folder: bool,
    pub changed: Option<String>,
}

/// What a file or a whole folder adds up to.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Sum {
    /// The room it takes on the disk, in bytes.
    pub size: u64,
    /// The length of the files.
    pub logical: u64,
    pub files: u32,
    pub folders: u32,
    /// The newest change, in seconds since 1970; 0 when unknown.
    pub changed: u32,
    pub attributes: u32,
}

impl Sum {
    pub fn measure(&self, logical: bool) -> u64 {
        if logical {
            self.logical
        } else {
            self.size
        }
    }
    pub fn online(&self) -> bool {
        self.attributes & ONLINE != 0
    }
}

/// For the window. Sizes in GB.
#[derive(Clone, Debug, Serialize)]
pub struct Item {
    pub name: String,
    /// The folders above it, when the list is not of one folder.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub below: Vec<String>,
    pub size: f64,
    pub logical: f64,
    pub folder: bool,
    pub changed: Option<u32>,
    /// How much is in it, for a folder.
    pub files: Option<u32>,
    pub folders: Option<u32>,
    pub attributes: u32,
}

impl Item {
    pub fn new(below: &[&str], name: &str, folder: bool, sum: &Sum) -> Self {
        Self {
            name: name.into(),
            below: below.iter().map(|b| b.to_string()).collect(),
            size: sum.size as f64 / GB,
            logical: sum.logical as f64 / GB,
            folder,
            changed: Some(sum.changed).filter(|c| *c > 0),
            files: folder.then_some(sum.files),
            folders: folder.then_some(sum.folders),
            attributes: sum.attributes,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct Listing {
    pub total: f64,
    pub logical: f64,
    pub files: u32,
    pub folders: u32,
    pub changed: Option<u32>,
    /// Everything directly in the folder, largest first.
    pub items: Vec<Item>,
}

/// One folder: what is directly in it, and the folders below it.
#[derive(Debug, Default)]
pub struct Folder {
    pub name: Box<str>,
    /// Of all files directly in it, one after the other: a disk can have millions.
    names: String,
    files: Vec<File>,
    pub folders: Vec<Folder>,
    attributes: u32,
    sum: Sum,
}

#[derive(Debug)]
struct File {
    /// The same for every name of one file; 0 when unknown.
    id: u64,
    /// Where its name ends in `names`.
    end: u32,
    attributes: u32,
    changed: u32,
    size: u64,
    logical: u64,
}

impl File {
    fn sum(&self) -> Sum {
        // At another name of the same file.
        let size = if self.attributes & ELSEWHERE == 0 { self.size } else { 0 };
        Sum { size, logical: self.logical, files: 0, folders: 0, changed: self.changed, attributes: self.attributes }
    }
}

/// Of the file before this one: mostly the next is not far from it.
#[derive(Default)]
struct Before {
    id: u64,
    changed: u64,
}

/// A small number in few bytes.
fn put(out: &mut impl Write, mut value: u64) -> io::Result<()> {
    while value > 127 {
        out.write_all(&[value as u8 | 128])?;
        value >>= 7;
    }
    out.write_all(&[value as u8])
}

fn get(from: &mut impl BufRead) -> io::Result<u64> {
    let mut value = 0;
    for shift in (0..64).step_by(7) {
        let mut byte = [0];
        from.read_exact(&mut byte)?;
        value |= u64::from(byte[0] & 127) << shift;
        if byte[0] < 128 {
            return Ok(value);
        }
    }
    Err(io::ErrorKind::InvalidData.into())
}

/// A difference, also below zero, as a small number.
fn fold(difference: u64) -> u64 {
    difference << 1 ^ ((difference as i64) >> 63) as u64
}
fn unfold(value: u64) -> u64 {
    value >> 1 ^ (value & 1).wrapping_neg()
}

/// The room that a file of this length usually takes.
fn blocks(length: u64) -> u64 {
    length.wrapping_add(4095) & !4095
}

/// Something in a folder, as the system tells it.
struct Found {
    id: u64,
    name: OsString,
    folder: bool,
    attributes: u32,
    changed: u32,
    size: u64,
    logical: u64,
}

fn seconds(time: Option<SystemTime>) -> u32 {
    time.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).and_then(|d| u32::try_from(d.as_secs()).ok()).unwrap_or(0)
}

/// The way that works everywhere.
fn plain(path: &Path) -> Vec<Found> {
    let row = |e: fs::DirEntry| {
        let kind = e.file_type().ok()?;
        if kind.is_dir() {
            return Some(Found { id: 0, name: e.file_name(), folder: true, attributes: 0, changed: 0, size: 0, logical: 0 });
        }
        let meta = e.metadata().ok().filter(|_| kind.is_file())?;
        #[cfg(windows)]
        let (id, attributes, size) = {
            let attributes = std::os::windows::fs::MetadataExt::file_attributes(&meta);
            (0, attributes, if attributes & ONLINE != 0 { 0 } else { meta.len() })
        };
        #[cfg(unix)]
        let (id, attributes, size) = {
            use std::os::unix::fs::MetadataExt;
            (if meta.nlink() > 1 { meta.ino() } else { 0 }, 0, meta.blocks() * 512)
        };
        let (changed, logical) = (seconds(meta.modified().ok()), meta.len());
        Some(Found { id, name: e.file_name(), folder: false, attributes, changed, size, logical })
    };
    // A folder that cannot be read counts as empty.
    fs::read_dir(path).into_iter().flatten().flatten().filter_map(row).collect()
}

#[cfg(unix)]
fn entries(path: &Path) -> Vec<Found> {
    plain(path)
}

/// Many files in one question, and with the room they take on the disk.
#[cfg(windows)]
fn entries(path: &Path) -> Vec<Found> {
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::fs::OpenOptionsExt;
    use std::os::windows::io::AsRawHandle;
    use windows::core::HSTRING;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{
        FileIdBothDirectoryInfo, GetCompressedFileSizeW, GetFileInformationByHandleEx, FILE_ID_BOTH_DIR_INFO,
    };
    const FOLDER: u32 = 0x10;
    const SPARSE_OR_COMPRESSED: u32 = 0x200 | 0x800;
    const REPARSE: u32 = 0x400;
    /// In the tag of a link: it stands for something elsewhere.
    const SURROGATE: u32 = 0x2000_0000;
    /// Room for the largest answer, on a boundary of 8 bytes.
    const BUFFER: usize = 64 * 1024 / 8;
    /// From 1601 to 1970, in seconds.
    const EPOCH: i64 = 11_644_473_600;

    let mut open = fs::OpenOptions::new();
    // To list the folder, and FILE_FLAG_BACKUP_SEMANTICS because it is a folder.
    let Ok(folder) = open.access_mode(0x0010_0001).share_mode(7).custom_flags(0x0200_0000).open(path) else {
        return plain(path);
    };
    thread_local!(static ROOM: std::cell::RefCell<Vec<u64>> = std::cell::RefCell::new(vec![0; BUFFER]));
    ROOM.with_borrow_mut(|room| {
        let mut found = Vec::new();
        let mut first = true;
        loop {
            let handle = HANDLE(folder.as_raw_handle());
            // SAFETY: the buffer is as long as is said, and lives longer than the call.
            let answer = unsafe {
                GetFileInformationByHandleEx(handle, FileIdBothDirectoryInfo, room.as_mut_ptr().cast(), BUFFER as u32 * 8)
            };
            if answer.is_err() {
                // Not every server knows this question.
                return if first { plain(path) } else { found };
            }
            first = false;
            let start = room.as_ptr().cast::<u8>();
            let mut at = 0;
            loop {
                // SAFETY: Windows filled the buffer with a chain of these, each on a boundary of 8 bytes.
                let (info, name) = unsafe {
                    let info = start.add(at).cast::<FILE_ID_BOTH_DIR_INFO>();
                    let name = std::ptr::addr_of!((*info).FileName).cast::<u16>();
                    (&*info, std::slice::from_raw_parts(name, (*info).FileNameLength as usize / 2))
                };
                let attributes = info.FileAttributes;
                let link = attributes & REPARSE != 0 && info.EaSize & SURROGATE != 0;
                let dots = name == [46] || name == [46, 46];
                if !link && !dots {
                    let name = OsString::from_wide(name);
                    let folder = attributes & FOLDER != 0;
                    let logical = if folder { 0 } else { info.EndOfFile.max(0) as u64 };
                    let mut size = if folder { 0 } else { info.AllocationSize.max(0) as u64 };
                    if attributes & ONLINE != 0 {
                        size = 0;
                    } else if logical > 0 && (size == 0 || attributes & SPARSE_OR_COMPRESSED != 0) {
                        let mut high = 0;
                        // SAFETY: a plain question with a path that lives longer than the call.
                        let low = unsafe { GetCompressedFileSizeW(&HSTRING::from(path.join(&name).as_path()), Some(&mut high)) };
                        if low != u32::MAX {
                            size = u64::from(high) << 32 | u64::from(low);
                        }
                    }
                    let changed = u32::try_from(info.LastWriteTime / 10_000_000 - EPOCH).unwrap_or(0);
                    // Some servers have the same number for everything they do not know.
                    let id = if info.FileId == -1 { 0 } else { info.FileId as u64 };
                    found.push(Found { id, name, folder, attributes, changed, size, logical });
                }
                if info.NextEntryOffset == 0 {
                    break;
                }
                at += info.NextEntryOffset as usize;
            }
        }
    })
}

/// Another disk that is mounted inside this one does not count.
#[cfg(unix)]
fn device(path: &Path) -> u64 {
    fs::symlink_metadata(path).map(|m| std::os::unix::fs::MetadataExt::dev(&m)).unwrap_or(0)
}
#[cfg(windows)]
fn device(_: &Path) -> u64 {
    0
}

/// How to read a disk.
struct Reader<'a> {
    disk: u64,
    filter: &'a Filter,
    progress: &'a Progress,
}

/// Reads one folder and returns the folders in it, with their attributes. `within`: its files count.
fn list(path: &Path, folder: &mut Folder, within: bool, reader: &Reader) -> Vec<(OsString, u32)> {
    folder.files.clear();
    folder.names.clear();
    let mut below = Vec::new();
    for found in entries(path) {
        if found.folder {
            if !reader.filter.skips_folder(&path.join(&found.name)) {
                below.push((found.name, found.attributes));
            }
            continue;
        }
        let name = found.name.to_string_lossy();
        if !within || !reader.filter.takes(path, &name, found.logical, found.changed) {
            continue;
        }
        reader.progress.files.fetch_add(1, Relaxed);
        reader.progress.bytes.fetch_add(found.size, Relaxed);
        folder.put(found.id, &name, found.size, found.logical, found.changed, found.attributes);
    }
    folder.files.shrink_to_fit();
    folder.names.shrink_to_fit();
    below
}

fn read(path: &Path, name: &OsStr, attributes: u32, within: bool, reader: &Reader) -> Folder {
    let mut folder = Folder { name: name.to_string_lossy().into(), attributes, ..Folder::default() };
    if reader.progress.goes_on() {
        let below = list(path, &mut folder, within, reader);
        folder.folders = read_all(path, below, within, reader);
        folder.add_up();
    }
    folder
}

fn read_all(path: &Path, names: Vec<(OsString, u32)>, within: bool, reader: &Reader) -> Vec<Folder> {
    names
        .into_par_iter()
        .filter_map(|(name, attributes)| {
            let path = path.join(&name);
            if device(&path) != reader.disk {
                return None;
            }
            let within = reader.filter.enters(within, &path);
            // Only on the way to a folder that was asked for.
            Some(read(&path, &name, attributes, within, reader)).filter(|f| within || f.sum.files > 0)
        })
        .collect()
}

/// In small letters, without the dot. Empty when there is none.
pub fn extension(name: &str) -> Cow<'_, str> {
    match name.rsplit_once('.') {
        Some((start, end)) if !start.is_empty() && !end.is_empty() && !end.contains(' ') => {
            if end.chars().any(char::is_uppercase) {
                end.to_lowercase().into()
            } else {
                end.into()
            }
        }
        _ => "".into(),
    }
}

impl Folder {
    /// For a reader that has its own way to find files.
    #[cfg(windows)]
    pub fn new(name: &str, attributes: u32) -> Self {
        Self { name: name.into(), attributes, ..Self::default() }
    }

    pub fn put(&mut self, id: u64, name: &str, size: u64, logical: u64, changed: u32, attributes: u32) {
        self.names.push_str(name);
        self.files.push(File { id, end: self.names.len() as u32, attributes, changed, size, logical });
    }

    /// The files directly in it.
    pub fn files(&self) -> impl Iterator<Item = (&str, Sum)> {
        let mut start = 0;
        self.files.iter().map(move |f| {
            let name = &self.names[start..f.end as usize];
            start = f.end as usize;
            (name, f.sum())
        })
    }

    /// Whether there is a file in it, or in what is below.
    #[cfg(windows)]
    pub fn any(&self) -> bool {
        !self.files.is_empty() || self.folders.iter().any(Self::any)
    }

    /// With everything below.
    pub fn sum(&self) -> Sum {
        self.sum
    }

    /// Of what is directly in it; the folders must have been added up already.
    fn add_up(&mut self) {
        // Reading reserves more than it needs, which adds up with this many folders.
        self.folders.shrink_to_fit();
        let mut sum = Sum { attributes: self.attributes, ..Sum::default() };
        for f in self.files.iter().map(File::sum) {
            sum.size += f.size;
            sum.logical += f.logical;
            sum.changed = sum.changed.max(f.changed);
        }
        sum.files = self.files.len() as u32;
        sum.folders = self.folders.len() as u32;
        for f in &self.folders {
            sum.size += f.sum.size;
            sum.logical += f.sum.logical;
            sum.changed = sum.changed.max(f.sum.changed);
            sum.files += f.sum.files;
            sum.folders += f.sum.folders;
        }
        self.sum = sum;
    }

    /// Finds files with more than one name. Their room counts once, at the first name.
    pub fn mark_names(&mut self) {
        fn ids(folder: &Folder, found: &mut Vec<u64>) {
            found.extend(folder.files.iter().map(|f| f.id).filter(|id| *id != 0));
            folder.folders.iter().for_each(|f| ids(f, found));
        }
        fn mark(folder: &mut Folder, several: &HashSet<u64>, seen: &mut HashSet<u64>) {
            for f in &mut folder.files {
                f.attributes &= !(NAMES | ELSEWHERE);
                if several.contains(&f.id) {
                    f.attributes |= if seen.insert(f.id) { NAMES } else { NAMES | ELSEWHERE };
                }
            }
            folder.folders.iter_mut().for_each(|f| mark(f, several, seen));
        }
        let mut all = Vec::new();
        ids(self, &mut all);
        all.par_sort_unstable();
        let several: HashSet<u64> = all.windows(2).filter(|w| w[0] == w[1]).map(|w| w[0]).collect();
        mark(self, &several, &mut HashSet::with_capacity(several.len()));
    }

    /// Every name of the file at this path, that one included.
    pub fn names_of(&self, path: &[String]) -> Vec<(Vec<&str>, &str, Sum)> {
        fn look<'a>(folder: &'a Folder, id: u64, above: &mut Vec<&'a str>, found: &mut Vec<(Vec<&'a str>, &'a str, Sum)>) {
            for (f, (name, sum)) in folder.files.iter().zip(folder.files()) {
                if f.id == id {
                    found.push((above.clone(), name, sum));
                }
            }
            for f in &folder.folders {
                above.push(&f.name);
                look(f, id, above, found);
                above.pop();
            }
        }
        let mut found = Vec::new();
        let Some((name, above)) = path.split_last() else { return found };
        let Some(folder) = self.at(above) else { return found };
        let id = folder.files().zip(&folder.files).find(|((n, _), _)| n == name).map_or(0, |(_, f)| f.id);
        if id != 0 {
            look(self, id, &mut Vec::new(), &mut found);
        }
        found
    }

    /// After a change anywhere below.
    pub fn add_up_all(&mut self) {
        self.folders.iter_mut().for_each(Self::add_up_all);
        self.add_up();
    }

    fn find(&mut self, below: &Path) -> Option<&mut Folder> {
        below.components().try_fold(self, |folder, part| {
            let name = part.as_os_str().to_string_lossy();
            folder.folders.iter_mut().find(|f| *f.name == *name)
        })
    }

    pub fn at(&self, below: &[String]) -> Option<&Folder> {
        below.iter().try_fold(self, |folder, name| folder.folders.iter().find(|f| *f.name == **name))
    }

    /// For a list that does not come from a disk. Ends with `add_up_all`.
    pub fn add(&mut self, folders: &[&str], name: &str, sum: &Sum) {
        let mut folder = self;
        for name in folders {
            // Mostly the same folder as the time before.
            let last = folder.folders.len().wrapping_sub(1);
            let here = folder.folders.last().is_some_and(|f| *f.name == **name).then_some(last);
            let at = here.or_else(|| folder.folders.iter().position(|f| *f.name == **name)).unwrap_or_else(|| {
                folder.folders.push(Folder { name: (*name).into(), ..Folder::default() });
                folder.folders.len() - 1
            });
            folder = &mut folder.folders[at];
        }
        folder.put(0, name, sum.size, sum.logical, sum.changed, sum.attributes);
    }

    /// Everything below: the folders above it, its name, the folder itself if it is one, and what it adds up to.
    pub fn each<'a>(&'a self, above: &mut Vec<&'a str>, visit: &mut impl FnMut(&[&'a str], &'a str, Option<&'a Folder>, Sum)) {
        for folder in &self.folders {
            visit(above, &folder.name, Some(folder), folder.sum);
            above.push(&folder.name);
            folder.each(above, visit);
            above.pop();
        }
        for (name, sum) in self.files() {
            visit(above, name, None, sum);
        }
    }

    fn collect(&self, path: &Path, smallest: u64, out: &mut Vec<Entry>) {
        let entry = |path, size, folder, changed: u32| Entry {
            path,
            size,
            folder,
            changed: (changed > 0)
                .then(|| Timestamp::from_second(changed.into()).ok())
                .flatten()
                .map(|t| t.to_zoned_datetime(TimeZone::system()).strftime("%Y-%m").to_string()),
        };
        for (name, f) in self.files().filter(|f| f.1.size >= smallest) {
            out.push(entry(path.join(name), f.size, false, f.changed));
        }
        for folder in self.folders.iter().filter(|f| f.sum.size >= smallest) {
            let path = path.join(&*folder.name);
            // A folder that holds little more than one other item adds nothing.
            let most = folder.sum.size as f64 * 0.95;
            let wrapper =
                folder.files().any(|f| f.1.size as f64 >= most) || folder.folders.iter().any(|f| f.sum.size as f64 >= most);
            if !wrapper {
                out.push(entry(path.clone(), folder.sum.size, true, folder.sum.changed));
            }
            folder.collect(&path, smallest, out);
        }
    }

    /// What is in one folder, largest first. None when it is gone.
    pub fn browse(&self, below: &[String]) -> Option<Listing> {
        let folder = self.at(below)?;
        let folders = folder.folders.iter().map(|f| Item::new(&[], &f.name, true, &f.sum));
        let mut items: Vec<Item> = folders.chain(folder.files().map(|(name, sum)| Item::new(&[], name, false, &sum))).collect();
        items.sort_by(|a, b| b.size.total_cmp(&a.size));
        let sum = folder.sum;
        Some(Listing {
            total: sum.size as f64 / GB,
            logical: sum.logical as f64 / GB,
            files: sum.files,
            folders: sum.folders,
            changed: Some(sum.changed).filter(|c| *c > 0),
            items,
        })
    }

    /// What every kind of file adds up to, by extension.
    pub fn types(&self) -> HashMap<String, Sum> {
        fn count(folder: &Folder, found: &mut HashMap<String, Sum>) {
            for (name, f) in folder.files() {
                let extension = extension(name);
                if !found.contains_key(&*extension) {
                    found.insert(extension.to_string(), Sum::default());
                }
                if let Some(sum) = found.get_mut(&*extension) {
                    sum.size += f.size;
                    sum.logical += f.logical;
                    sum.files += 1;
                }
            }
            folder.folders.iter().for_each(|f| count(f, found));
        }
        let mut found = HashMap::new();
        count(self, &mut found);
        found
    }

    /// The largest files and folders, largest first.
    pub fn largest(&self, root: &Path, smallest: u64) -> Vec<Entry> {
        let mut entries = Vec::new();
        self.collect(root, smallest, &mut entries);
        entries.sort_by_key(|e| std::cmp::Reverse(e.size));
        entries.truncate(MOST);
        entries
    }

    /// Everything in a few percent of the room, for as long as nobody looks at it. Gives back exactly the same.
    pub fn pack(&self) -> io::Result<Vec<Vec<u8>>> {
        let column = |_| Ok(io::BufWriter::new(zstd::Encoder::new(Vec::new(), LEVEL)?));
        let mut out = (0..COLUMNS).map(column).collect::<io::Result<Vec<_>>>()?;
        self.write(&mut out, &mut Before::default())?;
        let finish = |column: io::BufWriter<zstd::Encoder<Vec<u8>>>| {
            let mut packed = column.into_inner().map_err(io::IntoInnerError::into_error)?.finish()?;
            packed.shrink_to_fit();
            Ok(packed)
        };
        out.into_iter().map(finish).collect()
    }

    fn write(&self, out: &mut [impl Write], before: &mut Before) -> io::Result<()> {
        let [names, folders, ids, lengths, sizes, times, attributes] = out else {
            return Err(io::ErrorKind::InvalidInput.into());
        };
        names.write_all(self.name.as_bytes())?;
        names.write_all(&[END])?;
        for value in [self.files.len() as u64, self.folders.len() as u64, self.attributes.into()] {
            put(folders, value)?;
        }
        let mut start = 0;
        for f in &self.files {
            names.write_all(&self.names.as_bytes()[start..f.end as usize])?;
            names.write_all(&[END])?;
            start = f.end as usize;
            put(ids, fold(f.id.wrapping_sub(before.id)))?;
            put(lengths, f.logical)?;
            put(sizes, fold(f.size.wrapping_sub(blocks(f.logical))))?;
            put(times, fold(u64::from(f.changed).wrapping_sub(before.changed)))?;
            put(attributes, f.attributes.into())?;
            *before = Before { id: f.id, changed: f.changed.into() };
        }
        self.folders.iter().try_for_each(|f| f.write(out, before))
    }

    pub fn unpack(packed: &[Vec<u8>]) -> io::Result<Self> {
        let mut from = Vec::new();
        for column in packed {
            from.push(io::BufReader::new(zstd::Decoder::new(column.as_slice())?));
        }
        Self::take(&mut from, &mut Before::default())
    }

    fn take(from: &mut [impl BufRead], before: &mut Before) -> io::Result<Self> {
        let [names, folders, ids, lengths, sizes, times, attributes] = from else {
            return Err(io::ErrorKind::InvalidData.into());
        };
        let text = |bytes| String::from_utf8(bytes).map_err(io::Error::other);
        let mut name = Vec::new();
        names.read_until(END, &mut name)?;
        name.pop();
        let (files, below, own) = (get(folders)? as usize, get(folders)? as usize, get(folders)? as u32);
        // With the room known ahead, nothing is reserved for more.
        let mut folder = Self { name: text(name)?.into(), attributes: own, files: Vec::with_capacity(files), ..Self::default() };
        let mut all = Vec::new();
        for _ in 0..files {
            names.read_until(END, &mut all)?;
            all.pop();
            let id = before.id.wrapping_add(unfold(get(ids)?));
            let logical = get(lengths)?;
            let size = blocks(logical).wrapping_add(unfold(get(sizes)?));
            let changed = before.changed.wrapping_add(unfold(get(times)?));
            *before = Before { id, changed };
            let (end, attributes) = (all.len() as u32, get(attributes)? as u32);
            folder.files.push(File { id, end, attributes, changed: changed as u32, size, logical });
        }
        all.shrink_to_fit();
        folder.names = text(all)?;
        folder.folders.reserve_exact(below);
        for _ in 0..below {
            folder.folders.push(Self::take(from, before)?);
        }
        folder.add_up();
        Ok(folder)
    }

    /// The folder that an account is synced with, as the account itself would list it: with the length of
    /// every file, also when it is only online, and without what the program of the service keeps there.
    pub fn as_in_cloud(&self) -> Self {
        fn copy(folder: &Folder) -> Folder {
            let files = folder.files.iter().map(|f| File { id: 0, attributes: 0, size: f.logical, ..*f }).collect();
            let own = [".dropbox.cache", ".tmp.drivedownload", ".tmp.driveupload"];
            let below = folder.folders.iter().filter(|f| !own.contains(&&*f.name)).map(copy).collect();
            let mut new =
                Folder { name: folder.name.clone(), names: folder.names.clone(), files, folders: below, ..Folder::default() };
            new.add_up();
            new
        }
        copy(self)
    }

    /// Reads only the changed folders again.
    pub fn update(&mut self, root: &Path, changes: &Changes, filter: &Filter, progress: &Progress) {
        let reader = Reader { disk: device(root), filter, progress };
        // A new folder can have the name of an old one, so forget what was there.
        for path in &changes.replaced {
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else { continue };
            if let Some(folder) = parent.strip_prefix(root).ok().and_then(|p| self.find(p)) {
                folder.folders.retain(|f| *f.name != *name.to_string_lossy());
            }
        }
        for path in &changes.folders {
            // Not found: a folder that is new itself, and is read along with the one above it, or is gone.
            let Some(folder) = path.strip_prefix(root).ok().and_then(|p| self.find(p)) else { continue };
            let within = filter.within(path);
            let below = list(path, folder, within, &reader);
            let names: HashSet<Cow<str>> = below.iter().map(|(name, _)| name.to_string_lossy()).collect();
            folder.folders.retain(|f| names.contains(&*f.name));
            let known: HashSet<&str> = folder.folders.iter().map(|f| &*f.name).collect();
            let new = below.iter().filter(|(name, _)| !known.contains(&*name.to_string_lossy())).cloned().collect();
            folder.folders.extend(read_all(path, new, within, &reader));
        }
        self.mark_names();
        self.add_up_all();
    }
}

/// What changed since the last reading.
#[derive(Debug, Default)]
pub struct Changes {
    /// Folders to read again; sorted, so that a folder comes before the ones inside it.
    pub folders: BTreeSet<PathBuf>,
    /// Paths that were made, renamed or deleted.
    pub replaced: BTreeSet<PathBuf>,
}

pub fn read_disk(root: &Path, filter: &Filter, progress: &Progress) -> Folder {
    let reader = Reader { disk: device(root), filter, progress };
    let mut folder = read(root, OsStr::new(""), 0, filter.within(root), &reader);
    folder.mark_names();
    folder.add_up_all();
    folder
}

/// A large stack for deep folders, and few enough threads to keep the computer usable.
pub fn pool(threads: usize) -> Result<rayon::ThreadPool, String> {
    let stack = 16 * MB as usize;
    rayon::ThreadPoolBuilder::new().num_threads(threads).stack_size(stack).build().map_err(|e| e.to_string())
}

fn same(a: &OsStr, b: &OsStr) -> bool {
    // Windows and macOS ignore case in names; doing so everywhere only protects more.
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

/// Whether `path` is `folder` or lies inside it.
pub fn inside(path: &Path, folder: &Path) -> bool {
    let mut parts = path.components();
    folder.components().all(|f| parts.next().is_some_and(|p| same(p.as_os_str(), f.as_os_str())))
}

pub struct Guard {
    /// Nothing in these folders may go.
    system: Vec<PathBuf>,
    /// These folders, and the ones around them, may not go; something inside them may.
    keep: Vec<PathBuf>,
}

impl Guard {
    pub fn new(home: &Path, own: &Path) -> Self {
        let mut system: Vec<PathBuf> = if cfg!(windows) {
            ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "ProgramData"]
                .iter()
                .filter_map(std::env::var_os)
                .map(PathBuf::from)
                .collect()
        } else {
            [
                "/bin",
                "/boot",
                "/dev",
                "/etc",
                "/lib",
                "/lib32",
                "/lib64",
                "/nix",
                "/opt",
                "/proc",
                "/root",
                "/run",
                "/sbin",
                "/snap",
                "/srv",
                "/sys",
                "/usr",
                "/var",
                "/System",
                "/Library",
                "/Applications",
                "/private",
                "/cores",
            ]
            .iter()
            .map(PathBuf::from)
            .collect()
        };
        system.extend([own.to_path_buf(), home.join(".ssh"), home.join(".gnupg"), home.join("Library/Keychains")]);
        let mut keep = vec![home.to_path_buf()];
        for name in [
            "Desktop",
            "Documents",
            "Downloads",
            "Music",
            "Pictures",
            "Videos",
            "Movies",
            "AppData/Local",
            "AppData/LocalLow",
            "AppData/Roaming",
            "AppData/Local/Packages",
            "AppData/Local/Programs",
            ".claude",
            ".config",
            ".local/share",
            ".local/bin",
            "Library/Application Support",
            "Library/Caches",
            "Library/Containers",
            "Library/Mobile Documents",
        ] {
            keep.push(home.join(name));
        }
        Self { system, keep }
    }

    pub fn protects(&self, path: &Path) -> bool {
        let depth = path.components().filter(|c| matches!(c, std::path::Component::Normal(_))).count();
        let first = path.components().find_map(|c| match c {
            std::path::Component::Normal(n) => Some(n.to_string_lossy().to_lowercase()),
            _ => None,
        });
        let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
        #[cfg(windows)]
        if crate::wsl::protects(path) {
            return true;
        }
        !path.is_absolute()
            || path.components().any(|c| c == std::path::Component::ParentDir)
            || depth == 0
            // On every disk: the folders of Windows itself, and files such as pagefile.sys.
            || matches!(first.as_deref(), Some("$recycle.bin" | "system volume information" | "recovery" | "boot" | "windows"))
            || (depth == 1 && name.ends_with(".sys"))
            || is_sync_root(&name)
            || self.system.iter().any(|s| inside(path, s) || inside(s, path))
            || self.keep.iter().any(|k| inside(k, path))
    }
}

fn is_sync_root(name: &str) -> bool {
    let name = name.to_lowercase();
    name == "dropbox"
        || name.starts_with("dropbox (")
        || name == "onedrive"
        || name.starts_with("onedrive - ")
        || matches!(
            name.as_str(),
            "google drive"
                | "googledrive"
                | "my drive"
                | "icloud drive"
                | "iclouddrive"
                | "mobile documents"
                | "nextcloud"
                | "box"
                | "box sync"
                | "pcloud drive"
                | "pclouddrive"
                | "yandex.disk"
                | "yandexdisk"
                | "mega"
                | "megasync"
        )
}

/// What is deleted here also disappears from other devices.
pub fn synced(path: &Path) -> bool {
    path.parent().is_some_and(|p| p.components().any(|c| is_sync_root(&c.as_os_str().to_string_lossy())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> (PathBuf, PathBuf) {
        if cfg!(windows) {
            ("C:\\Users\\Test".into(), "C:\\Users\\Test\\AppData\\Local\\own".into())
        } else {
            ("/home/test".into(), "/home/test/.local/share/own".into())
        }
    }

    #[test]
    fn protects_the_system_and_personal_folders() {
        let (home, own) = paths();
        let guard = Guard::new(&home, &own);
        for path in
            ["", "Documents", "documents", "Downloads", ".ssh", ".ssh/id", "AppData", "AppData/Local", "Dropbox", ".local"]
        {
            assert!(guard.protects(&home.join(path)), "{path}");
        }
        assert!(guard.protects(&own.join("history.csv")));
        assert!(guard.protects(home.parent().unwrap()));
        assert!(guard.protects(Path::new("relative")));
        assert!(guard.protects(&home.join("Downloads/../Documents")));
        for path in ["Downloads/old.iso", ".cache", "AppData/Local/Temp/x", "Dropbox/video.mp4", "Documents2"] {
            assert!(!guard.protects(&home.join(path)), "{path}");
        }
        let system: &[&str] = if cfg!(windows) {
            &["C:\\", "C:\\Windows\\Temp", "c:\\windows", "C:\\Program Files\\App", "C:\\pagefile.sys", "D:\\$Recycle.Bin\\x"]
        } else {
            &["/", "/usr/lib/x", "/etc", "/var/log"]
        };
        for path in system {
            assert!(guard.protects(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn knows_synced_folders() {
        let (home, _) = paths();
        assert!(synced(&home.join("Dropbox/a/b")));
        assert!(synced(&home.join("OneDrive - Work/a")));
        assert!(synced(&home.join("Yandex.Disk/a")));
        assert!(!synced(&home.join("Downloads/dropbox-setup.exe")));
    }

    #[test]
    fn knows_extensions() {
        let found = ["a.JPG", "b.x.mp4", "c.", ".png", "zip", "1. first line"].map(|n| extension(n).into_owned());
        assert_eq!(found, ["jpg", "mp4", "", "", "", ""]);
    }

    #[test]
    fn finds_the_largest() {
        let dir = std::env::temp_dir().join(format!("disk-space-monitor-scan-{}", std::process::id()));
        fs::create_dir_all(dir.join("a/b")).unwrap();
        fs::create_dir_all(dir.join("c")).unwrap();
        let big = vec![1u8; (SMALLEST + MB) as usize];
        fs::write(dir.join("a/b/big.bin"), &big).unwrap();
        fs::write(dir.join("c/small.bin"), b"x").unwrap();
        let progress = Progress::default();
        let everything = Filter::default();
        let mut tree = read_disk(&dir, &everything, &progress);
        let found = tree.largest(&dir, SMALLEST);
        // The folders around the file hold nothing else, so only the file remains.
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].path, dir.join("a").join("b").join("big.bin"));
        assert!(found[0].size >= SMALLEST);
        let top = tree.browse(&[]).unwrap();
        assert_eq!(top.items.iter().map(|i| (i.name.as_str(), i.files)).collect::<Vec<_>>(), [("a", Some(1)), ("c", Some(1))]);
        assert_eq!((top.files, top.folders), (2, 3));
        let inside = tree.browse(&["a".into(), "b".into()]).unwrap();
        assert_eq!((inside.items.len(), inside.items[0].name.as_str()), (1, "big.bin"));
        assert_eq!(inside.items[0].logical, big.len() as f64 / GB);
        assert_eq!(format!("{:?}", Folder::unpack(&tree.pack().unwrap()).unwrap()), format!("{tree:?}"));
        // The kinds, and a walk along everything, add up to the same.
        let types = tree.types();
        assert_eq!((types.len(), types["bin"].files, types["bin"].size), (1, 2, tree.sum().size));
        let mut all = Vec::new();
        tree.each(&mut Vec::new(), &mut |above, name, folder, _| all.push((above.join("/"), name, folder.is_some())));
        all.sort();
        assert_eq!(all.len(), 5);
        assert_eq!(all.last(), Some(&("c".to_string(), "small.bin", false)));
        assert!(tree.browse(&["gone".into()]).is_none());

        // Moved to a new folder, and a new folder with the old name.
        // A virus scanner can still be reading the new file, and then Windows refuses for a moment.
        let mut tries = 0;
        while let Err(e) = fs::rename(dir.join("a"), dir.join("d")) {
            tries += 1;
            assert!(tries < 100, "{e}");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        fs::create_dir_all(dir.join("a/b")).unwrap();
        fs::write(dir.join("c/small.bin"), b"larger").unwrap();
        let changes = Changes { folders: [dir.clone(), dir.join("c")].into(), replaced: [dir.join("a"), dir.join("d")].into() };
        tree.update(&dir, &changes, &everything, &progress);
        assert_eq!(tree.largest(&dir, SMALLEST)[0].path, dir.join("d").join("b").join("big.bin"));
        assert_eq!(tree.largest(&dir, SMALLEST).len(), 1);
        let (now, new) = (tree.sum(), read_disk(&dir, &everything, &progress).sum());
        assert_eq!((now.logical, now.files, now.folders), (new.logical, new.files, new.folders));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn packs_any_number() {
        let mut tree = Folder::default();
        for (i, n) in [0, 1, 127, 128, 4096, u64::MAX - 1, u64::MAX, 5].into_iter().enumerate() {
            tree.put(n, &format!("é{i}"), n >> 4, (u64::MAX - n) >> 4, n as u32, (n >> 32) as u32);
        }
        tree.add_up_all();
        assert_eq!(format!("{:?}", Folder::unpack(&tree.pack().unwrap()).unwrap()), format!("{tree:?}"));
        for n in [0, 1, u64::MAX, 1 << 63] {
            assert_eq!(unfold(fold(n)), n);
        }
        assert!(Folder::unpack(&[]).is_err());
        assert!(Folder::unpack(&vec![Vec::new(); COLUMNS]).is_err());
    }

    #[test]
    fn shows_a_synced_folder_as_the_account() {
        let mut tree = Folder::default();
        tree.add(&[], "online", &Sum { size: 0, logical: 7, attributes: ONLINE, ..Sum::default() });
        tree.add(&[".dropbox.cache"], "old", &Sum { size: 5, logical: 5, ..Sum::default() });
        tree.add(&["a"], "here", &Sum { size: 4096, logical: 3, ..Sum::default() });
        tree.add_up_all();
        let sum = tree.as_in_cloud().sum();
        assert_eq!((sum.size, sum.logical, sum.files, sum.folders, sum.attributes), (10, 10, 2, 1, 0));
    }

    #[test]
    fn counts_a_file_with_two_names_once() {
        let dir = std::env::temp_dir().join(format!("disk-space-monitor-names-{}", std::process::id()));
        fs::create_dir_all(dir.join("a")).unwrap();
        fs::create_dir_all(dir.join("b")).unwrap();
        fs::write(dir.join("a/one"), vec![1u8; 100_000]).unwrap();
        fs::hard_link(dir.join("a/one"), dir.join("b/two")).unwrap();
        fs::write(dir.join("b/other"), vec![1u8; 100_000]).unwrap();
        let (everything, progress) = (Filter::default(), Progress::default());
        let mut tree = read_disk(&dir, &everything, &progress);
        let one = tree.at(&["b".into()]).unwrap().files().find(|f| f.0 == "other").unwrap().1.size;
        assert!(one >= 100_000);
        assert_eq!((tree.sum().size, tree.sum().logical, tree.sum().files), (2 * one, 300_000, 3));
        let names =
            |tree: &Folder| tree.names_of(&["b".into(), "two".into()]).iter().map(|n| n.1.to_string()).collect::<Vec<_>>();
        let mut found = names(&tree);
        found.sort();
        assert_eq!(found, ["one", "two"]);
        // Without the first name the second one counts.
        fs::remove_file(dir.join("a/one")).unwrap();
        let changes = Changes { folders: [dir.join("a")].into(), ..Changes::default() };
        tree.update(&dir, &changes, &everything, &progress);
        assert_eq!((tree.sum().size, names(&tree)), (2 * one, vec!["two".to_string()]));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn leaves_out_what_the_filter_says() {
        let dir = std::env::temp_dir().join(format!("disk-space-monitor-filter-{}", std::process::id()));
        for name in ["films/2020", "films/cache", "work"] {
            fs::create_dir_all(dir.join(name)).unwrap();
        }
        for name in ["films/2020/a.mp4", "films/2020/a.srt", "films/cache/b.mp4", "work/c.mp4"] {
            fs::write(dir.join(name), "x").unwrap();
        }
        let rules = crate::filter::Rules {
            only_folders: dir.join("films").to_string_lossy().into(),
            skip_folders: "cache".into(),
            only_files: "*.mp4".into(),
            ..Default::default()
        };
        let filter = Filter::new(&rules, 0).unwrap();
        let progress = Progress::default();
        let mut tree = read_disk(&dir, &filter, &progress);
        let names = |tree: &Folder| {
            let mut all = Vec::new();
            tree.each(&mut Vec::new(), &mut |above, name, _, _| all.push([above, &[name]].concat().join("/")));
            all.sort();
            all
        };
        assert_eq!(names(&tree), ["films", "films/2020", "films/2020/a.mp4"]);
        // The same after a change.
        fs::write(dir.join("films/2020/d.mp4"), "x").unwrap();
        fs::write(dir.join("work/d.mp4"), "x").unwrap();
        let folders = [dir.clone(), dir.join("films"), dir.join("films").join("2020"), dir.join("work")].into();
        tree.update(&dir, &Changes { folders, ..Changes::default() }, &filter, &progress);
        assert_eq!(names(&tree), ["films", "films/2020", "films/2020/a.mp4", "films/2020/d.mp4"]);
        fs::remove_dir_all(dir).unwrap();
    }
}
