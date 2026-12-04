//! A mode's Starts and Ends groups.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use chrono::{Datelike, Local, NaiveTime};
use nightmanager::config::{format_time, parse_time};
use nightmanager::keys::COLOR_SCHEMA;
use nightmanager::schedule::hours_to_time;
use nightmanager::status::{self, DAYS};

use crate::rows::{self, Choice};
use crate::time_row::time_row;

pub struct Edge {
    pub title: &'static str,
    pub source_key: &'static str,
    pub offset_key: &'static str,
    pub times_key: &'static str,
    pub same_key: &'static str,
    /// The source value and label for the sun: sunset or sunrise.
    pub sun: (&'static str, &'static str),
    pub start: bool,
}

pub const START: Edge = Edge {
    title: "Starts",
    source_key: "start-source",
    offset_key: "start-offset",
    times_key: "evening-times",
    same_key: "evening-same",
    sun: ("sunset", "Sunset"),
    start: true,
};

pub const END: Edge = Edge {
    title: "Ends",
    source_key: "end-source",
    offset_key: "end-offset",
    times_key: "morning-times",
    same_key: "morning-same",
    sun: ("sunrise", "Sunrise"),
    start: false,
};

/// The Starts or Ends group of a mode.
pub fn group(settings: &gio::Settings, app_settings: &gio::Settings, edge: &Edge) -> adw::PreferencesGroup {
    let s = settings;
    let group = adw::PreferencesGroup::builder().title(edge.title).build();
    let source = Choice::bound(
        s,
        edge.source_key,
        "At",
        vec![
            ("time".into(), "Set Times".into()),
            (edge.sun.0.into(), edge.sun.1.into()),
            ("night-light".into(), "Night Light Schedule".into()),
        ],
    );
    let times = times_expander(s, "Times", edge.times_key, edge.same_key);
    let follows = adw::ActionRow::builder().title("Night Light Schedule").build();
    let offset = adw::SpinRow::with_range(-240.0, 240.0, 5.0);
    offset.set_title("Offset");
    offset.set_subtitle("Minutes; negative is earlier");
    s.bind(edge.offset_key, &offset, "value").build();

    let color = gio::SettingsSchemaSource::default()
        .and_then(|src| src.lookup(COLOR_SCHEMA, true))
        .map(|_| gio::Settings::new(COLOR_SCHEMA));
    let start = edge.start;
    let describe = {
        let (follows, color) = (follows.clone(), color.clone());
        move || {
            let text = match &color {
                Some(c) if c.boolean("night-light-schedule-automatic") => {
                    if start { "At sunset" } else { "At sunrise" }.to_string()
                }
                Some(c) => {
                    let key = if start { "night-light-schedule-from" } else { "night-light-schedule-to" };
                    format!("At {}", format_time(hours_to_time(c.double(key))))
                }
                None => "Night Light isn't available".to_string(),
            };
            follows.set_subtitle(&text);
        }
    };
    describe();
    if let Some(c) = &color {
        c.connect_changed(None, move |_, _| describe());
    }

    let visibility = {
        let (times, follows, offset) = (times.clone(), follows.clone(), offset.clone());
        move |source: &str| {
            times.set_visible(source == "time");
            follows.set_visible(source == "night-light");
            offset.set_visible(source != "time");
        }
    };
    visibility(&s.string(edge.source_key));
    s.connect_changed(Some(edge.source_key), move |s, k| visibility(&s.string(k)));

    let preview = {
        let (row, s, app, held) = (source.row.clone(), s.clone(), app_settings.clone(), color.clone());
        let (source_key, offset_key, sun) = (edge.source_key, edge.offset_key, edge.sun.0);
        let clock = status::clock_settings();
        move || {
            let _ = &held;
            if s.string(source_key) != sun {
                row.set_subtitle("");
                return;
            }
            let today = Local::now().date_naive();
            let hours = nightmanager::sun::coordinates(&app).and_then(|at| {
                nightmanager::sun::week(today, at, start, s.int(offset_key))
                    [today.weekday().num_days_from_monday() as usize]
            });
            let text = match hours.and_then(hours_to_time) {
                Some(t) if status::clock_24h(clock.as_ref()) => format!("Today at {}", t.format("%H:%M")),
                Some(t) => format!("Today at {}", t.format("%-I:%M %p")),
                None => "Location unknown: set it in Preferences".to_string(),
            };
            row.set_subtitle(&text);
        }
    };
    preview();
    for key in [edge.source_key, edge.offset_key] {
        let preview = preview.clone();
        s.connect_changed(Some(key), move |_, _| preview());
    }
    for key in ["location", "latitude", "longitude"] {
        let preview = preview.clone();
        app_settings.connect_changed(Some(key), move |_, _| preview());
    }
    if let Some(c) = &color {
        c.connect_changed(Some("night-light-last-coordinates"), move |_, _| preview());
    }

    group.add(&source.row);
    group.add(&times);
    group.add(&follows);
    group.add(&offset);
    group
}

