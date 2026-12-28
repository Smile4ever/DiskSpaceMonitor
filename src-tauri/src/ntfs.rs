//! Reads the table of files of an NTFS disk itself. That is much faster than asking folder by folder, and
//! deleted files are still in it. Only an administrator may do this. Nothing is ever written to the disk.
use crate::filter::Filter;
use crate::lost::{read_at, Chance, Data, Lost, Proof, Raw, Run};
use crate::scan::Progress;
use crate::scan::{Folder, ONLINE};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::Ordering::Relaxed;

/// The record of the folder that holds everything.
const ROOT: u64 = 5;
/// The first records are of NTFS itself.
const OWN: u64 = 24;
const BITMAP: u64 = 6;
/// A reference is the number of a record and, above it, how often that record was used.
const NUMBER: u64 = (1 << 48) - 1;
const NOT_NTFS: &str = "This disk does not use NTFS.";
const DAMAGED: &str = "The table of files cannot be read.";
/// From 1601 to 1970, in seconds.
const EPOCH: u64 = 11_644_473_600;

fn u16_at(b: &[u8], at: usize) -> u16 {
    b.get(at..at + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]))
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    b.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from(u32_at(b, at)) | u64::from(u32_at(b, at + 4)) << 32
}
fn seconds(time: u64) -> u32 {
    (time / 10_000_000).checked_sub(EPOCH).and_then(|s| u32::try_from(s).ok()).unwrap_or(0)
}

/// A part of a record.
struct Attribute<'a> {
    kind: u32,
    raw: &'a [u8],
}

impl<'a> Attribute<'a> {
    fn name(&self) -> String {
        let start = u16_at(self.raw, 10) as usize;
        text(self.raw.get(start..start + 2 * self.raw[9] as usize).unwrap_or_default())
    }
    /// The content, when it is in the record itself.
    fn here(&self) -> Option<&'a [u8]> {
        if self.raw[8] != 0 {
            return None;
        }
        let start = u16_at(self.raw, 20) as usize;
        self.raw.get(start..start.checked_add(u32_at(self.raw, 16) as usize)?)
    }
    /// The first cluster of the file that this is about.
    fn from(&self) -> u64 {
        u64_at(self.raw, 16)
    }
    /// How many clusters are compressed together, as a power of two.
    fn unit(&self) -> u16 {
        u16_at(self.raw, 34)
    }
    fn allocated(&self) -> u64 {
        // Only one with holes in it has the second number.
        u64_at(self.raw, if self.unit() != 0 || u16_at(self.raw, 12) & 0x8001 != 0 { 64 } else { 40 })
    }

    fn runs(&self, clusters: u64) -> Option<Vec<Run>> {
        let mut list = self.raw.get(u16_at(self.raw, 32) as usize..)?.iter().copied();
        let (mut from, mut at, mut runs) = (self.from(), 0i64, Vec::new());
        loop {
            let head = list.next().unwrap_or(0);
            if head == 0 {
                return Some(runs);
            }
            let (long, far) = ((head & 15) as u32, (head >> 4) as u32);
            if long == 0 || long > 8 || far > 8 {
                return None;
            }
            let mut number =
                |bytes: u32| -> Option<u64> { (0..bytes).try_fold(0u64, |n, i| Some(n | u64::from(list.next()?) << (8 * i))) };
            let count = number(long)?;
            let step = number(far)?;
            let place = if far == 0 {
                None
            } else {
                let shift = 64 - 8 * far;
                at = at.checked_add((step << shift) as i64 >> shift)?;
                Some(u64::try_from(at).ok()?)
            };
            if count == 0 || place.is_some_and(|p| p.checked_add(count).is_none_or(|end| end > clusters)) {
                return None;
            }
            runs.push(Run { from, at: place, count });
            from = from.checked_add(count)?;
        }
    }
}

fn text(utf16: &[u8]) -> String {
    let letters = utf16.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c));
    char::decode_utf16(letters).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
}

