//! Decides when to warn. No I/O, so it can be tested without a disk.
use crate::filter::{Filter, Rules};
use crate::language::{self, number, t};
use jiff::{civil::DateTime, SignedDuration};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A command that the user made for files and folders.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Custom {
    pub name: String,
    /// %p is the full path and %n the name.
    pub line: String,
}

/// All sizes are in GB.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub warn: f64,
    pub critical: f64,
    /// Warn when this much disappears within an hour; 0 = off.
    pub drop: f64,
    /// Warn about cloud storage and network drives below this percentage.
    pub cloud: f64,
    /// How often to ask the cloud accounts, in minutes.
    pub cloud_minutes: f64,
    /// None: as on this computer.
    pub language: Option<String>,
    pub commands: Vec<Custom>,
    /// What is left out while measuring.
    pub filter: Rules,
    /// Start as administrator, when somebody opens the app (Windows).
    pub elevate: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            warn: 50.0,
            critical: 15.0,
            drop: 10.0,
            cloud: 10.0,
            cloud_minutes: 60.0,
            language: None,
            commands: Vec::new(),
            filter: Rules::default(),
            elevate: false,
        }
    }
}

impl Settings {
    pub fn validate(&self) -> Result<(), String> {
        if [self.warn, self.critical, self.drop, self.cloud].iter().any(|v| !v.is_finite() || *v < 0.0) {
            return Err("Enter numbers of 0 or more.".into());
        }
        if self.cloud > 100.0 {
            return Err("The cloud limit is a percentage of at most 100.".into());
        }
        if !(5.0..=1440.0).contains(&self.cloud_minutes) {
            return Err("Cloud accounts can be checked every 5 to 1440 minutes.".into());
        }
        Filter::new(&self.filter, 0)?;
        if self.critical >= self.warn {
            return Err("The urgent limit must be lower than the warning limit.".into());
        }
        if self.language.as_deref().is_some_and(|l| !language::known(l)) {
            return Err("Unknown language.".into());
        }
        Ok(())
    }

    pub fn level(&self, free: f64) -> Level {
        if free < self.critical {
            Level::Critical
        } else if free < self.warn {
            Level::Low
        } else {
            Level::Fine
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    #[default]
    Fine,
    Low,
    Critical,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Fixed,
    /// A USB stick, memory card or external disk.
    Removable,
    Network,
    Cloud,
    /// A phone or a camera: it has no letter.
    #[cfg_attr(not(windows), allow(dead_code))]
    Device,
}

#[derive(Clone, Debug, Serialize)]
pub struct Disk {
    pub id: String,
    pub label: String,
    pub kind: Kind,
    pub free: f64,
    pub total: f64,
}

#[derive(Default)]
struct DiskState {
    level: Level,
    last_alert: Option<DateTime>,
    last_drop_alert: Option<DateTime>,
    samples: Vec<(DateTime, f64)>,
}

#[derive(Default)]
pub struct Monitor {
    disks: HashMap<String, DiskState>,
}

impl Monitor {
    /// Returns the warnings to show now.
    pub fn check(&mut self, now: DateTime, disks: &[Disk], settings: &Settings) -> Vec<String> {
        let mut alerts = Vec::new();
        for disk in disks {
            let state = self.disks.entry(disk.id.clone()).or_default();
            let free = disk.free;
            let level = settings.level(free);
            let older = |time: Option<DateTime>, age| time.is_none_or(|t| now.duration_since(t) > age);

            // Warn on a worse level, and repeat daily while space stays low.
            if level > Level::Fine && (level > state.level || older(state.last_alert, SignedDuration::from_hours(24))) {
                alerts.push(t("{0} has only {1} GB free.", &[&disk.id, &number(free, 1)]));
                state.last_alert = Some(now);
            }
            // A margin of at most 1 GB stops repeated warnings around a limit.
            let limit = if state.level == Level::Critical { settings.critical } else { settings.warn };
            if level >= state.level || free > limit + (limit * 0.1).min(1.0) {
                state.level = level;
            }

            state.samples.retain(|(time, _)| now.duration_since(*time) <= SignedDuration::from_hours(1));
            let peak = state.samples.iter().fold(free, |peak, (_, f)| peak.max(*f));
            state.samples.push((now, free));
            if settings.drop > 0.0 && peak - free >= settings.drop && older(state.last_drop_alert, SignedDuration::from_hours(1))
            {
                alerts.push(t(
                    "{0} lost {1} GB in the past hour; {2} GB left.",
                    &[&disk.id, &number(peak - free, 1), &number(free, 1)],
                ));
                state.last_drop_alert = Some(now);
            }
        }
        alerts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(monitor: &mut Monitor, minute: i64, free: f64) -> usize {
        let start = jiff::civil::date(2026, 1, 1).at(0, 0, 0, 0);
        let disk = Disk { id: "C:".into(), label: String::new(), kind: Kind::Fixed, free, total: 500.0 };
        monitor.check(start + SignedDuration::from_mins(minute), &[disk], &Settings::default()).len()
    }

    #[test]
    fn warns_once_per_level_and_again_after_a_day() {
        let mut m = Monitor::default();
        assert_eq!(run(&mut m, 0, 52.0), 0);
        assert_eq!(run(&mut m, 1, 49.0), 1);
        assert_eq!(run(&mut m, 2, 48.0), 0);
        assert_eq!(run(&mut m, 200, 14.0), 1);
        assert_eq!(run(&mut m, 201, 14.0), 0);
        assert_eq!(run(&mut m, 201 + 24 * 60, 14.0), 1);
    }

    #[test]
    fn does_not_repeat_around_the_limit() {
        let mut m = Monitor::default();
        assert_eq!(run(&mut m, 0, 49.9), 1);
        assert_eq!(run(&mut m, 1, 50.1), 0);
        assert_eq!(run(&mut m, 2, 49.9), 0);
        assert_eq!(run(&mut m, 3, 52.0), 0);
        assert_eq!(run(&mut m, 4, 49.9), 1);
    }

    #[test]
    fn warns_about_a_fast_drop_only() {
        let mut m = Monitor::default();
        assert_eq!(run(&mut m, 0, 200.0), 0);
        assert_eq!(run(&mut m, 30, 189.0), 1);
        assert_eq!(run(&mut m, 31, 188.0), 0);
        let mut slow = Monitor::default();
        assert_eq!(run(&mut slow, 0, 200.0), 0);
        assert_eq!(run(&mut slow, 61, 189.0), 0);
    }

    #[test]
    fn rejects_wrong_settings() {
        assert!(Settings::default().validate().is_ok());
        assert!(Settings { warn: 10.0, ..Settings::default() }.validate().is_err());
        assert!(Settings { drop: -1.0, ..Settings::default() }.validate().is_err());
    }
}
