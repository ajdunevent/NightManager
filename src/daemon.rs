use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::rc::Rc;

use chrono::{DateTime, Local, NaiveTime};
use gio::prelude::*;

use crate::capabilities::Capabilities;
use crate::config::{
    mode_settings, times_to_strv, AppConfig, Config, EdgeSource,
    ScreenOffMode, APP_ID, DAEMON_INTERFACE, DAEMON_OBJECT_PATH, MIGRATED_ID,
};
use crate::host::Host;
use crate::keys::{parse_value, print_value, HostKey, COLOR_SCHEMA};
use crate::legacy;
use crate::schedule::{hours_to_time, Boundary, Event, Weekly};
use crate::screen::Screen;
use crate::state::{NightLightChange, State};
use crate::status::{self, Status};
use crate::triggers;
use crate::wake_timer::WallClockTimer;

const INTROSPECTION: &str = r#"
<node>
  <interface name="net.dunevent.NightManager.Daemon">
    <method name="Reload"/>
    <method name="StartAll"/>
    <method name="EndAll"/>
    <method name="StartMode">
      <arg name="id" type="s" direction="in"/>
    </method>
    <method name="EndMode">
      <arg name="id" type="s" direction="in"/>
    </method>
    <method name="Quit"/>
    <method name="GetDaytime">
      <arg name="values" type="a(svb)" direction="out"/>
    </method>
    <signal name="DaytimeChanged"/>
    <method name="SetDaytime">
      <arg name="key" type="s" direction="in"/>
      <arg name="value" type="v" direction="in"/>
      <arg name="at_morning" type="b" direction="out"/>
    </method>
    <method name="CheckLegacy">
      <arg name="installed" type="b" direction="out"/>
    </method>
    <property name="Running" type="b" access="read"/>
    <property name="NextChange" type="x" access="read"/>
    <property name="NextIsStart" type="b" access="read"/>
    <property name="NextIsSolar" type="b" access="read"/>
    <property name="LegacyInstalled" type="b" access="read"/>
    <property name="Modes" type="a(sbxbb)" access="read"/>
    <property name="Version" type="s" access="read"/>
  </interface>
</node>
"#;

type Deferred = Box<dyn FnOnce()>;

pub struct Daemon {
    conn: gio::DBusConnection,
    settings: gio::Settings,
    color: Option<gio::Settings>,
    host: Host,
    config: RefCell<AppConfig>,
    mode_settings: RefCell<HashMap<String, gio::Settings>>,
    state: RefCell<State>,
    state_path: PathBuf,
    blocked: Cell<bool>,
    screen: RefCell<Option<Rc<Screen>>>,
    timer: RefCell<Option<WallClockTimer>>,
    /// Each mode's next end if it runs, otherwise its next start, and whether
    /// it is the sun's.
    next: RefCell<HashMap<String, (Event<Local>, bool)>>,
    /// Last "is night" reading per mode and trigger key, to detect edges.
    trigger_state: RefCell<HashMap<(String, HostKey), Option<bool>>>,
    /// A Night Light change waiting for the screen to turn on.
    pending_night_light: RefCell<Option<Deferred>>,
    reload_queued: Cell<bool>,
    replacing: Cell<bool>,
    update_watch: RefCell<Option<gio::FileMonitor>>,
    caps: RefCell<Rc<Cell<Capabilities>>>,
    clock: Option<gio::Settings>,
    midnight: RefCell<Option<WallClockTimer>>,
    portal_status: RefCell<String>,
}

/// Without the dconf patch, sandboxed writes reached the host while every read
/// returned the schema default, and saved day values overwrote the user's
/// settings in the morning.
fn check_settings_round_trip(settings: &gio::Settings) -> anyhow::Result<()> {
    let token = format!("{}-{}", std::process::id(), glib::real_time());
    settings.set_string("settings-probe", &token)?;
    gio::Settings::sync();
    if settings.string("settings-probe") != token {
        anyhow::bail!("settings written here can't be read back; refusing to touch host settings");
    }
    Ok(())
}