fn attributes(record: &[u8]) -> impl Iterator<Item = Attribute<'_>> {
    let mut at = u16_at(record, 20) as usize;
    let end = (u32_at(record, 24) as usize).min(record.len());
    std::iter::from_fn(move || {
        let kind = u32_at(record, at);
        let long = u32_at(record, at + 4) as usize;
        if at + 24 > end || kind == u32::MAX || long < 24 || at + long > end {
            return None;
        }
        let raw = &record[at..at + long];
        at += long;
        Some(Attribute { kind, raw })
    })
}

/// NTFS keeps the end of every sector apart, to see whether all of a record was written. Puts them back.
fn whole(record: &mut [u8]) -> bool {
    if record.get(..4) != Some(b"FILE") {
        return false;
    }
    let (list, count) = (u16_at(record, 4) as usize, u16_at(record, 6) as usize);
    if count == 0 || (count - 1) * 512 > record.len() || list + 2 * count > record.len() {
        return false;
    }
    let mark = [record[list], record[list + 1]];
    for i in 1..count {
        let end = i * 512 - 2;
        if record[end..end + 2] != mark {
            return false;
        }
        (record[end], record[end + 1]) = (record[list + 2 * i], record[list + 2 * i + 1]);
    }
    true
}

struct Volume<'a, D> {
    disk: &'a mut D,
    /// In bytes.
    cluster: u64,
    record: usize,
    clusters: u64,
    /// Where the table of files is.
    table: Vec<Run>,
    records: u64,
}

impl<'a, D: Raw> Volume<'a, D> {
    fn open(disk: &'a mut D) -> Result<Self, String> {
        let boot = read_at(disk, 0, 512)?;
        if &boot[3..11] != b"NTFS    " {
            return Err(NOT_NTFS.into());
        }
        let sector = u64::from(u16_at(&boot, 11));
        // A number above 128 is a power of two.
        let part = |b: u8| if b > 128 { 1u64.checked_shl(256 - u32::from(b)).unwrap_or(0) } else { u64::from(b) };
        let cluster = sector * part(boot[13]);
        let record = if boot[64] > 128 { part(boot[64]) } else { cluster * part(boot[64]) };
        if !sector.is_power_of_two() || !cluster.is_power_of_two() || cluster > 1 << 21 || !(512..=65536).contains(&record) {
            return Err(DAMAGED.into());
        }
        let clusters = u64_at(&boot, 40) * sector / cluster;
        let mut volume = Self { disk, cluster, record: record as usize, clusters, table: Vec::new(), records: 0 };
        let start = u64_at(&boot, 48).checked_mul(cluster).ok_or(DAMAGED)?;
        let mut first = read_at(volume.disk, start, volume.record)?;
        if !whole(&mut first) {
            return Err(DAMAGED.into());
        }
        let data = attributes(&first).find(|a| a.kind == 0x80 && a.raw[9] == 0 && a.raw[8] != 0).ok_or(DAMAGED)?;
        volume.records = u64_at(data.raw, 48) / record;
        volume.table = data.runs(clusters).ok_or(DAMAGED)?;
        // A table in many parts has a list of the records that say where the rest is.
        if let Some(list) = attributes(&first).find(|a| a.kind == 0x20) {
            let list = match list.here() {
                Some(bytes) => bytes.to_vec(),
                None => volume.bytes(&list.runs(clusters).ok_or(DAMAGED)?, 0, u64_at(list.raw, 48) as usize)?,
            };
            let mut at = 0;
            while at + 26 <= list.len() {
                let (kind, long, from, number) =
                    (u32_at(&list, at), u16_at(&list, at + 4), u64_at(&list, at + 8), u64_at(&list, at + 16) & NUMBER);
                if kind == 0x80 && from > 0 && number != 0 {
                    let record = volume.one(number)?;
                    let part =
                        attributes(&record).find(|a| a.kind == 0x80 && a.raw[8] != 0 && a.from() == from).ok_or(DAMAGED)?;
                    volume.table.extend(part.runs(clusters).ok_or(DAMAGED)?);
                }
                if long == 0 {
                    break;
                }
                at += long as usize;
            }
        }
        volume.table.sort_by_key(|r| r.from);
        Ok(volume)
    }

