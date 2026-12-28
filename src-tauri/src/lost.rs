//! Deleted files that may still be on the disk, and copying them to another place. Only reads the disk itself.
use crate::scan::Progress;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

/// A disk, or a file with the content of one.
pub trait Raw: Read + Seek {}
impl<T: Read + Seek> Raw for T {}

/// Clusters that follow each other.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Run {
    /// Which cluster of the file is the first one.
    pub from: u64,
    /// Where it is on the disk; None when it holds only zeros.
    pub at: Option<u64>,
    pub count: u64,
}

#[derive(Debug, PartialEq)]
pub enum Data {
    /// Small enough to be in the table of files itself.
    Here(Vec<u8>),
    Runs {
        runs: Vec<Run>,
        /// In bytes.
        cluster: u64,
        /// Where the first cluster is on the disk.
        start: u64,
        /// After this it is all zeros.
        filled: u64,
        /// How many clusters NTFS compressed together; 0 when it did not.
        unit: u64,
    },
}

/// How likely it is that the content is still there.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Chance {
    Low,
    Medium,
    High,
}

impl Chance {
    pub fn new(clusters: u64, taken: u64) -> Self {
        match taken {
            0 => Self::High,
            n if n < clusters => Self::Medium,
            _ => Self::Low,
        }
    }
}

/// What stood where the file was found, to see whether that changed.
#[derive(Debug)]
pub struct Proof {
    at: u64,
    long: usize,
    hash: u64,
}

impl Proof {
    pub fn new(at: u64, bytes: &[u8]) -> Self {
        Self { at, long: bytes.len(), hash: hash(bytes) }
    }
}