impl Daemon {
    pub fn start(conn: &gio::DBusConnection) -> anyhow::Result<Rc<Daemon>> {
        let settings = gio::Settings::new(APP_ID);
        check_settings_round_trip(&settings)?;
        let color = gio::SettingsSchemaSource::default()
            .and_then(|s| s.lookup(COLOR_SCHEMA, true))
            .map(|_| gio::Settings::new(COLOR_SCHEMA));
        let state_path = State::default_path();
        let mut state = State::load(&state_path);
        let blocked = legacy::installed();
        if blocked {
            tracing::info!("old NightManager package found; staying idle until it is removed");
            if !state.legacy_imported {
                import_legacy_config(&settings);
                state.legacy_imported = true;
                if let Err(err) = state.save(&state_path) {
                    tracing::warn!(%err, "saving state failed");
                }
            }
        }
        crate::config::migrate(&settings);
        let daemon = Rc::new(Daemon {
            conn: conn.clone(),
            config: RefCell::new(AppConfig::load(&settings)),
            mode_settings: RefCell::default(),
            settings,
            color,
            host: Host::new(),
            state: RefCell::new(state),
            state_path,
            blocked: Cell::new(blocked),
            screen: RefCell::default(),
            timer: RefCell::default(),
            next: RefCell::default(),
            trigger_state: RefCell::default(),
            pending_night_light: RefCell::default(),
            reload_queued: Cell::new(false),
            caps: RefCell::default(),
            clock: status::clock_settings(),
            midnight: RefCell::default(),
            portal_status: RefCell::default(),
            replacing: Cell::new(false),
            update_watch: RefCell::default(),
        });
        daemon.watch_mode_settings();
        daemon.watch_updates();

        let weak = Rc::downgrade(&daemon);
        *daemon.caps.borrow_mut() = crate::capabilities::watch(conn, move || {
            if let Some(d) = weak.upgrade() {
                if !d.state.borrow().running.is_empty() {
                    d.apply();
                }
            }
        });

        let weak = Rc::downgrade(&daemon);
        *daemon.screen.borrow_mut() = Some(Screen::new(conn, move |off| {
            if let Some(d) = weak.upgrade() {
                d.on_screen(off);
            }
        }));

        let weak = Rc::downgrade(&daemon);
        *daemon.timer.borrow_mut() = Some(WallClockTimer::new(move || {
            if let Some(d) = weak.upgrade() {
                d.on_timer();
            }
        })?);

        for key in HostKey::ALL {
            let weak = Rc::downgrade(&daemon);
            daemon.host.connect_changed(key, move |key, value| {
                if let Some(d) = weak.upgrade() {
                    d.on_host_changed(key, value);
                }
            });
        }

        let weak = Rc::downgrade(&daemon);
        *daemon.midnight.borrow_mut() = Some(WallClockTimer::new(move || {
            if let Some(d) = weak.upgrade() {
                d.update_status();
            }
        })?);
        if let Some(clock) = &daemon.clock {
            let weak = Rc::downgrade(&daemon);
            clock.connect_changed(Some("clock-format"), move |_, _| {
                if let Some(d) = weak.upgrade() {
                    d.update_status();
                }
            });
        }

        let weak = Rc::downgrade(&daemon);
        daemon.settings.connect_changed(None, move |_, _| {
            if let Some(d) = weak.upgrade() {
                d.queue_reload();
            }
        });
        if let Some(color) = &daemon.color {
            let weak = Rc::downgrade(&daemon);
            color.connect_changed(None, move |_, key| {
                if key.starts_with("night-light-schedule") || key == "night-light-last-coordinates" {
                    if let Some(d) = weak.upgrade() {
                        d.reschedule();
                    }
                }
            });
        }

        daemon.register_object()?;
        daemon.refresh_triggers();
        if !daemon.blocked.get() {
            let due = daemon.state.borrow().night_light_due.clone();
            match due {
                Some(NightLightChange::Set(text)) => {
                    if let Some(value) = parse_value(HostKey::NightLight, &text) {
                        daemon.write(HostKey::NightLight, value);
                    }
                }
                Some(NightLightChange::Restore(saved)) => daemon.restore(HostKey::NightLight, saved),
                None => {}
            }
            if daemon.catch_up(Local::now()) {
                daemon.apply();
            }
        }
        daemon.reschedule();
        Ok(daemon)
    }

    fn watch_mode_settings(self: &Rc<Self>) {
        let ids: Vec<String> = self.config.borrow().modes.iter().map(|c| c.id.clone()).collect();
        let mut map = self.mode_settings.borrow_mut();
        map.retain(|id, _| ids.contains(id));
        for id in ids {
            map.entry(id).or_insert_with_key(|id| {
                let settings = mode_settings(id);
                let weak = Rc::downgrade(self);
                settings.connect_changed(None, move |_, _| {
                    if let Some(d) = weak.upgrade() {
                        d.queue_reload();
                    }
                });
                settings
            });
        }
    }