    /// A part of a file, by the runs it is in.
    fn bytes(&mut self, runs: &[Run], at: u64, long: usize) -> Result<Vec<u8>, String> {
        let (mut out, end) = (Vec::with_capacity(long), at + long as u64);
        let mut at = at;
        while at < end {
            let cluster = at / self.cluster;
            let run = runs.iter().find(|r| cluster >= r.from && cluster < r.from + r.count).ok_or(DAMAGED)?;
            let part = ((run.from + run.count) * self.cluster).min(end) - at;
            match run.at {
                Some(place) => {
                    out.extend(read_at(self.disk, place * self.cluster + at - run.from * self.cluster, part as usize)?)
                }
                None => out.resize(out.len() + part as usize, 0),
            }
            at += part;
        }
        Ok(out)
    }

    fn one(&mut self, number: u64) -> Result<Vec<u8>, String> {
        let table = self.table.clone();
        let mut record = self.bytes(&table, number * self.record as u64, self.record)?;
        if whole(&mut record) {
            Ok(record)
        } else {
            Err(DAMAGED.into())
        }
    }

    /// Where a record is on the disk.
    fn place(&self, number: u64) -> Option<u64> {
        let at = number * self.record as u64;
        let run = self.table.iter().find(|r| at / self.cluster >= r.from && at / self.cluster < r.from + r.count)?;
        Some(run.at? * self.cluster + at - run.from * self.cluster)
    }

    /// Every record that was ever used. `visit` gets it as it was on the disk, and as it is meant.
    fn each(&mut self, progress: &Progress, mut visit: impl FnMut(&Self, u64, &[u8], &[u8])) -> Result<(), String> {
        const AT_ONCE: u64 = 4096;
        let table = self.table.clone();
        for first in (0..self.records).step_by(AT_ONCE as usize) {
            if !progress.goes_on() {
                return Err("Cancelled.".into());
            }
            let count = AT_ONCE.min(self.records - first) as usize;
            let mut all = self.bytes(&table, first * self.record as u64, count * self.record)?;
            let mut before = vec![0; self.record];
            for (i, record) in all.chunks_exact_mut(self.record).enumerate() {
                before.copy_from_slice(record);
                if whole(record) {
                    visit(self, first + i as u64, &before, record);
                }
            }
        }
        Ok(())
    }
}

/// A name of a file: the folder it is in, and the name, unless it is only the short one of DOS.
fn name_of(content: &[u8]) -> Option<(u64, String)> {
    let kind = *content.get(65)?;
    let long = 2 * *content.get(64)? as usize;
    (kind != 2).then(|| Some((u64_at(content, 0), text(content.get(66..66 + long)?))))?
}

/// The attributes as Windows shows them. In the table this one says that a file has extended attributes;
/// elsewhere the same number means that it is only online.
fn shown(attributes: u32) -> u32 {
    attributes & !0x4_0000
}

/// What one record says about a file or folder.
#[derive(Clone, Copy, Default)]
struct Info {
    used: bool,
    folder: bool,
    /// Stands for something elsewhere.
    link: bool,
    again: u16,
    attributes: u32,
    changed: u32,
    size: u64,
    logical: u64,
}

struct Name {
    above: u32,
    again: u16,
    record: u32,
    text: Box<str>,
}

struct Table<'a> {
    infos: Vec<Info>,
    /// In the order of the folder they are in.
    names: Vec<Name>,
    filter: &'a Filter,
}

