//! The settings and the history on disk.
use crate::monitor::{Disk, Settings};
use jiff::civil::DateTime;
use serde::Serialize;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

const TIME: &str = "%Y-%m-%d %H:%M";

pub struct Store {
    dir: PathBuf,
}

#[derive(Debug, Serialize)]
pub struct Point {
    pub time: DateTime,
    pub free: f64,
}

impl Store {
    pub fn new(dir: &Path) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        Ok(Self { dir: dir.into() })
    }

    /// None on the first run.
    pub fn settings(&self) -> Option<Settings> {
        let text = fs::read_to_string(self.dir.join("settings.json")).ok()?;
        Some(serde_json::from_str(&text).ok().filter(|s: &Settings| s.validate().is_ok()).unwrap_or_default())
    }

    pub fn save_settings(&self, settings: &Settings) -> io::Result<()> {
        // Replace the file in one step, so that a crash cannot leave half of it.
        let new = self.dir.join("settings.json.new");
        fs::write(&new, serde_json::to_string_pretty(settings)?)?;
        fs::rename(new, self.dir.join("settings.json"))
    }

    pub fn append(&self, now: DateTime, disks: &[Disk]) -> io::Result<()> {
        let mut file = OpenOptions::new().create(true).append(true).open(self.dir.join("history.csv"))?;
        let mut rows = String::new();
        if file.metadata()?.len() == 0 {
            rows.push_str("time,disk,free_gb,total_gb\n");
        }
        for d in disks {
            // The disk name is the only free text; a comma in it would shift the columns.
            rows += &format!("{},{},{:.2},{:.2}\n", now.strftime(TIME), d.id.replace(',', "_"), d.free, d.total);
        }
        file.write_all(rows.as_bytes())
    }

    pub fn history(&self, disk: &str, from: DateTime) -> io::Result<Vec<Point>> {
        let file = match File::open(self.dir.join("history.csv")) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            file => file?,
        };
        let disk = disk.replace(',', "_");
        let mut points = Vec::new();
        for line in BufReader::new(file).lines() {
            let line = line?;
            let mut columns = line.split(',');
            let (Some(time), Some(id), Some(free)) = (columns.next(), columns.next(), columns.next()) else { continue };
            if id != disk {
                continue;
            }
            if let (Ok(time), Ok(free)) = (DateTime::strptime(TIME, time), free.parse()) {
                if time >= from {
                    points.push(Point { time, free });
                }
            }
        }
        Ok(points)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_settings_and_history() {
        let dir = std::env::temp_dir().join(format!("disk-space-monitor-test-{}", std::process::id()));
        let store = Store::new(&dir).unwrap();
        assert!(store.settings().is_none());
        let settings = Settings { warn: 80.5, ..Settings::default() };
        store.save_settings(&settings).unwrap();
        store.save_settings(&settings).unwrap();
        assert_eq!(store.settings(), Some(settings));

        let time = |s| DateTime::strptime(TIME, s).unwrap();
        let disk =
            Disk { id: "/mnt/a,b".into(), label: String::new(), kind: crate::monitor::Kind::Fixed, free: 12.345, total: 100.0 };
        store.append(time("2026-01-01 10:00"), std::slice::from_ref(&disk)).unwrap();
        store.append(time("2026-01-02 10:00"), &[disk]).unwrap();
        let points = store.history("/mnt/a,b", time("2026-01-02 00:00")).unwrap();
        assert_eq!(points.len(), 1);
        assert_eq!(points[0].free, 12.35);
        // Files of older versions and the window count on these forms.
        assert!(fs::read_to_string(dir.join("history.csv")).unwrap().contains("\n2026-01-01 10:00,/mnt/a_b,12.35,100.00\n"));
        assert_eq!(serde_json::to_value(points[0].time).unwrap(), "2026-01-02T10:00:00");
        assert!(store.history("C:", time("2026-01-01 00:00")).unwrap().is_empty());
        fs::remove_dir_all(dir).unwrap();
    }
}