    /// Also emits `DaytimeChanged`, since the saved day values live in the state.
    fn save_state(&self) {
        if let Err(err) = self.state.borrow().save(&self.state_path) {
            tracing::warn!(%err, "saving state failed");
        }
        if let Err(err) =
            self.conn
                .emit_signal(None, DAEMON_OBJECT_PATH, DAEMON_INTERFACE, "DaytimeChanged", None)
        {
            tracing::debug!(%err, "DaytimeChanged not sent");
        }
    }

    fn caps(&self) -> Capabilities {
        self.caps.borrow().get()
    }

    /// A mode's start and end times, and whether each is the sun's.
    fn plan(&self, config: &Config) -> (Weekly, [bool; 2]) {
        let (evening, start_solar) =
            self.edge(config.start_source, config.start_offset, true, config.evening);
        let (morning, end_solar) =
            self.edge(config.end_source, config.end_offset, false, config.morning);
        (Weekly { evening, morning }, [start_solar, end_solar])
    }

    fn edge(
        &self,
        source: EdgeSource,
        offset: i32,
        start: bool,
        custom: [Option<NaiveTime>; 7],
    ) -> ([Option<NaiveTime>; 7], bool) {
        let shifted = |hours: f64| hours_to_time(hours + f64::from(offset) / 60.0);
        let sun = || {
            let hours = self.gsd_color_hours(if start { "Sunset" } else { "Sunrise" });
            hours.map(|h| ([shifted(h); 7], offset == 0))
        };
        match source {
            EdgeSource::Time => (custom, false),
            EdgeSource::Sun => {
                let Some(at) = crate::sun::coordinates(&self.settings) else {
                    tracing::debug!("location unknown, no sunrise or sunset");
                    return ([None; 7], false);
                };
                let hours = crate::sun::week(Local::now().date_naive(), at, start, offset);
                (hours.map(|h| h.and_then(hours_to_time)), offset == 0)
            }
            EdgeSource::NightLight => {
                let Some(color) = &self.color else {
                    return ([None; 7], false);
                };
                if color.boolean("night-light-schedule-automatic") {
                    if let Some(times) = sun() {
                        return times;
                    }
                    tracing::debug!("sunrise/sunset unavailable, using Night Light's manual times");
                }
                let key = if start { "night-light-schedule-from" } else { "night-light-schedule-to" };
                ([shifted(color.double(key)); 7], false)
            }
        }
    }

    fn gsd_color_hours(&self, property: &str) -> Option<f64> {
        let reply = self
            .conn
            .call_sync(
                Some("org.gnome.SettingsDaemon.Color"),
                "/org/gnome/SettingsDaemon/Color",
                "org.freedesktop.DBus.Properties",
                "Get",
                Some(&("org.gnome.SettingsDaemon.Color", property).to_variant()),
                Some(glib::VariantTy::new("(v)").expect("valid type string")),
                gio::DBusCallFlags::NO_AUTO_START,
                2000,
                gio::Cancellable::NONE,
            )
            .ok()?;
        let hours = reply.child_value(0).as_variant()?.get::<f64>()?;
        (0.0..24.0).contains(&hours).then_some(hours)
    }

    /// Acts on each mode's latest boundary at or before `now` unless it was
    /// already handled, which also covers boundaries missed while the daemon wasn't
    /// running. Returns whether any mode started or ended; `apply` is the
    /// caller's.
    fn catch_up(&self, now: DateTime<Local>) -> bool {
        let mut due = Vec::new();
        {
            let config = self.config.borrow();
            let state = self.state.borrow();
            for mode in &config.modes {
                let Some(last) = self.plan(mode).0.last_at_or_before(&now) else {
                    continue;
                };
                let ts = last.at.timestamp();
                if state.last_boundary.get(&mode.id).is_some_and(|b| ts <= *b) {
                    continue;
                }
                tracing::info!(name = mode.name, at = %last.at, kind = ?last.kind, "schedule boundary");
                due.push((ts, last.kind == Boundary::Start, mode.id.clone()));
            }
        }
        if due.is_empty() {
            return false;
        }
        // Ends sort before starts at the same moment.
        due.sort();
        {
            let mut state = self.state.borrow_mut();
            for (ts, start, id) in due {
                state.last_boundary.insert(id.clone(), ts);
                state.running.retain(|a| *a != id);
                if start {
                    state.running.push(id);
                }
            }
        }
        self.save_state();
        true
    }

    fn on_timer(self: &Rc<Self>) {
        if !self.blocked.get() && self.catch_up(Local::now()) {
            self.apply();
        }
        self.reschedule();
    }

