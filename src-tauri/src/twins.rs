//! Finds files with the same content, and can let them share it.
use crate::scan::{Folder, Progress};
use crate::shell;
use rayon::prelude::*;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering::Relaxed;

/// Of a large file first the start and the end: mostly enough to see a difference.
const PART: u64 = 32 * 1024;

type Hash = [u8; 32];

#[derive(Debug, Serialize)]
pub struct Group {
    /// Of one file, in GB.
    pub size: f64,
    /// The start of the hash, for who wants to compare.
    pub hash: String,
    /// From the root of the disk.
    pub files: Vec<Vec<String>>,
}

/// Files that could be the same: as long as another one. Those that are only online are left out,
/// because reading them would download them.
pub fn candidates(folder: &Folder, above: &[String], smallest: u64) -> Vec<(u64, Vec<Vec<String>>)> {
    let mut sizes: HashMap<u64, u32> = HashMap::new();
    let fits = |s: &crate::scan::Sum| s.logical >= smallest.max(1) && !s.online();
    folder.each(&mut Vec::new(), &mut |_, _, folder, sum| {
        if folder.is_none() && fits(&sum) {
            *sizes.entry(sum.logical).or_default() += 1;
        }
    });
    let mut found: HashMap<u64, Vec<Vec<String>>> = HashMap::new();
    folder.each(&mut Vec::new(), &mut |below, name, folder, sum| {
        if folder.is_none() && fits(&sum) && sizes[&sum.logical] > 1 {
            let path = above.iter().cloned().chain(below.iter().copied().chain([name]).map(Into::into)).collect();
            found.entry(sum.logical).or_default().push(path);
        }
    });
    let mut found: Vec<_> = found.into_iter().collect();
    found.sort_by_key(|f| std::cmp::Reverse(f.0));
    found
}

fn hash(file: &mut File, size: u64, whole: bool, progress: &Progress) -> Option<Hash> {
    let mut sha = Sha256::new();
    let mut room = vec![0; if whole { 1 << 20 } else { PART as usize }];
    if whole {
        file.seek(SeekFrom::Start(0)).ok()?;
        loop {
            if progress.cancel.load(Relaxed) {
                return None;
            }
            let n = file.read(&mut room).ok()?;
            if n == 0 {
                break;
            }
            sha.update(&room[..n]);
            progress.bytes.fetch_add(n as u64, Relaxed);
        }
    } else {
        for start in [0, size.saturating_sub(PART)] {
            file.seek(SeekFrom::Start(start)).ok()?;
            let n = file.read(&mut room).ok()?;
            sha.update(&room[..n]);
        }
    }
    Some(sha.finalize().into())
}

fn by<K: std::hash::Hash + Eq, V>(list: Vec<(K, V)>) -> Vec<(K, Vec<V>)> {
    let mut found: HashMap<K, Vec<V>> = HashMap::new();
    list.into_iter().for_each(|(k, v)| found.entry(k).or_default().push(v));
    found.into_iter().filter(|(_, v)| v.len() > 1).collect()
}

