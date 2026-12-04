//! The one-line status shown in the window and through the Background portal.

use chrono::{DateTime, Datelike, Local, NaiveDate};
use gio::prelude::*;

use crate::keys::INTERFACE_SCHEMA;

pub const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    pub running: bool,
    /// Unix time of the next boundary, 0 for none.
    pub next_change: i64,
    pub next_is_start: bool,
    /// The next boundary is Night Light's sunset or sunrise.
    pub next_is_solar: bool,
}

impl Status {
    /// "sunrise tomorrow (07:12)", "21:30 on Friday" and the like.
    fn when(&self, today: NaiveDate, clock_24h: bool) -> Option<String> {
        let at = (self.next_change != 0)
            .then(|| DateTime::from_timestamp(self.next_change, 0))
            .flatten()?
            .with_timezone(&Local);
        let day = match (at.date_naive() - today).num_days() {
            0 => String::new(),
            1 => " tomorrow".into(),
            _ => format!(" on {}", DAYS[at.weekday().num_days_from_monday() as usize]),
        };
        let time = if clock_24h {
            at.format("%H:%M").to_string()
        } else {
            at.format("%-I:%M %p").to_string()
        };
        Some(if self.next_is_solar {
            let sun = if self.next_is_start { "sunset" } else { "sunrise" };
            format!("{sun}{day} ({time})")
        } else {
            format!("{time}{day}")
        })
    }

    /// "until sunrise (07:12)", "starts at 21:30 tomorrow" and the like.
    pub fn detail(&self, today: NaiveDate, clock_24h: bool) -> String {
        let Some(when) = self.when(today, clock_24h) else {
            return if self.running {
                "until turned off".into()
            } else {
                "no scheduled start".into()
            };
        };
        match (self.running, self.next_is_start) {
            (true, false) => format!("until {when}"),
            (false, true) => format!("starts at {when}"),
            (true, true) => format!("next start at {when}"),
            (false, false) => format!("next end at {when}"),
        }
    }

    /// The part of the portal's status line for one mode, if it has one.
    fn brief(&self, name: &str, today: NaiveDate, clock_24h: bool) -> Option<String> {
        let when = self.when(today, clock_24h);
        match (self.running, when) {
            (true, Some(when)) if !self.next_is_start => Some(format!("{name} until {when}")),
            (true, _) => Some(format!("{name} on")),
            (false, Some(when)) if self.next_is_start => Some(format!("{name} at {when}")),
            (false, _) => None,
        }
    }

    /// Whether the text names a day, which goes stale at midnight.
    pub fn names_day(&self, today: NaiveDate) -> bool {
        self.next_change != 0
            && DateTime::from_timestamp(self.next_change, 0)
                .is_some_and(|at| at.with_timezone(&Local).date_naive() != today)
    }
}

/// The portal's status line: running modes first, then the next to start,
/// as many as fit.
pub fn summary(items: &[(&str, Status)], today: NaiveDate, clock_24h: bool) -> String {
    let mut ordered: Vec<&(&str, Status)> = items.iter().collect();
    ordered.sort_by_key(|(_, s)| (!s.running, s.next_change == 0, s.next_change));
    let mut out = String::new();
    for (name, status) in ordered {
        let Some(part) = status.brief(name, today, clock_24h) else {
            continue;
        };
        let joined = if out.is_empty() { part } else { format!("{out} · {part}") };
        if joined.chars().count() > PORTAL_LIMIT {
            break;
        }
        out = joined;
    }
    if out.is_empty() {
        out = if items.is_empty() { "No modes" } else { "Nothing scheduled" }.into();
    }
    out
}

const PORTAL_LIMIT: usize = 96;

/// The host's clock-format setting, if its schema is installed.
pub fn clock_settings() -> Option<gio::Settings> {
    let schema = gio::SettingsSchemaSource::default()?.lookup(INTERFACE_SCHEMA, true)?;
    schema
        .has_key("clock-format")
        .then(|| gio::Settings::new(INTERFACE_SCHEMA))
}

pub fn clock_24h(settings: Option<&gio::Settings>) -> bool {
    settings.is_none_or(|s| s.string("clock-format") != "12h")
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn at(d: u32, h: u32, m: u32) -> i64 {
        Local.with_ymd_and_hms(2026, 11, d, h, m, 0).unwrap().timestamp()
    }

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, 25).unwrap()
    }

    fn status(running: bool, next_change: i64, next_is_start: bool, next_is_solar: bool) -> Status {
        Status {
            running,
            next_change,
            next_is_start,
            next_is_solar,
        }
    }

    #[test]
    fn plain_times() {
        let s = status(false, at(25, 21, 30), true, false);
        assert_eq!(s.detail(today(), true), "starts at 21:30");
        assert_eq!(s.detail(today(), false), "starts at 9:30 PM");
        let s = status(true, at(26, 7, 5), false, false);
        assert_eq!(s.detail(today(), true), "until 07:05 tomorrow");
        assert_eq!(s.detail(today(), false), "until 7:05 AM tomorrow");
    }

    #[test]
    fn solar_times() {
        let s = status(false, at(25, 17, 8), true, true);
        assert_eq!(s.detail(today(), true), "starts at sunset (17:08)");
        let s = status(true, at(26, 7, 12), false, true);
        assert_eq!(s.detail(today(), true), "until sunrise tomorrow (07:12)");
    }

    #[test]
    fn later_days_and_mismatches() {
        let s = status(false, at(27, 21, 0), true, false);
        assert_eq!(s.detail(today(), true), "starts at 21:00 on Friday");
        assert_eq!(status(true, at(25, 21, 0), true, false).detail(today(), true), "next start at 21:00");
        assert_eq!(status(false, at(26, 7, 0), false, false).detail(today(), true), "next end at 07:00 tomorrow");
    }

    #[test]
    fn unscheduled() {
        assert_eq!(status(true, 0, false, false).detail(today(), true), "until turned off");
        assert_eq!(status(false, 0, false, false).detail(today(), true), "no scheduled start");
        assert!(!status(false, 0, false, false).names_day(today()));
    }

    #[test]
    fn names_day() {
        assert!(!status(false, at(25, 21, 0), true, false).names_day(today()));
        assert!(status(false, at(26, 21, 0), true, false).names_day(today()));
    }

    #[test]
    fn summary_lists_running_then_upcoming() {
        let items = [
            ("Bedtime", status(false, at(25, 22, 30), true, false)),
            ("Evening", status(true, at(26, 7, 12), false, true)),
            ("Weekend", status(false, at(26, 9, 0), false, false)),
        ];
        assert_eq!(
            summary(&items, today(), true),
            "Evening until sunrise tomorrow (07:12) · Bedtime at 22:30"
        );
        assert_eq!(summary(&[], today(), true), "No modes");
        assert_eq!(summary(&items[2..], today(), true), "Nothing scheduled");
    }

    #[test]
    fn summary_fits_the_portal_limit() {
        let long = "A mode with a rather long name";
        let items: Vec<_> = (0..5).map(|_| (long, status(true, at(29, 23, 59), false, true))).collect();
        let text = summary(&items, today(), false);
        assert!(text.chars().count() <= PORTAL_LIMIT);
        assert!(text.starts_with(long));
    }
}