impl Table<'_> {
    fn read(disk: &mut impl Raw, progress: &Progress) -> Result<(Vec<Info>, Vec<Name>), String> {
        let mut volume = Volume::open(disk)?;
        let mut infos = vec![Info::default(); volume.records as usize];
        let mut names = Vec::new();
        volume.each(progress, |_, number, _, record| {
            let flags = u16_at(record, 22);
            if flags & 1 == 0 {
                return;
            }
            // Something with many parts has more records; they all belong to the first one.
            let first = u64_at(record, 32) & NUMBER;
            let target = if first == 0 { number } else { first };
            let Some(info) = infos.get_mut(target as usize) else { return };
            if first == 0 {
                (info.used, info.folder, info.again) = (true, flags & 2 != 0, u16_at(record, 16));
            }
            for a in attributes(record) {
                match (a.kind, a.here()) {
                    (0x10, Some(content)) => {
                        info.changed = seconds(u64_at(content, 8));
                        info.attributes |= shown(u32_at(content, 32));
                    }
                    (0x30, Some(content)) => {
                        if let Some((above, text)) = name_of(content) {
                            let again = (above >> 48) as u16;
                            names.push(Name { above: (above & NUMBER) as u32, again, record: target as u32, text: text.into() });
                        }
                    }
                    (0x80, content) if a.raw[9] == 0 => match content {
                        Some(content) => {
                            info.logical = content.len() as u64;
                            info.size += info.logical.next_multiple_of(8);
                        }
                        None if a.from() == 0 => {
                            info.logical = u64_at(a.raw, 48);
                            info.size += a.allocated();
                        }
                        None => {}
                    },
                    // Here Windows keeps the content of a program that it compressed.
                    (0x80, None) if a.from() == 0 && a.name() == "WofCompressedData" => info.size += a.allocated(),
                    (0xC0, Some(content)) => info.link |= u32_at(content, 0) & 0x2000_0000 != 0,
                    _ => {}
                }
            }
            if first == 0 && flags & 2 == 0 {
                progress.files.fetch_add(1, Relaxed);
                progress.bytes.fetch_add(info.size, Relaxed);
            }
        })?;
        use rayon::prelude::*;
        names.par_sort_unstable_by_key(|n: &Name| (n.above, n.record));
        Ok((infos, names))
    }

    fn folder(&self, number: u32, name: &str, path: &Path, within: bool, depth: u32) -> Folder {
        use rayon::prelude::*;
        let own = &self.infos[number as usize];
        let mut folder = Folder::new(name, if u64::from(number) == ROOT { 0 } else { own.attributes });
        let from = self.names.partition_point(|n| n.above < number);
        let mut below = Vec::new();
        for n in self.names[from..].iter().take_while(|n| n.above == number) {
            let Some(info) = self.infos.get(n.record as usize) else { continue };
            // The numbers tell whether this folder is still the one that is meant.
            if !info.used || info.link || n.again != own.again || n.record == number || u64::from(n.record) < OWN {
                continue;
            }
            if info.folder {
                below.push(n);
                continue;
            }
            if !within || !self.filter.takes(path, &n.text, info.logical, info.changed) {
                continue;
            }
            let size = if info.attributes & ONLINE == 0 { info.size } else { 0 };
            let id = u64::from(n.record) | u64::from(info.again) << 48;
            folder.put(id, &n.text, size, info.logical, info.changed, info.attributes);
        }
        // In the order in which Windows tells them, so that a file with two names counts at the same one.
        below.sort_by_cached_key(|n| n.text.to_uppercase());
        // Deeper than any real path: a circle.
        if depth < 2000 {
            let read = |n: &&Name| {
                let path = path.join(&*n.text);
                if self.filter.skips_folder(&path) {
                    return None;
                }
                let within = self.filter.enters(within, &path);
                let folder = self.folder(n.record, &n.text, &path, within, depth + 1);
                (within || folder.any()).then_some(folder)
            };
            folder.folders = below.par_iter().filter_map(read).collect();
        }
        folder
    }
}

fn tree(disk: &mut impl Raw, root: &Path, filter: &Filter, progress: &Progress) -> Result<Folder, String> {
    let (infos, names) = Table::read(disk, progress)?;
    if infos.len() as u64 <= OWN {
        return Err(DAMAGED.into());
    }
    let table = Table { infos, names, filter };
    let mut folder = table.folder(ROOT as u32, "", root, filter.within(root), 0);
    folder.mark_names();
    folder.add_up_all();
    Ok(folder)
}

