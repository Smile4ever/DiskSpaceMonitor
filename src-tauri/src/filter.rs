//! What stays out of the lists: folders and files by name, size or age.
use regex::{RegexSet, RegexSetBuilder};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// As the user filled it in. Every line of a text is one pattern; a number of 0 does nothing.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rules {
    /// The patterns are regular expressions.
    pub regex: bool,
    pub skip_folders: String,
    pub only_folders: String,
    pub skip_files: String,
    pub only_files: String,
    /// In MB.
    pub smaller: f64,
    pub larger: f64,
    /// In days since the last change.
    pub older: f64,
    pub newer: f64,
}

#[derive(Debug)]
struct Patterns {
    /// For the name only.
    names: RegexSet,
    /// For the whole path.
    paths: RegexSet,
}

fn separator(c: char) -> bool {
    c == '/' || (cfg!(windows) && c == '\\')
}

impl Patterns {
    /// None without a single pattern.
    fn new(text: &str, regex: bool, folders: bool) -> Result<Option<Self>, String> {
        let (mut names, mut paths) = (Vec::new(), Vec::new());
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            if regex {
                if folders { &mut paths } else { &mut names }.push(line.to_string());
                continue;
            }
            let line = line.trim_end_matches(separator);
            let mut pattern = String::from("^");
            for c in line.chars() {
                match c {
                    '*' => pattern.push_str(".*"),
                    '?' => pattern.push('.'),
                    c if separator(c) => pattern.push_str(r"[\\/]"),
                    c => pattern.push_str(&regex::escape(c.encode_utf8(&mut [0; 4]))),
                }
            }
            pattern.push('$');
            if line.contains(separator) || (cfg!(windows) && line.ends_with(':')) { &mut paths } else { &mut names }
                .push(pattern);
        }
        if names.is_empty() && paths.is_empty() {
            return Ok(None);
        }
        let build = |list: &[String]| {
            RegexSetBuilder::new(list).case_insensitive(true).dot_matches_new_line(true).build().map_err(|e| {
                // The last line says what is wrong, the ones before draw where.
                let why = e.to_string();
                format!("Invalid filter: {}", why.lines().last().unwrap_or_default().trim_start_matches("error: "))
            })
        };
        Ok(Some(Self { names: build(&names)?, paths: build(&paths)? }))
    }

    fn fit(&self, path: &Path, name: &str) -> bool {
        self.names.is_match(name)
            || (!self.paths.is_empty() && self.paths.is_match(path.to_string_lossy().trim_end_matches(separator)))
    }

    fn fit_folder(&self, path: &Path) -> bool {
        self.fit(path, &path.file_name().unwrap_or_default().to_string_lossy())
    }
}

/// The rules, ready for millions of files.
#[derive(Debug, Default)]
pub struct Filter {
    skip_folders: Option<Patterns>,
    only_folders: Option<Patterns>,
    skip_files: Option<Patterns>,
    only_files: Option<Patterns>,
    smallest: u64,
    /// 0 is no limit, also for the times.
    largest: u64,
    /// In seconds since 1970.
    from: u32,
    until: u32,
}

impl Filter {
    /// `now` in seconds since 1970.
    pub fn new(rules: &Rules, now: i64) -> Result<Self, String> {
        let numbers = [rules.smaller, rules.larger, rules.older, rules.newer];
        if numbers.iter().any(|v| !v.is_finite() || *v < 0.0) {
            return Err("Enter numbers of 0 or more.".into());
        }
        let bytes = |mb: f64| (mb * 1024.0 * 1024.0) as u64;
        let ago = |days: f64| if days > 0.0 { (now as f64 - days * 86400.0).max(1.0) as u32 } else { 0 };
        Ok(Self {
            skip_folders: Patterns::new(&rules.skip_folders, rules.regex, true)?,
            only_folders: Patterns::new(&rules.only_folders, rules.regex, true)?,
            skip_files: Patterns::new(&rules.skip_files, rules.regex, false)?,
            only_files: Patterns::new(&rules.only_files, rules.regex, false)?,
            smallest: bytes(rules.smaller),
            largest: bytes(rules.larger),
            from: ago(rules.older),
            until: ago(rules.newer),
        })
    }

