//! The Schedules tab.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use chrono::Local;
use nightmanager::config::{new_schedule_id, schedule_settings};
use nightmanager::status;

use crate::client::{Client, Status};
use crate::rows;

pub type ClientCell = Rc<RefCell<Option<Client>>>;

struct Row {
    id: String,
    row: adw::ActionRow,
    switch: gtk::Switch,
    /// Keeps the name binding alive.
    _settings: gio::Settings,
}

pub struct List {
    page: adw::PreferencesPage,
    group: adw::PreferencesGroup,
    rows: RefCell<Vec<Row>>,
    settings: gio::Settings,
    nav: adw::NavigationView,
    toasts: adw::ToastOverlay,
    client: ClientCell,
    status: RefCell<Status>,
    clock: Option<gio::Settings>,
    /// Set while switches show the daemon's state, so it isn't sent back.
    quiet: Cell<bool>,
}

impl List {
    pub fn new(
        settings: &gio::Settings,
        nav: &adw::NavigationView,
        toasts: &adw::ToastOverlay,
        client: &ClientCell,
    ) -> Rc<List> {
        let page = adw::PreferencesPage::new();
        let group = adw::PreferencesGroup::new();
        page.add(&group);

        let add = gtk::Button::builder()
            .label("Add Schedule")
            .halign(gtk::Align::Center)
            .css_classes(["pill"])
            .build();
        let add_group = adw::PreferencesGroup::new();
        add_group.add(&add);
        page.add(&add_group);

        let list = Rc::new(List {
            page,
            group,
            rows: RefCell::default(),
            settings: settings.clone(),
            nav: nav.clone(),
            toasts: toasts.clone(),
            client: client.clone(),
            status: RefCell::default(),
            clock: status::clock_settings(),
            quiet: Cell::new(false),
        });
        list.rebuild();

        let weak = Rc::downgrade(&list);
        settings.connect_changed(Some("schedules"), move |_, _| {
            if let Some(list) = weak.upgrade() {
                list.rebuild();
            }
        });
        if let Some(clock) = &list.clock {
            let weak = Rc::downgrade(&list);
            clock.connect_changed(Some("clock-format"), move |_, _| {
                if let Some(list) = weak.upgrade() {
                    list.refresh();
                }
            });
        }
        let weak = Rc::downgrade(&list);
        add.connect_clicked(move |_| {
            if let Some(list) = weak.upgrade() {
                list.add();
            }
        });
        list
    }

    pub fn page(&self) -> &adw::PreferencesPage {
        &self.page
    }

    fn ids(&self) -> Vec<String> {
        self.settings.strv("schedules").iter().map(|s| s.to_string()).collect()
    }

    fn rebuild(self: &Rc<Self>) {
        for old in self.rows.borrow_mut().drain(..) {
            self.group.remove(&old.row);
        }
        let ids = self.ids();
        self.group.set_description(
            ids.is_empty()
                .then_some("Add a schedule to change settings at night or at other times."),
        );
        let rows: Vec<Row> = ids.into_iter().map(|id| self.row(id)).collect();
        for r in &rows {
            self.group.add(&r.row);
        }
        *self.rows.borrow_mut() = rows;
        self.refresh();
    }

    fn row(self: &Rc<Self>, id: String) -> Row {
        let settings = schedule_settings(&id);
        let row = adw::ActionRow::builder().activatable(true).build();
        settings
            .bind("name", &row, "title")
            .get_only()
            .mapping(|v, _| {
                let name = v.str().unwrap_or_default();
                Some(if name.is_empty() { "Unnamed" } else { name }.to_value())
            })
            .build();
        let switch = gtk::Switch::builder().valign(gtk::Align::Center).build();
        row.add_suffix(&switch);
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));

        let weak = Rc::downgrade(self);
        let for_row = id.clone();
        row.connect_activated(move |_| {
            if let Some(list) = weak.upgrade() {
                list.open(&for_row);
            }
        });
        let weak = Rc::downgrade(self);
        let for_switch = id.clone();
        switch.connect_active_notify(move |s| {
            if let Some(list) = weak.upgrade() {
                if !list.quiet.get() {
                    list.toggle(&for_switch, s.is_active());
                }
            }
        });
        Row {
            id,
            row,
            switch,
            _settings: settings,
        }
    }

    pub fn show(&self, status: Status) {
        *self.status.borrow_mut() = status;
        self.refresh();
    }

    fn refresh(&self) {
        let today = Local::now().date_naive();
        let clock_24h = status::clock_24h(self.clock.as_ref());
        let status = self.status.borrow();
        self.quiet.set(true);
        for r in self.rows.borrow().iter() {
            match status.schedule(&r.id) {
                Some(s) => {
                    r.switch.set_active(s.active);
                    r.row.set_subtitle(&rows::capitalize(&s.detail(today, clock_24h)));
                }
                None => r.row.set_subtitle(""),
            }
        }
        self.quiet.set(false);
    }

    fn toggle(self: &Rc<Self>, id: &str, on: bool) {
        let Some(client) = self.client.borrow().clone() else {
            self.refresh();
            return;
        };
        let list = self.clone();
        let id = id.to_string();
        glib::spawn_future_local(async move {
            let method = if on { "StartSchedule" } else { "EndSchedule" };
            if client.call_with(method, Some(&(id,).to_variant())).await.is_none() {
                list.show(client.status());
                list.toasts.add_toast(adw::Toast::new("The background service didn't respond"));
            }
        });
    }

    fn open(self: &Rc<Self>, id: &str) {
        let page = crate::schedule_page::page(id, &self.settings, &self.toasts, &self.nav);
        self.nav.push(&page);
    }

    fn add(self: &Rc<Self>) {
        let id = new_schedule_id();
        let mut ids = self.ids();
        let _ = schedule_settings(&id).set_string("name", &format!("Schedule {}", ids.len() + 1));
        ids.push(id.clone());
        let _ = self.settings.set_strv("schedules", ids);
        self.open(&id);
    }
}
