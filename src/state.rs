use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::MIGRATED_ID;
use crate::keys::HostKey;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    /// Running modes, in the order they started; the last one wins.
    #[serde(default)]
    pub running: Vec<String>,
    /// Day values of the keys running modes hold, as `Variant::print` text.
    /// `None` means the key had no user value and is reset when released.
    #[serde(default)]
    pub day: BTreeMap<HostKey, Option<String>>,
    /// Unix time of the last boundary acted on, per mode.
    #[serde(default)]
    pub last_boundary: BTreeMap<String, i64>,
    #[serde(default)]
    pub legacy_imported: bool,
    #[serde(default)]
    pub night_light_due: Option<NightLightChange>,
}

/// A Night Light change still waiting for the screen.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum NightLightChange {
    /// A value as `Variant::print` text.
    Set(String),
    /// A saved day value, as in `State::day`.
    Restore(Option<String>),
}

impl State {
    pub fn default_path() -> PathBuf {
        glib::user_state_dir().join("nightmanager").join("state.json")
    }

    pub fn load(path: &Path) -> State {
        let Ok(text) = fs::read_to_string(path) else {
            return State::default();
        };
        serde_json::from_str::<serde_json::Value>(&text)
            .map(upgrade)
            .and_then(serde_json::from_value)
            .unwrap_or_else(|err| {
                tracing::warn!(%err, "state file unreadable, starting fresh");
                State::default()
            })
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(io::Error::other)?)?;
        fs::rename(tmp, path)
    }
}

/// Before 0.2.0 there was one schedule, so `active` was a flag and
/// `last_boundary` a single time.
fn upgrade(mut v: serde_json::Value) -> serde_json::Value {
    use serde_json::{json, Value};
    let Some(obj) = v.as_object_mut() else {
        return v;
    };
    if let Some(Value::Bool(active)) = obj.remove("active") {
        let ids = if active { json!([MIGRATED_ID]) } else { json!([]) };
        obj.insert("running".into(), ids);
    }
    match obj.get("last_boundary") {
        Some(Value::Number(n)) => {
            let n = n.clone();
            obj.insert("last_boundary".into(), json!({ MIGRATED_ID: n }));
        }
        Some(Value::Null) => {
            obj.remove("last_boundary");
        }
        _ => {}
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_disk() {
        let dir = std::env::temp_dir().join(format!("nm-state-{}", std::process::id()));
        let path = dir.join("state.json");
        let mut s = State {
            running: vec!["a".into(), "b".into()],
            ..Default::default()
        };
        s.last_boundary.insert("a".into(), 1_800_000_000);
        s.day.insert(HostKey::AccentColor, Some("'blue'".into()));
        s.day.insert(HostKey::NightLight, None);
        s.night_light_due = Some(NightLightChange::Restore(Some("false".into())));
        s.save(&path).unwrap();
        assert_eq!(State::load(&path), s);
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn upgrades_the_single_schedule_format() {
        let dir = std::env::temp_dir().join(format!("nm-state-old-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        fs::write(
            &path,
            r#"{"active":true,"day":{"AccentColor":"'blue'"},"last_boundary":1800000000}"#,
        )
        .unwrap();
        let s = State::load(&path);
        assert_eq!(s.running, [MIGRATED_ID]);
        assert_eq!(s.day.get(&HostKey::AccentColor), Some(&Some("'blue'".into())));
        assert_eq!(s.last_boundary.get(MIGRATED_ID), Some(&1_800_000_000));
        fs::write(&path, r#"{"active":false,"day":{},"last_boundary":null}"#).unwrap();
        assert_eq!(State::load(&path), State::default());
        fs::remove_dir_all(dir).ok();
    }

    #[test]
    fn missing_or_corrupt_file_gives_default() {
        let dir = std::env::temp_dir().join(format!("nm-state-bad-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("state.json");
        assert_eq!(State::load(&path), State::default());
        fs::write(&path, "{nope").unwrap();
        assert_eq!(State::load(&path), State::default());
        fs::remove_dir_all(dir).ok();
    }
}