/// Reads the candidates. The most room to win first.
pub fn find(root: &Path, candidates: Vec<(u64, Vec<Vec<String>>)>, progress: &Progress) -> Result<Vec<Group>, String> {
    let mut groups: Vec<Group> = candidates
        .into_par_iter()
        .flat_map(|(size, paths)| {
            let mut seen = HashSet::new();
            let mut open = Vec::new();
            for path in paths {
                if progress.cancel.load(Relaxed) {
                    return Vec::new();
                }
                progress.files.fetch_add(1, Relaxed);
                let full = path.iter().fold(root.to_path_buf(), |p, n| p.join(n));
                let Ok(mut file) = File::open(full) else { continue };
                // Two names for one file take no room twice.
                if shell::identity(&file).is_some_and(|i| !seen.insert(i)) {
                    continue;
                }
                if let Some(h) = hash(&mut file, size, false, progress) {
                    open.push((h, path));
                }
            }
            let mut found = Vec::new();
            for (short, paths) in by(open) {
                let same = if size <= PART {
                    vec![(short, paths)]
                } else {
                    let full = |path: &Vec<String>| path.iter().fold(root.to_path_buf(), |p, n| p.join(n));
                    let whole = |path: Vec<String>| Some((hash(&mut File::open(full(&path)).ok()?, size, true, progress)?, path));
                    by(paths.into_iter().filter_map(whole).collect())
                };
                found.extend(same.into_iter().map(|(hash, mut files)| {
                    files.sort();
                    Group {
                        size: size as f64 / crate::scan::GB,
                        hash: hash[..6].iter().map(|b| format!("{b:02x}")).collect(),
                        files,
                    }
                }));
            }
            found
        })
        .collect();
    if progress.cancel.load(Relaxed) {
        return Err("Cancelled.".into());
    }
    let extra = |g: &Group| g.size * (g.files.len() - 1) as f64;
    groups.sort_by(|a, b| extra(b).total_cmp(&extra(a)).then_with(|| a.files.cmp(&b.files)));
    Ok(groups)
}

/// Lets `other` be a second name for `keep`, so that the content is there only once.
pub fn link(keep: &Path, other: &Path) -> Result<(), String> {
    let whole = |path: &Path| {
        let mut file = File::open(path).map_err(|e| e.to_string())?;
        let size = file.metadata().map_err(|e| e.to_string())?.len();
        let identity = shell::identity(&file);
        Ok::<_, String>((size, hash(&mut file, size, true, &Progress::default()), identity))
    };
    // Again: it can be a while ago that they were the same.
    let (a, b) = (whole(keep)?, whole(other)?);
    if a.1.is_none() || (a.0, a.1) != (b.0, b.1) {
        return Err("These files are not the same any more.".into());
    }
    if a.2.is_some() && a.2 == b.2 {
        return Ok(());
    }
    let mut aside = other.as_os_str().to_os_string();
    aside.push(".dsm-link");
    let aside = PathBuf::from(aside);
    std::fs::hard_link(keep, &aside).map_err(|e| e.to_string())?;
    // In one step, so that the file is never gone.
    std::fs::rename(&aside, other).map_err(|e| {
        let _ = std::fs::remove_file(&aside);
        e.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_and_links_twins() {
        let folder = std::env::temp_dir().join(format!("disk-space-monitor-twins-{}", std::process::id()));
        std::fs::create_dir_all(folder.join("a")).unwrap();
        let mut long = vec![7_u8; 200_000];
        for (name, content) in [("one", &long), ("a/two", &long)] {
            std::fs::write(folder.join(name), content).unwrap();
        }
        // The same start, end and length, but not the same.
        long[100_000] = 8;
        std::fs::write(folder.join("three"), &long).unwrap();
        for name in ["s1", "s2"] {
            std::fs::write(folder.join(name), "short").unwrap();
        }
        std::fs::hard_link(folder.join("s1"), folder.join("s3")).unwrap();
        let look = |smallest| {
            let tree = crate::scan::read_disk(&folder, &Default::default(), &Progress::default());
            find(&folder, candidates(&tree, &[], smallest), &Progress::default()).unwrap()
        };
        let found = look(0);
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].files, [vec!["a".to_string(), "two".into()], vec!["one".into()]]);
        assert_eq!(found[1].files.len(), 2);
        assert_eq!(look(1000).len(), 1);

        assert!(link(&folder.join("one"), &folder.join("three")).is_err());
        link(&folder.join("one"), &folder.join("a/two")).unwrap();
        assert_eq!(std::fs::read(folder.join("a/two")).unwrap().len(), 200_000);
        assert!(look(1000).is_empty());
        let stopped = Progress::default();
        stopped.cancel.store(true, Relaxed);
        assert!(find(&folder, Vec::new(), &stopped).is_err());
        std::fs::remove_dir_all(folder).unwrap();
    }
}
