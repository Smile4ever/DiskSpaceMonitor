//! Deleted files on disks with FAT or exFAT, such as USB sticks and memory cards.
//! Those forget which clusters belonged to a file, so this counts on files that lie in one piece.
use crate::lost::{read_at, Chance, Data, Lost, Proof, Raw, Run};
use crate::scan::Progress;
use jiff::{civil, tz::TimeZone};
use std::collections::HashSet;
use std::sync::atomic::Ordering::Relaxed;

const ENTRY: usize = 32;
/// No real folder is larger, and none is deeper.
const LARGEST: u64 = 32 << 20;
const DEEPEST: usize = 128;

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}
fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from(u32_at(b, at)) | u64::from(u32_at(b, at + 4)) << 32
}

/// The clock of DOS, in the time of this place.
fn time(date: u16, time: u16) -> u32 {
    let part = |value: u16, bits: u16| (value & bits) as i8;
    let (year, month, day) = (1980 + (date >> 9) as i16, part(date >> 5, 15), part(date, 31));
    civil::DateTime::new(year, month, day, part(time >> 11, 31), part(time >> 5, 63), part(time, 31) * 2, 0)
        .and_then(|t| t.to_zoned_datetime(TimeZone::system()))
        .ok()
        .and_then(|t| u32::try_from(t.timestamp().as_second()).ok())
        .unwrap_or(0)
}

struct Disk<'a, D> {
    disk: &'a mut D,
    extended: bool,
    cluster: u64,
    /// Where cluster 2 is: the first one with content.
    start: u64,
    /// One more than the last cluster.
    end: u32,
    /// What comes after each cluster; 0 when it is free.
    next: Vec<u32>,
    /// Of exFAT: a bit for each cluster that is in use.
    bits: Vec<u8>,
    found: Vec<Lost>,
    seen: HashSet<u32>,
}

/// Where a part of a folder is on the disk, and what is there.
type Part = (u64, Vec<u8>);

/// Something in a folder.
struct Entry {
    deleted: bool,
    folder: bool,
    name: String,
    first: u32,
    size: u64,
    /// How much of it was written.
    filled: u64,
    changed: u32,
    /// Its clusters follow each other, so the table says nothing about them.
    in_one: bool,
    proof: Proof,
}

impl<D: Raw> Disk<'_, D> {
    fn place(&self, cluster: u32) -> u64 {
        self.start + u64::from(cluster - 2) * self.cluster
    }

    fn taken(&self, cluster: u32) -> bool {
        if self.extended {
            let i = cluster as usize - 2;
            self.bits.get(i / 8).is_none_or(|b| b >> (i % 8) & 1 != 0)
        } else {
            self.next.get(cluster as usize).is_none_or(|n| *n != 0)
        }
    }

    /// The clusters of a file or folder that is still there.
    fn chain(&self, first: u32, in_one: bool, size: u64) -> Vec<u32> {
        let most = (if size > 0 { size } else { LARGEST }).div_ceil(self.cluster) as usize;
        let step = |c: &u32| if in_one { Some(c + 1) } else { self.next.get(*c as usize).copied() };
        let fits = |c: &u32| (2..self.end).contains(c);
        std::iter::successors(Some(first).filter(fits), |c| step(c).filter(fits)).take(most).collect()
    }

    fn parts(&mut self, clusters: &[u32]) -> Result<Vec<Part>, String> {
        let long = self.cluster as usize;
        clusters
            .iter()
            .map(|c| self.place(*c))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|at| Ok((at, read_at(self.disk, at, long)?)))
            .collect()
    }

    fn folder(&mut self, parts: &[Part], path: &mut Vec<String>, gone: bool, progress: &Progress) -> Result<(), String> {
        let entries = if self.extended { extended(parts) } else { plain(parts) };
        for e in entries {
            if !progress.goes_on() {
                return Err("Cancelled.".into());
            }
            let deleted = e.deleted || gone;
            if !(2..self.end).contains(&e.first) {
                continue;
            }
            if e.folder {
                if path.len() >= DEEPEST || !self.seen.insert(e.first) {
                    continue;
                }
                // Of a deleted folder only the first part is sure, and only when nothing else is there now.
                let clusters = if deleted { vec![e.first] } else { self.chain(e.first, e.in_one, e.size) };
                if deleted && self.taken(e.first) {
                    continue;
                }
                let below = self.parts(&clusters)?;
                path.push(e.name);
                self.folder(&below, path, deleted, progress)?;
                path.pop();
                continue;
            }
            if !deleted || e.size == 0 {
                continue;
            }
            let count = e.size.div_ceil(self.cluster);
            if u64::from(e.first) + count > u64::from(self.end) {
                continue;
            }
            progress.files.fetch_add(1, Relaxed);
            let taken = (e.first..e.first + count as u32).filter(|c| self.taken(*c)).count() as u64;
            let mut chance = Chance::new(count, taken);
            // Windows wipes half of the number of the first cluster on a large disk.
            if !self.extended && self.end > 65536 && e.first < 65536 && chance == Chance::High {
                chance = Chance::Medium;
            }
            let runs = vec![Run { from: 0, at: Some(u64::from(e.first) - 2), count }];
            let data = Data::Runs { runs, cluster: self.cluster, start: self.start, filled: e.filled.min(e.size), unit: 0 };
            let path = path.iter().cloned().chain([e.name]).collect();
            self.found.push(Lost { path, size: e.size, changed: e.changed, chance, data, proof: e.proof });
        }
        Ok(())
    }
}