    /// Whether files in this folder count, because of the folder itself or one around it.
    pub fn within(&self, path: &Path) -> bool {
        self.only_folders.as_ref().is_none_or(|p| path.ancestors().any(|a| p.fit_folder(a)))
    }

    /// The same, when it is known for the folder around it.
    pub fn enters(&self, above: bool, path: &Path) -> bool {
        above || self.only_folders.as_ref().is_none_or(|p| p.fit_folder(path))
    }

    pub fn skips_folder(&self, path: &Path) -> bool {
        self.skip_folders.as_ref().is_some_and(|p| p.fit_folder(path))
    }

    pub fn takes(&self, folder: &Path, name: &str, size: u64, changed: u32) -> bool {
        // Without a known time a file has no age.
        let dated = changed > 0;
        size >= self.smallest
            && (self.largest == 0 || size <= self.largest)
            && (self.from == 0 || !dated || changed >= self.from)
            && (self.until == 0 || !dated || changed <= self.until)
            && !(self.skip_files.as_ref().is_some_and(|p| p.fit(&folder.join(name), name)))
            && self.only_files.as_ref().is_none_or(|p| p.fit(&folder.join(name), name))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_700_000_000;

    fn filter(rules: Rules) -> Filter {
        Filter::new(&rules, NOW).unwrap()
    }

    #[test]
    fn leaves_out_names_and_paths() {
        let f = filter(Rules {
            skip_folders: "node_modules\n/data/old*\n".into(),
            skip_files: "*.TMP\n/data/x/a?.txt".into(),
            ..Rules::default()
        });
        for (path, skips) in
            [("/data/x/node_modules", true), ("/data/node_modules2", false), ("/data/older/y", true), ("/other/data/old", false)]
        {
            assert_eq!(f.skips_folder(Path::new(path)), skips, "{path}");
        }
        let takes = |folder: &str, name: &str| f.takes(Path::new(folder), name, 1, 1);
        assert!(!takes("/data", "a.tmp"));
        assert!(!takes("/data/x", "a1.txt"));
        assert!(takes("/data/y", "a1.txt"));
        assert!(takes("/data", "tmp"));
    }

    #[test]
    fn takes_only_what_is_asked() {
        let f = filter(Rules { only_folders: "/data/films".into(), only_files: "*.mp4".into(), ..Rules::default() });
        assert!(!f.within(Path::new("/data")));
        assert!(f.within(Path::new("/data/films/2020")));
        assert!(f.enters(false, Path::new("/data/Films")));
        assert!(f.enters(true, Path::new("/data/films/2020")));
        assert!(f.takes(Path::new("/data/films"), "Trip.MP4", 1, 1));
        assert!(!f.takes(Path::new("/data/films"), "trip.srt", 1, 1));
        let f = filter(Rules { regex: true, only_files: "^a.*[0-9]$".into(), skip_folders: "/x$".into(), ..Rules::default() });
        assert!(f.takes(Path::new("/data"), "ab1", 1, 1) && !f.takes(Path::new("/data"), "b1", 1, 1));
        assert!(f.skips_folder(Path::new("/a/x")) && !f.skips_folder(Path::new("/x/a")));
        assert!(Filter::new(&Rules { regex: true, only_files: "(".into(), ..Rules::default() }, NOW).is_err());
    }

    #[test]
    fn looks_at_size_and_age() {
        let f = filter(Rules { smaller: 1.0, larger: 2.0, older: 10.0, newer: 1.0, ..Rules::default() });
        let day = 86400;
        let takes = |mb: f64, days: i64| f.takes(Path::new("/"), "x", (mb * 1048576.0) as u64, (NOW - days * day) as u32);
        assert!(takes(1.0, 5) && takes(2.0, 9));
        assert!(!takes(0.9, 5) && !takes(2.1, 5) && !takes(1.5, 11) && !takes(1.5, 0));
        // An unknown time is no reason to leave something out.
        assert!(f.takes(Path::new("/"), "x", 1 << 20, 0));
        assert!(Filter::new(&Rules { older: -1.0, ..Rules::default() }, NOW).is_err());
    }
}