    fn reschedule(self: &Rc<Self>) {
        let now = Local::now();
        let mut next = HashMap::new();
        if !self.blocked.get() {
            let state = self.state.borrow();
            for mode in &self.config.borrow().modes {
                let (weekly, solar) = self.plan(mode);
                let running = state.running.contains(&mode.id);
                let kind = if running { Boundary::End } else { Boundary::Start };
                if let Some(e) = weekly.next_of(kind, &now) {
                    next.insert(mode.id.clone(), (e, solar[usize::from(running)]));
                }
            }
        }
        let first = next.values().map(|(e, _)| e.at).min();
        if let Some(timer) = self.timer.borrow().as_ref() {
            let result = match first {
                Some(at) => timer.arm(at),
                None => timer.disarm(),
            };
            if let Err(err) = result {
                tracing::error!(%err, "arming the schedule timer failed");
            }
        }
        let wake = first.map(|at| at.timestamp());
        glib::spawn_future_local(async move {
            match wake {
                Some(t) => crate::waked::update(t).await,
                None => crate::waked::remove().await,
            }
        });
        if let Some(at) = first {
            tracing::info!(%at, "next boundary");
        }
        *self.next.borrow_mut() = next;
        self.emit_properties();
    }

    /// The value each held key should have: the most recently started mode
    /// that changes a key wins.
    fn desired(&self) -> BTreeMap<HostKey, glib::Variant> {
        let config = self.config.borrow();
        let mut out = BTreeMap::new();
        for id in &self.state.borrow().running {
            if let Some(mode) = config.mode(id) {
                out.extend(mode.night_values());
            }
        }
        out
    }

    /// Brings the host in line with the running modes: keys newly held get
    /// their day value saved, keys no longer held get it back, and held keys that
    /// differ from the winning value are set. A key whose service went away stays
    /// saved, so its value still comes back when it is released.
    fn apply(self: &Rc<Self>) {
        if self.blocked.get() {
            return;
        }
        let desired = self.desired();
        let caps = self.caps();
        let (released, writes) = {
            let mut state = self.state.borrow_mut();
            let gone: Vec<HostKey> =
                state.day.keys().filter(|k| !desired.contains_key(k)).copied().collect();
            let released: Vec<(HostKey, Option<String>)> = gone
                .into_iter()
                .filter_map(|k| state.day.remove(&k).map(|v| (k, v)))
                .collect();
            for key in desired.keys() {
                if caps.allows(*key) && !state.day.contains_key(key) {
                    if let Some(saved) = self.host.saved_value(*key) {
                        state.day.insert(*key, saved);
                    }
                }
            }
            let night_light_due = state.night_light_due.is_some();
            let writes: Vec<(HostKey, glib::Variant)> = desired
                .into_iter()
                .filter(|(k, _)| caps.allows(*k) && state.day.contains_key(k))
                .filter(|(k, v)| {
                    self.host.value(*k).as_ref() != Some(v)
                        || (*k == HostKey::NightLight && night_light_due)
                })
                .collect();
            (released, writes)
        };
        self.save_state();
        for (key, saved) in released {
            self.restore(key, saved);
        }
        for (key, value) in writes {
            self.write(key, value);
        }
        self.reschedule();
    }

    fn mode_name(&self, id: &str) -> String {
        self.config.borrow().mode(id).map(|c| c.name.clone()).unwrap_or_default()
    }

    pub fn start_mode(self: &Rc<Self>, id: &str) {
        if self.blocked.get()
            || self.state.borrow().running.iter().any(|a| a == id)
            || self.config.borrow().mode(id).is_none()
        {
            return;
        }
        tracing::info!(name = self.mode_name(id), "mode on");
        self.state.borrow_mut().running.push(id.to_string());
        self.apply();
    }

    pub fn end_mode(self: &Rc<Self>, id: &str) {
        if self.blocked.get() || !self.state.borrow().running.iter().any(|a| a == id) {
            return;
        }
        tracing::info!(name = self.mode_name(id), "mode off");
        self.state.borrow_mut().running.retain(|a| a != id);
        self.apply();
    }

    pub fn start_all(self: &Rc<Self>) {
        if self.blocked.get() {
            return;
        }
        let ids: Vec<String> = self.config.borrow().modes.iter().map(|c| c.id.clone()).collect();
        {
            let mut state = self.state.borrow_mut();
            for id in ids {
                if !state.running.contains(&id) {
                    state.running.push(id);
                }
            }
        }
        tracing::info!("all modes on");
        self.apply();
    }

