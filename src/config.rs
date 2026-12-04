use chrono::NaiveTime;
use gio::prelude::*;

use crate::keys::HostKey;

pub const APP_ID: &str = "net.dunevent.NightManager";
pub const DAEMON_BUS_NAME: &str = "net.dunevent.NightManager.Daemon";
pub const DAEMON_OBJECT_PATH: &str = "/net/dunevent/NightManager/Daemon";
pub const DAEMON_INTERFACE: &str = "net.dunevent.NightManager.Daemon";
pub const MODE_SCHEMA: &str = "net.dunevent.NightManager.Mode";
/// The mode made from the schedule of versions before 0.2.0.
pub const MIGRATED_ID: &str = "night";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Picture {
    /// A `file://` URI.
    Image(String),
    Blank,
}

impl Picture {
    fn uri(&self) -> &str {
        match self {
            Picture::Image(uri) => uri,
            Picture::Blank => "",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeedbackProfile {
    Full,
    Quiet,
    Silent,
}

impl FeedbackProfile {
    pub const ALL: [FeedbackProfile; 3] = [Self::Full, Self::Quiet, Self::Silent];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Quiet => "quiet",
            Self::Silent => "silent",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "full" => Some(Self::Full),
            "quiet" => Some(Self::Quiet),
            "silent" => Some(Self::Silent),
            _ => None,
        }
    }

    fn bit(self) -> u8 {
        match self {
            Self::Full => 1,
            Self::Quiet => 2,
            Self::Silent => 4,
        }
    }
}

/// The feedback profiles that count as "night" for the manual trigger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FeedbackSet(u8);

impl FeedbackSet {
    pub const OFF: FeedbackSet = FeedbackSet(0);

    /// The trigger choices offered in the UI, in display order.
    pub const CHOICES: [(FeedbackSet, &'static str); 6] = [
        (FeedbackSet(1), "Full"),
        (FeedbackSet(2), "Quiet"),
        (FeedbackSet(4), "Silent"),
        (FeedbackSet(6), "Not Full"),
        (FeedbackSet(5), "Not Quiet"),
        (FeedbackSet(3), "Not Silent"),
    ];

    pub fn is_off(self) -> bool {
        self.0 == 0
    }

    pub fn contains(self, profile: FeedbackProfile) -> bool {
        self.0 & profile.bit() != 0
    }

    pub fn from_strs<'a>(items: impl IntoIterator<Item = &'a str>) -> Self {
        FeedbackSet(
            items
                .into_iter()
                .filter_map(FeedbackProfile::parse)
                .fold(0, |acc, p| acc | p.bit()),
        )
    }

    pub fn to_strs(self) -> Vec<&'static str> {
        FeedbackProfile::ALL
            .into_iter()
            .filter(|p| self.contains(*p))
            .map(FeedbackProfile::as_str)
            .collect()
    }

    /// A trigger that excludes the night feedback level could start night mode but
    /// never end it from the toggle, since NightManager's own write leaves the group.
    pub fn compatible_with(self, night_level: Option<FeedbackProfile>) -> bool {
        match night_level {
            Some(level) => self.contains(level),
            None => true,
        }
    }
}

/// What a mode's start or end follows.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum EdgeSource {
    #[default]
    Time,
    /// Sunset for the start, sunrise for the end.
    Sun,
    NightLight,
}