/// All entries of 32 bytes, with their place on the disk.
fn each(parts: &[Part]) -> impl Iterator<Item = (u64, &[u8])> {
    parts.iter().flat_map(|(at, bytes)| {
        bytes.as_chunks::<ENTRY>().0.iter().enumerate().map(move |(i, e)| (at + (i * ENTRY) as u64, &e[..]))
    })
}

fn plain(parts: &[Part]) -> Vec<Entry> {
    let (mut list, mut long) = (Vec::new(), Vec::<u16>::new());
    for (at, e) in each(parts) {
        let (first, attributes) = (e[0], e[11]);
        if first == 0 {
            break;
        }
        if attributes & 0x3F == 0x0F {
            // A part of a long name; the last part comes first.
            let part = [&e[1..11], &e[14..26], &e[28..32]].concat();
            let part = part.chunks(2).map(|c| u16_at(c, 0)).take_while(|c| *c != 0 && *c != 0xFFFF);
            long = part.chain(std::mem::take(&mut long)).collect();
            continue;
        }
        let known = String::from_utf16_lossy(&std::mem::take(&mut long));
        // The name of the disk, or the folder itself and the one above it.
        if attributes & 8 != 0 || first == b'.' {
            continue;
        }
        let deleted = first == 0xE5;
        let short = |b: &[u8]| b.iter().map(|c| *c as char).collect::<String>().trim_end().to_string();
        let mut start = short(&e[..8]);
        if deleted {
            // The first letter is gone.
            start = format!("_{}", start.chars().skip(1).collect::<String>());
        }
        let end = short(&e[8..11]);
        let name = if !known.is_empty() {
            known
        } else if end.is_empty() {
            start
        } else {
            format!("{start}.{end}")
        };
        let size = u64::from(u32_at(e, 28));
        list.push(Entry {
            deleted,
            folder: attributes & 16 != 0,
            name,
            first: u32::from(u16_at(e, 20)) << 16 | u32::from(u16_at(e, 26)),
            size,
            filled: size,
            changed: time(u16_at(e, 24), u16_at(e, 22)),
            in_one: false,
            proof: Proof::new(at, e),
        });
    }
    list
}