    pub fn end_all(self: &Rc<Self>) {
        if self.blocked.get() || self.state.borrow().running.is_empty() {
            return;
        }
        tracing::info!("all modes off");
        self.state.borrow_mut().running.clear();
        self.apply();
    }

    /// The flag marks saved values that apply when their keys are released.
    fn daytime_values(&self) -> Vec<(String, glib::Variant, bool)> {
        let caps = self.caps();
        let state = self.state.borrow();
        HostKey::ALL
            .into_iter()
            .filter(|key| caps.allows(*key))
            .filter_map(|key| {
                let saved = state.day.get(&key);
                let value = match saved {
                    Some(text) => text
                        .as_deref()
                        .and_then(|t| parse_value(key, t))
                        .or_else(|| self.host.default_value(key))?,
                    None => self.host.value(key)?,
                };
                Some((key.name().to_string(), value, saved.is_some()))
            })
            .collect()
    }

    /// Returns whether the value waits for the key's release, or `None` for an
    /// unsupported key or a wrong value type.
    fn set_daytime(self: &Rc<Self>, key: HostKey, value: glib::Variant) -> Option<bool> {
        if value.type_() != key.variant_type() || !self.host.supports(key) {
            return None;
        }
        {
            let mut state = self.state.borrow_mut();
            if let Some(saved) = state.day.get_mut(&key) {
                *saved = Some(print_value(&value));
                drop(state);
                self.save_state();
                tracing::info!(?key, "day value saved for later");
                return Some(true);
            }
        }
        tracing::info!(?key, "day value applied");
        self.write(key, value);
        Some(false)
    }

    fn write(self: &Rc<Self>, key: HostKey, value: glib::Variant) {
        let this = self.clone();
        let due = NightLightChange::Set(print_value(&value));
        self.change(key, due, move || {
            this.host.set(key, &value);
        });
    }

    fn restore(self: &Rc<Self>, key: HostKey, saved: Option<String>) {
        let this = self.clone();
        let due = NightLightChange::Restore(saved.clone());
        self.change(key, due, move || this.host.restore(key, &saved));
    }

    /// Runs a host change. Night Light changes wait for the screen or wake it, since
    /// a change made while the panel is off can leave the display's PQ service stuck.
    /// A waiting Night Light change is saved, so a restart doesn't drop it.
    fn change(self: &Rc<Self>, key: HostKey, due: NightLightChange, apply: impl FnOnce() + 'static) {
        let this = self.clone();
        let apply = move || {
            apply();
            if key == HostKey::NightLight && this.state.borrow().night_light_due.is_some() {
                this.state.borrow_mut().night_light_due = None;
                this.save_state();
            }
            this.refresh_trigger(key);
        };
        let screen = self.screen.borrow().clone();
        let Some(screen) = screen.filter(|s| key == HostKey::NightLight && s.is_off()) else {
            apply();
            return;
        };
        self.state.borrow_mut().night_light_due = Some(due);
        self.save_state();
        match self.config.borrow().screen_off_mode {
            ScreenOffMode::WakeBriefly => screen.wake_briefly(apply),
            ScreenOffMode::WaitForScreen => {
                tracing::debug!("screen off, Night Light change waits");
                *self.pending_night_light.borrow_mut() = Some(Box::new(apply));
            }
        }
    }

    fn on_screen(self: &Rc<Self>, off: bool) {
        if off {
            return;
        }
        let pending = self.pending_night_light.borrow_mut().take();
        if let Some(apply) = pending {
            tracing::debug!("screen on, applying the waiting Night Light change");
            apply();
        }
    }

    /// A brief screen wake left halfway would leave the screen on.
    fn busy(&self) -> bool {
        self.reload_queued.get() || self.screen.borrow().as_ref().is_some_and(|s| s.is_waking())
    }

    pub fn when_idle(self: &Rc<Self>, f: impl FnOnce(&Rc<Daemon>) + 'static) {
        let this = self.clone();
        glib::spawn_future_local(async move {
            while this.busy() {
                glib::timeout_future(std::time::Duration::from_millis(500)).await;
            }
            f(&this);
        });
    }