fn read_times(settings: &gio::Settings, key: &str) -> [Option<NaiveTime>; 7] {
    let mut out = [None; 7];
    for (slot, s) in out.iter_mut().zip(settings.strv(key).iter()) {
        *slot = parse_time(s);
    }
    out
}

fn write_times(settings: &gio::Settings, key: &str, times: &[Option<NaiveTime>; 7]) {
    let strv: Vec<String> = times.iter().map(|t| format_time(*t)).collect();
    if let Err(err) = settings.set_strv(key, strv) {
        tracing::warn!(%err, key, "saving times failed");
    }
}

/// An expander with a "Same Every Day" switch and either one time row or seven.
fn times_expander(
    settings: &gio::Settings,
    title: &str,
    times_key: &'static str,
    same_key: &'static str,
) -> adw::ExpanderRow {
    let expander = adw::ExpanderRow::builder().title(title).build();
    expander.add_row(&rows::switch(settings, same_key, "Same Every Day"));
    let rows: Rc<RefCell<Vec<adw::ActionRow>>> = Rc::default();

    let summary = {
        let (settings, expander) = (settings.clone(), expander.clone());
        move || {
            let times = read_times(&settings, times_key);
            let text = if times.iter().all(Option::is_none) {
                "Off".to_string()
            } else if times.iter().all(|t| *t == times[0]) {
                format!("{} every day", format_time(times[0]))
            } else {
                "Varies by day".to_string()
            };
            expander.set_subtitle(&text);
        }
    };

    let rebuild: Rc<dyn Fn()> = Rc::new({
        let (settings, expander, rows, summary) =
            (settings.clone(), expander.clone(), rows.clone(), summary.clone());
        move || {
            for row in rows.borrow_mut().drain(..) {
                expander.remove(&row);
            }
            let times = read_times(&settings, times_key);
            let mut new_rows = Vec::new();
            if settings.boolean(same_key) {
                let s = settings.clone();
                new_rows.push(time_row("Every Day", times[0], move |t| {
                    write_times(&s, times_key, &[t; 7]);
                }));
            } else {
                for (i, day) in DAYS.iter().enumerate() {
                    let s = settings.clone();
                    new_rows.push(time_row(day, times[i], move |t| {
                        let mut all = read_times(&s, times_key);
                        all[i] = t;
                        write_times(&s, times_key, &all);
                    }));
                }
            }
            for row in &new_rows {
                expander.add_row(row);
            }
            *rows.borrow_mut() = new_rows;
            summary();
        }
    });
    rebuild();

    settings.connect_changed(Some(same_key), move |s, k| {
        if s.boolean(k) {
            let times = read_times(s, times_key);
            let first = times.iter().flatten().next().copied();
            write_times(s, times_key, &[first; 7]);
        }
        rebuild();
    });
    settings.connect_changed(Some(times_key), move |_, _| summary());
    expander
}