fn extended(parts: &[Part]) -> Vec<Entry> {
    let mut list = Vec::new();
    let all: Vec<(u64, &[u8])> = each(parts).take_while(|(_, e)| e[0] != 0).collect();
    let mut i = 0;
    while i < all.len() {
        let (at, file) = all[i];
        i += 1;
        // The highest bit says that it is in use.
        if file[0] & 0x7F != 0x05 {
            continue;
        }
        let used = file[0] & 0x80;
        let more = (file[1] as usize).min(all.len() - i);
        let rest: Vec<&[u8]> = all[i..i + more].iter().map(|e| e.1).take_while(|e| e[0] & 0x80 == used).collect();
        let Some(stream) = rest.first().filter(|e| e[0] & 0x7F == 0x40) else { continue };
        let letters = rest.iter().skip(1).filter(|e| e[0] & 0x7F == 0x41).flat_map(|e| e[2..].chunks(2).map(|c| u16_at(c, 0)));
        let letters: Vec<u16> = letters.take(stream[3] as usize).collect();
        let changed = u32_at(file, 12);
        list.push(Entry {
            deleted: used == 0,
            folder: u16_at(file, 4) & 16 != 0,
            name: String::from_utf16_lossy(&letters),
            first: u32_at(stream, 20),
            size: u64_at(stream, 24),
            filled: u64_at(stream, 8),
            changed: time((changed >> 16) as u16, changed as u16),
            in_one: stream[1] & 2 != 0,
            proof: Proof::new(at, file),
        });
        i += rest.len();
    }
    list
}

const UNKNOWN: &str = "Deleted files can only be found on disks with NTFS, FAT or exFAT.";