    /// Flatpak writes `.updated` into the running deployment when a newer one is
    /// installed, and is still finishing the update for a few seconds after.
    fn watch_updates(self: &Rc<Self>) {
        if !crate::sandbox::is_flatpak() {
            return;
        }
        let marker = gio::File::for_path("/app/.updated");
        let monitor = match marker.monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE) {
            Ok(monitor) => monitor,
            Err(err) => {
                tracing::debug!(%err, "can't watch for updates");
                return;
            }
        };
        let weak = Rc::downgrade(self);
        monitor.connect_changed(move |_, _, _, _| {
            if let Some(d) = weak.upgrade() {
                d.check_updated();
            }
        });
        *self.update_watch.borrow_mut() = Some(monitor);
        self.check_updated();
    }

    fn check_updated(self: &Rc<Self>) {
        if self.replacing.get() || !std::path::Path::new("/app/.updated").exists() {
            return;
        }
        self.replacing.set(true);
        let weak = Rc::downgrade(self);
        glib::timeout_add_seconds_local_once(5, move || {
            if let Some(d) = weak.upgrade() {
                d.replace_with_installed();
            }
        });
    }

    fn replace_with_installed(self: &Rc<Self>) {
        tracing::info!("a newer version is installed; restarting as it once idle");
        self.when_idle(|d| {
            let conn = d.conn.clone();
            let weak = Rc::downgrade(d);
            glib::spawn_future_local(async move {
                if let Err(err) = crate::sandbox::spawn_latest(&conn, &["nightmanager-daemon", "--gapplication-replace"]).await {
                    tracing::warn!(%err, "starting the newer version failed");
                    if let Some(d) = weak.upgrade() {
                        d.replacing.set(false);
                    }
                }
            });
        });
    }

    fn refresh_trigger(&self, key: HostKey) {
        let value = self.host.value(key);
        let config = self.config.borrow();
        let mut states = self.trigger_state.borrow_mut();
        for mode in &config.modes {
            let night = value.as_ref().and_then(|v| triggers::is_night(mode, key, v));
            states.insert((mode.id.clone(), key), night);
        }
    }

    fn refresh_triggers(&self) {
        self.trigger_state.borrow_mut().clear();
        for key in HostKey::ALL {
            self.refresh_trigger(key);
        }
    }

    fn on_host_changed(self: &Rc<Self>, key: HostKey, value: glib::Variant) {
        if self.blocked.get() {
            return;
        }
        let edges: Vec<(String, Boundary)> = {
            let config = self.config.borrow();
            let mut states = self.trigger_state.borrow_mut();
            config
                .modes
                .iter()
                .filter_map(|mode| {
                    let after = triggers::is_night(mode, key, &value);
                    let before = states.insert((mode.id.clone(), key), after).flatten();
                    triggers::edge(before, after).map(|e| (mode.id.clone(), e))
                })
                .collect()
        };
        for (id, edge) in edges {
            tracing::info!(?key, ?edge, "manual trigger");
            match edge {
                Boundary::Start => self.start_mode(&id),
                Boundary::End => self.end_mode(&id),
            }
        }
    }

    fn queue_reload(self: &Rc<Self>) {
        if self.reload_queued.replace(true) {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::idle_add_local_once(move || {
            if let Some(d) = weak.upgrade() {
                d.reload_queued.set(false);
                d.reload();
            }
        });
    }

    pub fn reload(self: &Rc<Self>) {
        let config = AppConfig::load(&self.settings);
        if *self.config.borrow() == config {
            return;
        }
        tracing::info!("configuration changed");
        *self.config.borrow_mut() = config;
        self.watch_mode_settings();
        self.forget_removed_modes();
        self.refresh_triggers();
        if !self.blocked.get() {
            self.catch_up(Local::now());
            self.apply();
        }
        self.reschedule();
    }

    fn forget_removed_modes(&self) {
        let ids: Vec<String> = self.config.borrow().modes.iter().map(|c| c.id.clone()).collect();
        let mut state = self.state.borrow_mut();
        state.running.retain(|id| ids.contains(id));
        state.last_boundary.retain(|id, _| ids.contains(id));
    }

    /// Adopts the old version's saved day values if it was in night mode when it
    /// was removed.
    fn adopt_legacy_restore(&self) {
        let Some(restore) = legacy::import().restore else {
            return;
        };
        let target = {
            let config = self.config.borrow();
            config
                .mode(MIGRATED_ID)
                .or(config.modes.first())
                .map(|c| c.id.clone())
        };
        let mut state = self.state.borrow_mut();
        let Some(target) = target.filter(|_| state.running.is_empty()) else {
            return;
        };
        tracing::info!("old version was in night mode; adopting its saved day values");
        state.running = vec![target];
        state.day = restore
            .into_iter()
            .filter(|(k, v)| parse_value(*k, v).is_some())
            .map(|(k, v)| (k, Some(v)))
            .collect();
    }

    pub fn check_legacy(self: &Rc<Self>) -> bool {
        let installed = legacy::installed();
        if self.blocked.get() && !installed {
            tracing::info!("old NightManager package removed; starting");
            self.blocked.set(false);
            *self.config.borrow_mut() = AppConfig::load(&self.settings);
            self.watch_mode_settings();
            if self.state.borrow().legacy_imported {
                self.adopt_legacy_restore();
                self.save_state();
            }
            self.refresh_triggers();
            self.catch_up(Local::now());
            self.apply();
            self.reschedule();
        }
        installed
    }

    fn mode_status(&self, id: &str) -> Status {
        let next = self.next.borrow();
        let next = next.get(id);
        Status {
            running: self.state.borrow().running.iter().any(|a| a == id),
            next_change: next.map(|(e, _)| e.at.timestamp()).unwrap_or(0),
            next_is_start: next.is_some_and(|(e, _)| e.kind == Boundary::Start),
            next_is_solar: next.is_some_and(|(_, sun)| *sun),
        }
    }

    /// The overall status: whether anything runs, and the next boundary of any
    /// mode.
    fn status(&self) -> Status {
        let next = self.next.borrow();
        let first = next.values().min_by_key(|(e, _)| e.at);
        Status {
            running: !self.state.borrow().running.is_empty(),
            next_change: first.map(|(e, _)| e.at.timestamp()).unwrap_or(0),
            next_is_start: first.is_some_and(|(e, _)| e.kind == Boundary::Start),
            next_is_solar: first.is_some_and(|(_, sun)| *sun),
        }
    }

    fn modes_variant(&self) -> glib::Variant {
        let items: Vec<(String, bool, i64, bool, bool)> = self
            .config
            .borrow()
            .modes
            .iter()
            .map(|c| {
                let s = self.mode_status(&c.id);
                (c.id.clone(), s.running, s.next_change, s.next_is_start, s.next_is_solar)
            })
            .collect();
        items.to_variant()
    }

    fn property(&self, name: &str) -> Option<glib::Variant> {
        let status = self.status();
        Some(match name {
            "Running" => status.running.to_variant(),
            "NextChange" => status.next_change.to_variant(),
            "NextIsStart" => status.next_is_start.to_variant(),
            "NextIsSolar" => status.next_is_solar.to_variant(),
            "LegacyInstalled" => self.blocked.get().to_variant(),
            "Modes" => self.modes_variant(),
            "Version" => env!("CARGO_PKG_VERSION").to_variant(),
            _ => return None,
        })
    }

    fn emit_properties(&self) {
        let changed = glib::VariantDict::new(None);
        for name in [
            "Running",
            "NextChange",
            "NextIsStart",
            "NextIsSolar",
            "LegacyInstalled",
            "Modes",
        ] {
            if let Some(v) = self.property(name) {
                changed.insert_value(name, &v);
            }
        }
        // A tuple built with to_variant boxes the dict as `v`, giving `(svas)`.
        let args = glib::Variant::tuple_from_iter([
            DAEMON_INTERFACE.to_variant(),
            changed.end(),
            Vec::<String>::new().to_variant(),
        ]);
        if let Err(err) = self.conn.emit_signal(
            None,
            DAEMON_OBJECT_PATH,
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            Some(&args),
        ) {
            tracing::debug!(%err, "PropertiesChanged not sent");
        }
        self.update_status();
    }

    fn update_status(&self) {
        let today = Local::now().date_naive();
        let items: Vec<(String, Status)> = self
            .config
            .borrow()
            .modes
            .iter()
            .map(|c| {
                let name = if c.name.is_empty() { "Unnamed".to_string() } else { c.name.clone() };
                (name, self.mode_status(&c.id))
            })
            .collect();
        if let Some(timer) = self.midnight.borrow().as_ref() {
            let midnight = today
                .succ_opt()
                .and_then(|d| d.and_hms_opt(0, 0, 0))
                .and_then(|t| t.and_local_timezone(Local).earliest());
            let result = match midnight {
                Some(at) if items.iter().any(|(_, s)| s.names_day(today)) => timer.arm(at),
                _ => timer.disarm(),
            };
            if let Err(err) = result {
                tracing::debug!(%err, "arming the midnight timer failed");
            }
        }
        let message = if self.blocked.get() {
            "Paused · old package installed".to_string()
        } else {
            let items: Vec<(&str, Status)> = items.iter().map(|(n, s)| (n.as_str(), *s)).collect();
            status::summary(&items, today, status::clock_24h(self.clock.as_ref()))
        };
        if *self.portal_status.borrow() == message || !crate::sandbox::is_flatpak() {
            return;
        }
        *self.portal_status.borrow_mut() = message.clone();
        crate::sandbox::set_background_status(&self.conn, &message);
    }

    fn register_object(self: &Rc<Self>) -> anyhow::Result<()> {
        let info = gio::DBusNodeInfo::for_xml(INTROSPECTION)?;
        let iface = info
            .lookup_interface(DAEMON_INTERFACE)
            .ok_or_else(|| anyhow::anyhow!("interface missing from introspection data"))?;
        let for_calls = Rc::downgrade(self);
        let for_props = Rc::downgrade(self);
        let _ = self
            .conn
            .register_object(DAEMON_OBJECT_PATH, &iface)
            .method_call(move |_, _, _, _, method, params, invocation| {
                let Some(d) = for_calls.upgrade() else {
                    return;
                };
                match method {
                    "Reload" => {
                        d.reload();
                        invocation.return_value(None);
                    }
                    "StartAll" => {
                        d.start_all();
                        invocation.return_value(None);
                    }
                    "EndAll" => {
                        d.end_all();
                        invocation.return_value(None);
                    }
                    "StartMode" | "EndMode" => {
                        if let Some((id,)) = params.get::<(String,)>() {
                            if method == "StartMode" {
                                d.start_mode(&id);
                            } else {
                                d.end_mode(&id);
                            }
                        }
                        invocation.return_value(None);
                    }
                    "Quit" => {
                        tracing::info!("quitting on request");
                        invocation.return_value(None);
                        // Flushed first so the caller gets its reply.
                        let conn = d.conn.clone();
                        d.when_idle(move |_| {
                            glib::spawn_future_local(async move {
                                let _ = conn.flush_future().await;
                                if let Some(app) = gio::Application::default() {
                                    app.quit();
                                }
                            });
                        });
                    }
                    "GetDaytime" => {
                        let values = d.daytime_values();
                        invocation.return_value(Some(&(values,).to_variant()));
                    }
                    "SetDaytime" => {
                        let parsed = params
                            .get::<(String, glib::Variant)>()
                            .and_then(|(name, value)| Some((HostKey::from_name(&name)?, value)));
                        match parsed.and_then(|(key, value)| d.set_daytime(key, value)) {
                            Some(at_morning) => {
                                invocation.return_value(Some(&(at_morning,).to_variant()))
                            }
                            None => invocation.return_dbus_error(
                                "org.freedesktop.DBus.Error.InvalidArgs",
                                "unknown key or wrong value type",
                            ),
                        }
                    }
                    "CheckLegacy" => {
                        let installed = d.check_legacy();
                        d.emit_properties();
                        invocation.return_value(Some(&(installed,).to_variant()));
                    }
                    _ => invocation.return_error(
                        gio::DBusError::UnknownMethod,
                        &format!("no method {method}"),
                    ),
                }
            })
            .property(move |_, _, _, _, name| {
                for_props
                    .upgrade()
                    .and_then(|d| d.property(name))
                    .unwrap_or_else(|| false.to_variant())
            })
            .build()?;
        Ok(())
    }
}