/// Opens a disk such as C:\ to read it directly. Only an administrator may.
pub fn open(root: &Path) -> Result<std::fs::File, String> {
    use std::os::windows::fs::OpenOptionsExt;
    let text = root.to_string_lossy();
    let letter = text.strip_suffix(":\\").filter(|l| l.len() == 1).ok_or(NOT_NTFS)?;
    std::fs::OpenOptions::new().read(true).share_mode(7).open(format!(r"\\.\{letter}:")).map_err(|e| e.to_string())
}

/// Everything on a disk, just as `scan::read_disk` gives it.
pub fn read_disk(root: &Path, filter: &Filter, progress: &Progress) -> Result<Folder, String> {
    tree(&mut open(root)?, root, filter, progress)
}

/// A folder, also one that was deleted.
struct Place {
    used: bool,
    again: u16,
    above: u64,
    name: String,
}

impl Place {
    /// Whether a reference with this number means this folder, before it was deleted.
    fn is(&self, again: u16) -> bool {
        // The number goes up when a record is freed.
        self.again == again || (!self.used && (self.again == again.wrapping_add(1) || (again == u16::MAX && self.again == 1)))
    }
}

/// A deleted file, still without the folders it was in.
struct Found {
    number: u64,
    above: u64,
    name: String,
    size: u64,
    changed: u32,
    proof: Proof,
    data: Option<Data>,
}

/// The folders to something, from the root. Starts with "…" when the way there is gone.
fn way(places: &HashMap<u64, Place>, mut above: u64) -> Vec<String> {
    let mut path = Vec::new();
    while above & NUMBER != ROOT {
        match places.get(&(above & NUMBER)).filter(|p| path.len() < 256 && p.is((above >> 48) as u16)) {
            Some(place) => {
                path.push(place.name.clone());
                above = place.above;
            }
            None => {
                path.push("…".into());
                break;
            }
        }
    }
    path.reverse();
    path
}

/// The recycle bin gives files another name, and keeps the old path in a file next to it.
fn old_path(content: &[u8]) -> Option<Vec<String>> {
    let path = match u64_at(content, 0) {
        1 => text(content.get(24..)?),
        2 => text(content.get(28..)?),
        _ => return None,
    };
    let path = path.split('\0').next()?;
    // Without the letter of the disk.
    let parts: Vec<String> = path.split_once(":\\")?.1.split('\\').map(Into::into).collect();
    parts.iter().all(|p| !p.is_empty()).then_some(parts)
}