pub fn lost(disk: &mut impl Raw, boot: &[u8], progress: &Progress) -> Result<Vec<Lost>, String> {
    let extended = &boot[3..11] == b"EXFAT   ";
    // The size of a sector and of a cluster, how many clusters, and where everything is, in sectors.
    let (sector, cluster, count, table, table_long, start, root) = if extended {
        let sector = 1u64.checked_shl(boot[108].into()).unwrap_or(0);
        let cluster = sector.checked_shl(boot[109].into()).unwrap_or(0);
        let at = |i| u64::from(u32_at(boot, i));
        (sector, cluster, at(92), at(80), at(84), at(88), u32_at(boot, 96))
    } else {
        let at = |i| u64::from(u16_at(boot, i));
        let sector = at(11);
        let cluster = sector * u64::from(boot[13]);
        let long = if at(22) != 0 { at(22) } else { u32_at(boot, 36).into() };
        let first = at(14) + u64::from(boot[16]) * long;
        let start = first + (at(17) * ENTRY as u64).div_ceil(sector.max(1));
        let all = if at(19) != 0 { at(19) } else { u32_at(boot, 32).into() };
        let count = all.saturating_sub(start) / u64::from(boot[13].max(1));
        (sector, cluster, count, at(14), long, start, u32_at(boot, 44))
    };
    let right = sector.is_power_of_two() && (512..=4096).contains(&sector) && cluster.is_power_of_two() && cluster <= 32 << 20;
    if !right || count == 0 || count > 0x0FFF_FFF5 || u16_at(boot, 510) != 0xAA55 {
        return Err(UNKNOWN.into());
    }
    let end = count as u32 + 2;
    let bits = if extended {
        32
    } else {
        match count {
            0..4085 => 12,
            4085..65525 => 16,
            _ => 32,
        }
    };
    let long = (u64::from(end) * bits).div_ceil(8).min(table_long * sector) as usize;
    let bytes = read_at(disk, table * sector, long)?;
    let next: Vec<u32> = match bits {
        12 => (0..long * 2 / 3)
            .map(|i| {
                let two = u16::from(bytes[i * 3 / 2]) | u16::from(*bytes.get(i * 3 / 2 + 1).unwrap_or(&0)) << 8;
                u32::from(if i % 2 == 0 { two & 0xFFF } else { two >> 4 })
            })
            .collect(),
        16 => bytes.as_chunks::<2>().0.iter().map(|c| u16_at(c, 0).into()).collect(),
        _ => bytes.as_chunks::<4>().0.iter().map(|c| u32_at(c, 0) & if extended { u32::MAX } else { 0x0FFF_FFFF }).collect(),
    };
    let mut disk = Disk {
        disk,
        extended,
        cluster,
        start: start * sector,
        end,
        next,
        bits: Vec::new(),
        found: Vec::new(),
        seen: HashSet::new(),
    };
    let top = if bits == 32 {
        disk.seen.insert(root);
        let clusters = disk.chain(root, false, 0);
        disk.parts(&clusters)?
    } else {
        // Here the first folder has a place of its own.
        let (at, long) = (u64::from(u16_at(boot, 14)) + u64::from(boot[16]) * table_long, usize::from(u16_at(boot, 17)) * ENTRY);
        vec![(at * sector, read_at(disk.disk, at * sector, long)?)]
    };
    if extended {
        let entry = each(&top).map(|e| e.1).find(|e| e[0] == 0x81).ok_or(UNKNOWN)?;
        let clusters = disk.chain(u32_at(entry, 20), true, u64_at(entry, 24).min(1 << 29));
        disk.bits = disk.parts(&clusters)?.into_iter().flat_map(|p| p.1).collect();
    }
    disk.folder(&top, &mut Vec::new(), false, progress)?;
    Ok(disk.found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn put(disk: &mut [u8], at: usize, bytes: &[u8]) {
        disk[at..at + bytes.len()].copy_from_slice(bytes);
    }

    fn entry(name: &[u8; 11], attributes: u8, first: u16, size: u32) -> [u8; 32] {
        let mut e = [0; 32];
        put(&mut e, 0, name);
        e[11] = attributes;
        put(&mut e, 22, &(12u16 << 11 | 30 << 5).to_le_bytes());
        put(&mut e, 24, &(44u16 << 9 | 5 << 5 | 17).to_le_bytes());
        put(&mut e, 26, &first.to_le_bytes());
        put(&mut e, 28, &size.to_le_bytes());
        e
    }

    fn long_name(name: &str) -> [u8; 32] {
        let mut e = [0xFF; 32];
        let letters: Vec<u8> = name.encode_utf16().chain([0]).chain([0xFFFF; 13]).take(13).flat_map(u16::to_le_bytes).collect();
        (e[0], e[11], e[12], e[13]) = (0xE5, 0x0F, 0, 0);
        put(&mut e, 1, &letters[..10]);
        put(&mut e, 14, &letters[10..22]);
        put(&mut e, 28, &letters[22..]);
        e
    }

    fn names(found: &[Lost]) -> Vec<(String, Chance)> {
        found.iter().map(|f| (f.path.join("/"), f.chance)).collect()
    }

    /// Two deleted files, one of them in a folder, on a disk of 5000 clusters.
    #[test]
    fn finds_deleted_files_on_fat() {
        let mut disk = vec![0u8; 5100 * 512];
        put(&mut disk, 11, &512u16.to_le_bytes());
        disk[13] = 1;
        put(&mut disk, 14, &1u16.to_le_bytes());
        disk[16] = 1;
        put(&mut disk, 17, &16u16.to_le_bytes());
        put(&mut disk, 19, &5100u16.to_le_bytes());
        put(&mut disk, 22, &20u16.to_le_bytes());
        put(&mut disk, 510, &[0x55, 0xAA]);
        let (root, start) = (21 * 512, 22 * 512);
        let cluster = |c: usize| start + (c - 2) * 512;
        // The folder in cluster 2 and a file in cluster 3 are in use.
        put(&mut disk, 512 + 4, &[0xFF, 0xFF, 0xFF, 0xFF]);
        put(&mut disk, root, &entry(b"FILMS      ", 0x10, 2, 0));
        put(&mut disk, root + 32, &entry(b"\xE5NE     TXT", 0x20, 3, 1000));
        let mut long = entry(b"\xE5OLIDA~1TXT", 0x20, 5, 700);
        put(&mut disk, cluster(2), &long_name("Holiday é.txt"));
        put(&mut disk, cluster(2) + 32, &long);
        put(&mut disk, cluster(5), &[b'x'; 700]);
        let found = crate::lost::find(&mut Cursor::new(&mut disk[..]), &Progress::default()).unwrap();
        assert_eq!(names(&found), [("_NE.TXT".into(), Chance::Medium), ("FILMS/Holiday é.txt".into(), Chance::High)]);
        assert_eq!(
            jiff::Timestamp::from_second(found[1].changed.into())
                .unwrap()
                .to_zoned_datetime(TimeZone::system())
                .strftime("%F %R")
                .to_string(),
            "2024-05-17 12:30"
        );

        let folder = std::env::temp_dir().join(format!("disk-space-monitor-fat-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        found[1].save(&mut Cursor::new(&mut disk[..]), &folder, &Progress::default()).unwrap();
        assert_eq!(std::fs::read(folder.join("Holiday é.txt")).unwrap(), [b'x'; 700]);
        // Nothing but zeros is no file, and what changed since is another one.
        assert!(found[0]
            .save(&mut Cursor::new(&mut disk[..]), &folder, &Progress::default())
            .unwrap_err()
            .starts_with("Only zeros"));
        long[28] = 1;
        put(&mut disk, cluster(2) + 32, &long);
        assert!(found[1]
            .save(&mut Cursor::new(&mut disk[..]), &folder, &Progress::default())
            .unwrap_err()
            .starts_with("The disk changed"));
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn finds_deleted_files_on_exfat() {
        let mut disk = vec![0u8; 256 * 512];
        put(&mut disk, 3, b"EXFAT   ");
        for (at, value) in [(80, 8u32), (84, 8), (88, 24), (92, 200), (96, 3)] {
            put(&mut disk, at, &value.to_le_bytes());
        }
        (disk[108], disk[109]) = (9, 0);
        put(&mut disk, 510, &[0x55, 0xAA]);
        let cluster = |c: usize| 24 * 512 + (c - 2) * 512;
        // The bits are in cluster 2, the root in 3; both in use.
        put(&mut disk, 8 * 512 + 8, &[0xFF; 8]);
        put(&mut disk, cluster(2), &[0b11]);
        let mut bits = [0; 32];
        bits[0] = 0x81;
        put(&mut bits, 20, &2u32.to_le_bytes());
        put(&mut bits, 24, &25u64.to_le_bytes());
        let mut file = [0; 32];
        (file[0], file[1], file[4]) = (0x05, 2, 0x20);
        let mut stream = [0; 32];
        (stream[0], stream[1], stream[3]) = (0x40, 3, 5);
        put(&mut stream, 8, &600u64.to_le_bytes());
        put(&mut stream, 20, &10u32.to_le_bytes());
        put(&mut stream, 24, &600u64.to_le_bytes());
        let mut name = [0; 32];
        name[0] = 0x41;
        put(&mut name, 2, &"a.jpg".encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>());
        for (i, e) in [bits, file, stream, name].iter().enumerate() {
            put(&mut disk, cluster(3) + i * 32, e);
        }
        put(&mut disk, cluster(10), &[9; 600]);
        let found = crate::lost::find(&mut Cursor::new(&mut disk[..]), &Progress::default()).unwrap();
        assert_eq!(names(&found), [("a.jpg".into(), Chance::High)]);
        let folder = std::env::temp_dir().join(format!("disk-space-monitor-exfat-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        found[0].save(&mut Cursor::new(&mut disk[..]), &folder, &Progress::default()).unwrap();
        assert_eq!(std::fs::read(folder.join("a.jpg")).unwrap(), [9; 600]);
        std::fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn stands_a_strange_disk() {
        let find = |disk: Vec<u8>| crate::lost::find(&mut Cursor::new(disk), &Progress::default());
        assert!(find(vec![0; 8192]).is_err());
        assert!(find(vec![0xFF; 8192]).is_err());
    }
}