fn import_legacy_config(settings: &gio::Settings) {
    let imported = legacy::import();
    tracing::info!("importing the old NightManager configuration");
    let s = settings;
    let results = [
        s.set_boolean("night-light", imported.night_light),
        s.set_boolean("ambient-light", imported.ambient_light),
        s.set_boolean("dark-style", imported.dark_style),
        s.set_string("gtk-theme", imported.gtk_theme.as_deref().unwrap_or("")),
        s.set_string("accent-color", imported.accent_color.as_deref().unwrap_or("")),
        s.set_string("icon-theme", imported.icon_theme.as_deref().unwrap_or("")),
        s.set_string(
            "feedback-level",
            imported.feedback_level.map(|f| f.as_str()).unwrap_or(""),
        ),
        s.set_string("schedule-source", "custom"),
        s.set_strv("evening-times", times_to_strv(&imported.evening)),
        s.set_strv("morning-times", times_to_strv(&imported.morning)),
        s.set_boolean(
            "evening-same",
            imported.evening.iter().all(|t| *t == imported.evening[0]),
        ),
        s.set_boolean(
            "morning-same",
            imported.morning.iter().all(|t| *t == imported.morning[0]),
        ),
    ];
    for err in results.into_iter().filter_map(Result::err) {
        tracing::warn!(%err, "importing a setting failed");
    }
    gio::Settings::sync();
}