pub fn lost(disk: &mut impl Raw, progress: &Progress) -> Result<Vec<Lost>, String> {
    let mut volume = Volume::open(disk)?;
    let mut places: HashMap<u64, Place> = HashMap::new();
    let mut old: HashMap<String, Vec<String>> = HashMap::new();
    let mut found = Vec::new();
    // Runs of files that needed more records, by the first one.
    let mut more: HashMap<u64, Vec<Run>> = HashMap::new();
    let cluster = volume.cluster;
    volume.each(progress, |volume, number, before, record| {
        let flags = u16_at(record, 22);
        let (used, first, again) = (flags & 1 != 0, u64_at(record, 32), u16_at(record, 16));
        if first & NUMBER != 0 {
            if !used {
                let parts = attributes(record).filter(|a| a.kind == 0x80 && a.raw[9] == 0 && a.raw[8] != 0);
                more.entry(first & NUMBER).or_default().extend(parts.filter_map(|a| a.runs(volume.clusters)).flatten());
            }
            return;
        }
        let name = attributes(record).filter(|a| a.kind == 0x30).find_map(|a| name_of(a.here()?));
        let Some((above, name)) = name else { return };
        if flags & 2 != 0 {
            places.insert(number, Place { used, again, above, name });
            return;
        }
        let data = attributes(record).find(|a| a.kind == 0x80 && a.raw[9] == 0);
        if let (Some(end), Some(content)) = (name.strip_prefix("$I"), data.as_ref().and_then(Attribute::here)) {
            if let Some(path) = old_path(content) {
                old.insert(end.into(), path);
            }
        }
        if used || number < OWN {
            return;
        }
        progress.files.fetch_add(1, Relaxed);
        let changed = attributes(record).find(|a| a.kind == 0x10).and_then(|a| a.here()).map_or(0, |c| seconds(u64_at(c, 8)));
        // Compressed by Windows itself, or encrypted: the content alone says nothing.
        let sealed = data.as_ref().is_some_and(|d| u16_at(d.raw, 12) & 0x4000 != 0)
            || attributes(record).any(|a| a.kind == 0x80 && a.raw[9] != 0 && a.name() == "WofCompressedData");
        let (size, data) = match &data {
            _ if sealed => return,
            Some(d) => match d.here() {
                Some(content) => (content.len() as u64, Some(Data::Here(content.to_vec()))),
                None if d.from() == 0 => {
                    let Some(runs) = d.runs(volume.clusters) else { return };
                    let unit = if u16_at(d.raw, 12) & 0xFF != 0 { 1 << d.unit().min(16) } else { 0 };
                    let data = Data::Runs { runs, cluster, start: 0, filled: u64_at(d.raw, 56), unit };
                    (u64_at(d.raw, 48), Some(data))
                }
                None => return,
            },
            None => return,
        };
        if size == 0 || size > volume.clusters * cluster {
            return;
        }
        let Some(at) = volume.place(number) else { return };
        found.push(Found { number, above, name, size, changed, proof: Proof::new(at, before), data });
    })?;

    // Which clusters are in use again: a bit for each.
    let record = volume.one(BITMAP)?;
    let bits = attributes(&record).find(|a| a.kind == 0x80 && a.raw[9] == 0).ok_or(DAMAGED)?;
    let bits = match bits.here() {
        Some(content) => content.to_vec(),
        None => {
            let runs = bits.runs(volume.clusters).ok_or(DAMAGED)?;
            volume.bytes(&runs, 0, u64_at(bits.raw, 48) as usize)?
        }
    };
    let taken = |c: u64| bits.get((c / 8) as usize).is_none_or(|b| b >> (c % 8) & 1 != 0);

    let mut list = Vec::new();
    for mut f in found {
        let mut chance = Chance::High;
        if let Some(Data::Runs { runs, .. }) = &mut f.data {
            runs.extend(more.remove(&f.number).unwrap_or_default());
            runs.sort_by_key(|r| r.from);
            // Without a part of the file there is nothing to put together.
            let end = runs.iter().try_fold(0, |end, r| (r.from == end).then_some(end + r.count));
            if end.is_none_or(|end| end * cluster < f.size) {
                continue;
            }
            let parts = || runs.iter().filter_map(|r| Some((r.at?, r.count)));
            let all: u64 = parts().map(|p| p.1).sum();
            if all == 0 {
                continue;
            }
            chance = Chance::new(all, parts().map(|(at, count)| (at..at + count).filter(|c| taken(*c)).count() as u64).sum());
        }
        let mut path = way(&places, f.above);
        path.push(f.name);
        // The last one: what was thrown away can be a folder with this in it.
        if let Some(i) = path.iter().rposition(|p| p.strip_prefix("$R").is_some_and(|end| old.contains_key(end))) {
            let rest = path.split_off(i + 1);
            path = old[&path[i][2..]].iter().cloned().chain(rest).collect();
        }
        let Some(data) = f.data else { continue };
        list.push(Lost { path, size: f.size, changed: f.changed, chance, data, proof: f.proof });
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn image() -> Option<Vec<u8>> {
        // A small disk to test with; not in the source, because it is of others. See docs/development.md.
        std::fs::read(std::env::var_os("NTFS_IMAGE")?).ok()
    }

    #[test]
    fn reads_runs() {
        // Three clusters at 16, two at 12, and four of zeros.
        let mut raw = vec![0u8; 80];
        raw[8] = 1;
        raw[32] = 64;
        raw[64..73].copy_from_slice(&[0x11, 3, 16, 0x11, 2, 0xFC, 0x01, 4, 0]);
        let runs = Attribute { kind: 0x80, raw: &raw }.runs(100).unwrap();
        let expected = [(0, Some(16), 3), (3, Some(12), 2), (5, None, 4)].map(|(from, at, count)| Run { from, at, count });
        assert_eq!(runs, expected);
        // Beyond the end of the disk.
        assert!(Attribute { kind: 0x80, raw: &raw }.runs(18).is_none());
    }

    #[test]
    fn stands_nonsense() {
        assert!(!whole(&mut [0; 1024]));
        let mut record = [0xFFu8; 1024];
        record[..4].copy_from_slice(b"FILE");
        assert!(!whole(&mut record));
        assert_eq!(attributes(&record).count(), 0);
        assert!(name_of(&[1; 10]).is_none());
    }

    #[test]
    fn finds_the_way() {
        let place = |used, again, above, name: &str| Place { used, again, above, name: name.into() };
        let places: HashMap<u64, Place> =
            [(30, place(true, 2, 5 | 5 << 48, "a")), (31, place(false, 8, 30 | 2 << 48, "b"))].into();
        assert_eq!(way(&places, 31 | 7 << 48), ["a", "b"]);
        // That record is of another folder now.
        assert_eq!(way(&places, 30 | 1 << 48), ["…"]);
        let mut info = vec![0u8; 28];
        info[0] = 2;
        info.extend("C:\\Users\\x\\film.mp4\0".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(old_path(&info).unwrap(), ["Users", "x", "film.mp4"]);
    }

    #[test]
    fn reads_a_whole_disk() {
        let Some(image) = image() else { return };
        let folder = tree(&mut Cursor::new(image), Path::new("X:\\"), &Filter::default(), &Progress::default()).unwrap();
        folder.each(&mut Vec::new(), &mut |above, name, folder, sum| {
            println!(
                "{}{}{name} {} {} {}",
                above.join("/"),
                if folder.is_some() { "[]" } else { "/" },
                sum.logical,
                sum.size,
                sum.changed
            )
        });
        assert!(folder.sum().files > 0);
    }

    #[test]
    fn knows_what_is_only_online() {
        assert_eq!(shown(0x4_0020) & ONLINE, 0);
        assert_ne!(shown(0x40_1020) & ONLINE, 0);
    }

    /// Only reads, and shows numbers but no names. For an administrator: `cargo test reads_this_disk -- --ignored --nocapture`.
    #[test]
    #[ignore = "needs the rights of an administrator"]
    fn reads_this_disk() {
        let root = Path::new("C:\\");
        let start = std::time::Instant::now();
        let sum = read_disk(root, &Filter::default(), &Progress::default()).unwrap().sum();
        println!("table: {} files, {} bytes on disk, {:?}", sum.files, sum.size, start.elapsed());
        let start = std::time::Instant::now();
        let read = || crate::scan::read_disk(root, &Filter::default(), &Progress::default()).sum();
        let plain = crate::scan::pool(4).unwrap().install(read);
        println!("folder by folder: {} files, {} bytes on disk, {:?}", plain.files, plain.size, start.elapsed());
        // The table also has what even an administrator may not open, such as shadow copies.
        assert!(sum.files > 10_000 && sum.files.abs_diff(plain.files) < plain.files / 100);
        assert!(sum.size > plain.size / 100 * 99);
        let start = std::time::Instant::now();
        let found = crate::lost::find(&mut open(root).unwrap(), &Progress::default()).unwrap();
        println!("deleted: {} files, {:?}", found.len(), start.elapsed());
        let copies = crate::shadows::list(root).unwrap();
        println!("shadow copies: {}, {} bytes", copies.list.len(), copies.used);
    }

    /// With an image on which files were marked as deleted.
    #[test]
    fn finds_deleted_files() {
        let Some(image) = std::env::var_os("NTFS_DELETED").and_then(|p| std::fs::read(p).ok()) else { return };
        let mut disk = Cursor::new(image);
        let found = crate::lost::find(&mut disk, &Progress::default()).unwrap();
        let folder = std::env::temp_dir().join(format!("disk-space-monitor-ntfs-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        for f in found.iter().take(12) {
            println!("{:?} {} {:?} {:?}", f.path, f.size, f.chance, f.save(&mut disk, &folder, &Progress::default()));
        }
        println!("{} files", found.len());
        std::fs::remove_dir_all(folder).unwrap();
        assert!(!found.is_empty());
    }
}
