//! Sunrise and sunset, as gnome-settings-daemon calculates them for Night Light.

use chrono::{Datelike, Local, NaiveDate, Offset, TimeZone};
use gio::prelude::*;

use crate::keys::COLOR_SCHEMA;

/// Latitude and longitude in degrees.
pub type Coordinates = (f64, f64);

/// Sunrise and sunset on `date` in hours after local midnight, for a place whose
/// clock is `utc_offset` hours from UTC. `None` while the sun doesn't rise or set.
pub fn hours(date: NaiveDate, utc_offset: f64, (lat, long): Coordinates) -> Option<(f64, f64)> {
    if !(-90.0..=90.0).contains(&lat) || !(-180.0..=180.0).contains(&long) {
        return None;
    }
    let rad = f64::to_radians;
    let deg = f64::to_degrees;
    let days = (date - NaiveDate::from_ymd_opt(1900, 1, 1)?).num_days() as f64 + 2.0;
    let julian_day = days + 2_415_018.5 - utc_offset / 24.0;
    let jc = (julian_day - 2_451_545.0) / 36525.0;
    let mean_long = (280.46646 + jc * (36000.76983 + jc * 0.0003032)) % 360.0;
    let mean_anom = 357.52911 + jc * (35999.05029 - 0.0001537 * jc);
    let eccent = 0.016708634 - jc * (0.000042037 + 0.0000001267 * jc);
    let eq_of_ctr = rad(mean_anom).sin() * (1.914602 - jc * (0.004817 + 0.000014 * jc))
        + rad(2.0 * mean_anom).sin() * (0.019993 - 0.000101 * jc)
        + rad(3.0 * mean_anom).sin() * 0.000289;
    let app_long = mean_long + eq_of_ctr - 0.00569 - 0.00478 * rad(125.04 - 1934.136 * jc).sin();
    let mean_obliq =
        23.0 + (26.0 + (21.448 - jc * (46.815 + jc * (0.00059 - jc * 0.001813))) / 60.0) / 60.0;
    let obliq = mean_obliq + 0.00256 * rad(125.04 - 1934.136 * jc).cos();
    let declin = deg((rad(obliq).sin() * rad(app_long).sin()).asin());
    let y = rad(obliq / 2.0).tan().powi(2);
    let eq_of_time = 4.0
        * deg(y * (2.0 * rad(mean_long)).sin() - 2.0 * eccent * rad(mean_anom).sin()
            + 4.0 * eccent * y * rad(mean_anom).sin() * (2.0 * rad(mean_long)).cos()
            - 0.5 * y * y * (4.0 * rad(mean_long)).sin()
            - 1.25 * eccent * eccent * (2.0 * rad(mean_anom)).sin());
    let ha = deg((rad(90.833).cos() / (rad(lat).cos() * rad(declin).cos())
        - rad(lat).tan() * rad(declin).tan())
    .acos());
    if !ha.is_finite() {
        return None;
    }
    let noon = (720.0 - 4.0 * long - eq_of_time + utc_offset * 60.0) / 1440.0;
    Some(((noon - ha * 4.0 / 1440.0) * 24.0, (noon + ha * 4.0 / 1440.0) * 24.0))
}

/// [`hours`] in the local time zone.
pub fn local_hours(date: NaiveDate, at: Coordinates) -> Option<(f64, f64)> {
    let noon = Local.from_local_datetime(&date.and_hms_opt(12, 0, 0)?).earliest()?;
    let offset = f64::from(noon.offset().fix().local_minus_utc()) / 3600.0;
    hours(date, offset, at)
}

/// Where sunrise and sunset are calculated for: the entered place, or the last
/// one gnome-settings-daemon got from Location Services.
pub fn coordinates(settings: &gio::Settings) -> Option<Coordinates> {
    if settings.string("location") == "manual" {
        return Some((settings.double("latitude"), settings.double("longitude")));
    }
    let schema = gio::SettingsSchemaSource::default()?.lookup(COLOR_SCHEMA, true)?;
    if !schema.has_key("night-light-last-coordinates") {
        return None;
    }
    let (lat, long) = gio::Settings::new(COLOR_SCHEMA)
        .value("night-light-last-coordinates")
        .get::<(f64, f64)>()?;
    ((-90.0..=90.0).contains(&lat) && (-180.0..=180.0).contains(&long)).then_some((lat, long))
}

/// Monday first, as `Weekly` wants them: each weekday's time over the next week.
pub fn week(from: NaiveDate, at: Coordinates, sunset: bool, offset_minutes: i32) -> [Option<f64>; 7] {
    let mut out = [None; 7];
    for d in 0..7 {
        let date = from + chrono::Duration::days(d);
        out[date.weekday().num_days_from_monday() as usize] = local_hours(date, at)
            .map(|(rise, set)| if sunset { set } else { rise } + f64::from(offset_minutes) / 60.0);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn near(hours: f64, h: u32, m: u32, slack_minutes: f64) -> bool {
        (hours * 60.0 - f64::from(h * 60 + m)).abs() <= slack_minutes
    }

    #[test]
    fn london_midsummer() {
        let (rise, set) = hours(date(2026, 6, 21), 1.0, (51.5074, -0.1278)).unwrap();
        assert!(near(rise, 4, 43, 3.0), "sunrise {rise}");
        assert!(near(set, 21, 21, 3.0), "sunset {set}");
    }

    #[test]
    fn equator_at_the_equinox() {
        let (rise, set) = hours(date(2026, 3, 20), 0.0, (0.0, 0.0)).unwrap();
        assert!(near(rise, 6, 5, 10.0), "sunrise {rise}");
        assert!(near(set, 18, 10, 10.0), "sunset {set}");
    }

    #[test]
    fn no_sunset_in_the_polar_summer() {
        assert_eq!(hours(date(2026, 6, 21), 0.0, (80.0, 0.0)), None);
        assert_eq!(hours(date(2026, 6, 21), 0.0, (91.0, 181.0)), None);
    }
}