fn hash(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

#[derive(Debug)]
pub struct Lost {
    /// The folders it was in, and its name.
    pub path: Vec<String>,
    pub size: u64,
    pub changed: u32,
    pub chance: Chance,
    pub data: Data,
    pub proof: Proof,
}

/// Reads a part of the disk. A disk only answers questions about whole sectors.
pub fn read_at(disk: &mut impl Raw, at: u64, long: usize) -> Result<Vec<u8>, String> {
    const SECTOR: u64 = 4096;
    let first = at / SECTOR * SECTOR;
    let last = (at + long as u64).div_ceil(SECTOR) * SECTOR;
    let mut room = vec![0; (last - first) as usize];
    disk.seek(SeekFrom::Start(first)).map_err(|e| e.to_string())?;
    let mut have = 0;
    while have < room.len() {
        match disk.read(&mut room[have..]) {
            Ok(0) => break,
            Ok(n) => have += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    let skip = (at - first) as usize;
    if have < skip + long {
        return Err("The disk ends too soon.".into());
    }
    room.truncate(skip + long);
    room.drain(..skip);
    Ok(room)
}

/// The compression of NTFS: blocks of 4 KB, in which a pair says where the same was seen before.
pub fn unpack(packed: &[u8], most: usize) -> Vec<u8> {
    const BLOCK: usize = 4096;
    let mut out: Vec<u8> = Vec::with_capacity(most);
    let mut at = 0;
    while at + 2 <= packed.len() && out.len() < most {
        let head = u16::from_le_bytes([packed[at], packed[at + 1]]);
        if head == 0 {
            break;
        }
        at += 2;
        let end = (at + (head & 0xFFF) as usize + 1).min(packed.len());
        let start = out.len();
        if head & 0x8000 == 0 {
            out.extend(&packed[at..end]);
        } else {
            while at < end {
                let flags = packed[at];
                at += 1;
                for bit in 0..8 {
                    if at >= end || out.len() - start >= BLOCK {
                        break;
                    }
                    if flags >> bit & 1 == 0 {
                        out.push(packed[at]);
                        at += 1;
                        continue;
                    }
                    if at + 2 > end {
                        at = end;
                        break;
                    }
                    let pair = u16::from_le_bytes([packed[at], packed[at + 1]]);
                    at += 2;
                    // The further in the block, the more bits say how far back.
                    let done = out.len() - start;
                    let mut bits = 4;
                    while done > 1 << bits && bits < 12 {
                        bits += 1;
                    }
                    let back = (pair >> (16 - bits)) as usize + 1;
                    let long = (pair & ((1 << (16 - bits)) - 1)) as usize + 3;
                    if back > done {
                        // Damaged: zeros for the rest.
                        out.resize(most, 0);
                        return out;
                    }
                    for _ in 0..long {
                        out.push(out[out.len() - back]);
                    }
                }
            }
        }
        at = end;
        // Every block but the last one is full.
        if out.len() - start < BLOCK && at < packed.len() {
            out.resize(start + BLOCK, 0);
        }
    }
    out.resize(most, 0);
    out
}

/// A name that does not exist yet, and that the system accepts.
fn free_name(folder: &Path, name: &str) -> PathBuf {
    let bad = |c: char| c.is_control() || "<>:\"/\\|?*".contains(c);
    let name: String = name.chars().map(|c| if bad(c) { '_' } else { c }).collect();
    let name = match name.trim_matches(['.', ' ']) {
        "" => "file",
        name => name,
    };
    let (start, end) = match name.rsplit_once('.') {
        Some((start, end)) if !start.is_empty() => (start, format!(".{end}")),
        _ => (name, String::new()),
    };
    let numbered = (2..).map(|n| folder.join(format!("{start} ({n}){end}")));
    std::iter::once(folder.join(name)).chain(numbered).find(|p| !p.exists()).unwrap_or_else(|| folder.join(name))
}

impl Lost {
    /// Copies the content into `folder`, under its old name.
    pub fn save(&self, disk: &mut impl Raw, folder: &Path, progress: &Progress) -> Result<(), String> {
        if hash(&read_at(disk, self.proof.at, self.proof.long)?) != self.proof.hash {
            return Err("The disk changed since. Look for deleted files again.".into());
        }
        let path = free_name(folder, self.path.last().map_or("", String::as_str));
        let mut file = std::fs::File::create_new(&path).map_err(|e| e.to_string())?;
        let result = self.write(disk, &mut file, progress).and_then(|zeros| {
            if zeros {
                // What an SSD does with free space.
                return Err("Only zeros are left: the disk wiped this file.".into());
            }
            Ok(())
        });
        drop(file);
        if result.is_err() {
            let _ = std::fs::remove_file(path);
        }
        result
    }

    /// Says whether there were only zeros.
    fn write(&self, disk: &mut impl Raw, file: &mut std::fs::File, progress: &Progress) -> Result<bool, String> {
        const MOST: u64 = 4 << 20;
        let (runs, cluster, start, filled, unit) = match &self.data {
            Data::Here(bytes) => {
                file.write_all(bytes).map_err(|e| e.to_string())?;
                return Ok(false);
            }
            Data::Runs { runs, cluster, start, filled, unit } => (runs, *cluster, *start, (*filled).min(self.size), *unit),
        };
        let mut zeros = true;
        let mut put = |at: u64, bytes: &[u8]| -> Result<(), String> {
            let long = filled.saturating_sub(at).min(bytes.len() as u64) as usize;
            zeros &= bytes[..long].iter().all(|b| *b == 0);
            file.seek(SeekFrom::Start(at)).map_err(|e| e.to_string())?;
            file.write_all(&bytes[..long]).map_err(|e| e.to_string())?;
            progress.bytes.fetch_add(long as u64, std::sync::atomic::Ordering::Relaxed);
            if progress.goes_on() {
                Ok(())
            } else {
                Err("Cancelled.".into())
            }
        };
        if unit == 0 {
            for run in runs {
                let Some(place) = run.at else { continue };
                let whole = run.count * cluster;
                let mut done = 0;
                while done < whole && run.from * cluster + done < filled {
                    let long = MOST.min(whole - done);
                    let bytes = read_at(disk, start + place * cluster + done, long as usize)?;
                    put(run.from * cluster + done, &bytes)?;
                    done += long;
                }
            }
        } else {
            let place = |c: u64| runs.iter().find(|r| c >= r.from && c < r.from + r.count).and_then(|r| Some(r.at? + c - r.from));
            for first in (0..filled.div_ceil(cluster)).step_by(unit as usize) {
                let places: Vec<u64> = (first..first + unit).map_while(place).collect();
                let mut bytes = Vec::with_capacity((unit * cluster) as usize);
                for p in &places {
                    bytes.extend(read_at(disk, start + p * cluster, cluster as usize)?);
                }
                // A part that takes all its clusters was not worth it.
                if !places.is_empty() && (places.len() as u64) < unit {
                    bytes = unpack(&bytes, (unit * cluster) as usize);
                }
                put(first * cluster, &bytes)?;
            }
        }
        file.set_len(self.size).map_err(|e| e.to_string())?;
        Ok(zeros && self.size > 0)
    }
}

/// Everything that was deleted from a disk, whatever way it keeps its files.
pub fn find(disk: &mut impl Raw, progress: &Progress) -> Result<Vec<Lost>, String> {
    let boot = read_at(disk, 0, 512)?;
    let mut found =
        if &boot[3..11] == b"NTFS    " { crate::ntfs::lost(disk, progress)? } else { crate::fat::lost(disk, &boot, progress)? };
    if !progress.goes_on() {
        return Err("Cancelled.".into());
    }
    found.sort_by_key(|f| std::cmp::Reverse(f.size));
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[link(name = "ntdll")]
    extern "system" {
        fn RtlCompressBuffer(
            way: u16,
            from: *const u8,
            long: u32,
            to: *mut u8,
            room: u32,
            chunk: u32,
            size: *mut u32,
            work: *mut u8,
        ) -> i32;
    }

    /// Windows packs, this unpacks.
    #[test]
    fn unpacks_what_windows_packed() {
        let mut text: Vec<u8> = (0..3000u32).flat_map(|n| format!("line {} of {}; ", n * n % 977, n).into_bytes()).collect();
        text.extend((0..9000u32).map(|n| (n.wrapping_mul(2_654_435_761) >> 13) as u8));
        text.extend([7; 10_000]);
        let (mut packed, mut work, mut size) = (vec![0u8; text.len() * 2], vec![0u8; 1 << 20], 0);
        // SAFETY: every buffer is as long as is said; the work space is larger than what this way asks.
        let answer = unsafe {
            RtlCompressBuffer(
                2,
                text.as_ptr(),
                text.len() as u32,
                packed.as_mut_ptr(),
                packed.len() as u32,
                4096,
                &mut size,
                work.as_mut_ptr(),
            )
        };
        assert_eq!(answer, 0);
        assert!((size as usize) < text.len());
        assert_eq!(unpack(&packed[..size as usize], text.len()), text);
    }

    #[test]
    fn stands_nonsense() {
        assert_eq!(unpack(&[], 4), [0; 4]);
        assert_eq!(unpack(&[0xFF, 0xFF, 0xFF, 1, 2, 3], 8).len(), 8);
    }

    #[test]
    fn reads_any_part() {
        let mut disk = std::io::Cursor::new((0..10_000u32).map(|n| n as u8).collect::<Vec<u8>>());
        assert_eq!(read_at(&mut disk, 4094, 4).unwrap(), [254, 255, 0, 1]);
        assert_eq!(read_at(&mut disk, 9998, 2).unwrap().len(), 2);
        assert!(read_at(&mut disk, 9998, 3).is_err());
    }

    #[test]
    fn gives_a_name_that_works() {
        let folder = std::env::temp_dir().join(format!("disk-space-monitor-lost-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("a.txt"), "").unwrap();
        let name = |n: &str| free_name(&folder, n).file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!([name("a.txt"), name("../b:c.txt"), name(""), name("..")], ["a (2).txt", "_b_c.txt", "file", "file"]);
        std::fs::remove_dir_all(folder).unwrap();
    }
}