impl EdgeSource {
    fn parse(s: &str) -> EdgeSource {
        match s {
            "sunset" | "sunrise" => EdgeSource::Sun,
            "night-light" => EdgeSource::NightLight,
            _ => EdgeSource::Time,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScreenOffMode {
    #[default]
    WakeBriefly,
    WaitForScreen,
}

/// One mode: when it runs, what it changes and what triggers it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Config {
    pub id: String,
    pub name: String,
    pub night_light: bool,
    pub ambient_light: bool,
    pub dark_style: bool,
    pub gtk_theme: Option<String>,
    pub accent_color: Option<String>,
    pub icon_theme: Option<String>,
    pub feedback_level: Option<FeedbackProfile>,
    pub wallpaper: Option<Picture>,
    pub lock_screen: Option<Picture>,
    pub start_source: EdgeSource,
    pub start_offset: i32,
    pub end_source: EdgeSource,
    pub end_offset: i32,
    /// Monday first. `None` is a day without that boundary.
    pub evening: [Option<NaiveTime>; 7],
    pub morning: [Option<NaiveTime>; 7],
    pub trigger_dark_style: bool,
    pub trigger_night_light: bool,
    pub trigger_feedback: FeedbackSet,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct AppConfig {
    /// In display order.
    pub modes: Vec<Config>,
    pub screen_off_mode: ScreenOffMode,
    pub manual_location: Option<(f64, f64)>,
}

impl AppConfig {
    pub fn load(settings: &gio::Settings) -> AppConfig {
        AppConfig {
            modes: settings
                .strv("modes")
                .iter()
                .map(|id| Config::load(id.as_str(), &mode_settings(id.as_str())))
                .collect(),
            screen_off_mode: match settings.string("screen-off-mode").as_str() {
                "wait" => ScreenOffMode::WaitForScreen,
                _ => ScreenOffMode::WakeBriefly,
            },
            manual_location: (settings.string("location") == "manual")
                .then(|| (settings.double("latitude"), settings.double("longitude"))),
        }
    }

    pub fn mode(&self, id: &str) -> Option<&Config> {
        self.modes.iter().find(|c| c.id == id)
    }
}

pub fn mode_settings(id: &str) -> gio::Settings {
    gio::Settings::with_path(MODE_SCHEMA, &format!("/net/dunevent/NightManager/modes/{id}/"))
}

/// A new mode ID: dconf path elements allow only some characters.
pub fn new_mode_id() -> String {
    glib::uuid_string_random().replace('-', "")
}

/// Moves the single schedule of versions before 0.2.0 into the mode list.
pub fn migrate(settings: &gio::Settings) {
    if settings.boolean("modes-migrated") {
        return;
    }
    tracing::info!("moving the schedule into the mode list");
    let target = mode_settings(MIGRATED_ID);
    for key in [
        "night-light",
        "ambient-light",
        "dark-style",
        "gtk-theme",
        "accent-color",
        "icon-theme",
        "feedback-level",
        "wallpaper",
        "wallpaper-image",
        "lock-screen",
        "lock-screen-image",
        "evening-times",
        "morning-times",
        "evening-same",
        "morning-same",
        "trigger-dark-style",
        "trigger-night-light",
        "trigger-feedback",
    ] {
        if let Err(err) = target.set_value(key, &settings.value(key)) {
            tracing::warn!(%err, key, "moving a setting failed");
        }
    }
    let night_light = settings.string("schedule-source") == "night-light";
    let results = [
        target.set_string("name", "Night"),
        target.set_string("start-source", if night_light { "night-light" } else { "time" }),
        target.set_string("end-source", if night_light { "night-light" } else { "time" }),
        settings.set_strv("modes", [MIGRATED_ID]),
        settings.set_boolean("modes-migrated", true),
    ];
    for err in results.into_iter().filter_map(Result::err) {
        tracing::warn!(%err, "moving the mode failed");
    }
    gio::Settings::sync();
}

impl Config {
    /// The value each managed key takes at night. Keys left out are not touched.
    pub fn night_values(&self) -> Vec<(HostKey, glib::Variant)> {
        let mut out = Vec::new();
        if self.night_light {
            out.push((HostKey::NightLight, true.to_variant()));
        }
        if self.ambient_light {
            out.push((HostKey::AmbientLight, true.to_variant()));
        }
        if self.dark_style {
            out.push((HostKey::ColorScheme, "prefer-dark".to_variant()));
        }
        if let Some(t) = &self.gtk_theme {
            out.push((HostKey::GtkTheme, t.to_variant()));
        }
        if let Some(a) = &self.accent_color {
            out.push((HostKey::AccentColor, a.to_variant()));
        }
        if let Some(i) = &self.icon_theme {
            out.push((HostKey::IconTheme, i.to_variant()));
        }
        if let Some(f) = self.feedback_level {
            out.push((HostKey::FeedbackProfile, f.as_str().to_variant()));
        }
        // Phosh shows picture-uri-dark while Dark Style is on.
        if let Some(w) = &self.wallpaper {
            out.push((HostKey::Wallpaper, w.uri().to_variant()));
            out.push((HostKey::WallpaperDark, w.uri().to_variant()));
        }
        if let Some(l) = &self.lock_screen {
            out.push((HostKey::LockScreen, l.uri().to_variant()));
        }
        out
    }

    pub fn load(id: &str, settings: &gio::Settings) -> Config {
        let opt = |key: &str| {
            let s = settings.string(key);
            (!s.is_empty()).then(|| s.to_string())
        };
        Config {
            id: id.to_string(),
            name: settings.string("name").to_string(),
            night_light: settings.boolean("night-light"),
            ambient_light: settings.boolean("ambient-light"),
            dark_style: settings.boolean("dark-style"),
            gtk_theme: opt("gtk-theme"),
            accent_color: opt("accent-color"),
            icon_theme: opt("icon-theme"),
            feedback_level: FeedbackProfile::parse(&settings.string("feedback-level")),
            wallpaper: picture(settings, "wallpaper", "wallpaper-image"),
            lock_screen: picture(settings, "lock-screen", "lock-screen-image"),
            start_source: EdgeSource::parse(&settings.string("start-source")),
            start_offset: settings.int("start-offset"),
            end_source: EdgeSource::parse(&settings.string("end-source")),
            end_offset: settings.int("end-offset"),
            evening: parse_times(&settings.strv("evening-times")),
            morning: parse_times(&settings.strv("morning-times")),
            trigger_dark_style: settings.boolean("trigger-dark-style"),
            trigger_night_light: settings.boolean("trigger-night-light"),
            trigger_feedback: FeedbackSet::from_strs(
                settings.strv("trigger-feedback").iter().map(|s| s.as_str()),
            ),
        }
    }
}

/// Picture mode without a picture yet is no change.
fn picture(settings: &gio::Settings, mode_key: &str, image_key: &str) -> Option<Picture> {
    match settings.string(mode_key).as_str() {
        "image" => {
            let uri = settings.string(image_key);
            (!uri.is_empty()).then(|| Picture::Image(uri.into()))
        }
        "blank" => Some(Picture::Blank),
        _ => None,
    }
}

pub fn parse_time(s: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(s.trim(), "%H:%M").ok()
}

pub fn format_time(t: Option<NaiveTime>) -> String {
    t.map(|t| t.format("%H:%M").to_string()).unwrap_or_default()
}

fn parse_times(items: &glib::StrV) -> [Option<NaiveTime>; 7] {
    let mut out = [None; 7];
    for (slot, s) in out.iter_mut().zip(items.iter()) {
        *slot = parse_time(s);
    }
    out
}

pub fn times_to_strv(times: &[Option<NaiveTime>; 7]) -> Vec<String> {
    times.iter().map(|t| format_time(*t)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feedback_choices_match_their_labels() {
        for (set, label) in FeedbackSet::CHOICES {
            let members: Vec<_> = set.to_strs();
            match label {
                "Full" => assert_eq!(members, ["full"]),
                "Quiet" => assert_eq!(members, ["quiet"]),
                "Silent" => assert_eq!(members, ["silent"]),
                "Not Full" => assert_eq!(members, ["quiet", "silent"]),
                "Not Quiet" => assert_eq!(members, ["full", "silent"]),
                "Not Silent" => assert_eq!(members, ["full", "quiet"]),
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn trigger_must_include_the_night_level() {
        let silent = Some(FeedbackProfile::Silent);
        let valid: Vec<_> = FeedbackSet::CHOICES
            .iter()
            .filter(|(s, _)| s.compatible_with(silent))
            .map(|(_, l)| *l)
            .collect();
        assert_eq!(valid, ["Silent", "Not Full", "Not Quiet"]);
        assert!(FeedbackSet::CHOICES.iter().all(|(s, _)| s.compatible_with(None)));
    }

    #[test]
    fn times_round_trip() {
        let t = parse_time("07:05");
        assert_eq!(format_time(t), "07:05");
        assert_eq!(parse_time(""), None);
        assert_eq!(parse_time("25:00"), None);
    }
}
