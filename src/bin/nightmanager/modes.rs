//! The mode list.

use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use chrono::Local;
use nightmanager::config::{new_mode_id, mode_settings};
use nightmanager::status;

use crate::client::{Client, Status};
use crate::rows;

pub type ClientCell = Rc<RefCell<Option<Client>>>;

struct Row {
    id: String,
    row: adw::ActionRow,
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
    /// Start Now / End Now buttons on open mode pages.
    run_buttons: RefCell<Vec<(String, glib::WeakRef<gtk::Button>)>>,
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
            .label("Add Mode")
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
            run_buttons: RefCell::default(),
        });
        list.rebuild();

        let weak = Rc::downgrade(&list);
        settings.connect_changed(Some("modes"), move |_, _| {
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
        self.settings.strv("modes").iter().map(|s| s.to_string()).collect()
    }

    fn rebuild(self: &Rc<Self>) {
        for old in self.rows.borrow_mut().drain(..) {
            self.group.remove(&old.row);
        }
        let ids = self.ids();
        self.group.set_description(
            ids.is_empty()
                .then_some("Add a mode to change settings at night or at other times."),
        );
        let rows: Vec<Row> = ids.into_iter().map(|id| self.row(id)).collect();
        for r in &rows {
            self.group.add(&r.row);
        }
        *self.rows.borrow_mut() = rows;
        self.refresh();
    }

    fn row(self: &Rc<Self>, id: String) -> Row {
        let settings = mode_settings(&id);
        let row = adw::ActionRow::builder().activatable(true).build();
        settings
            .bind("name", &row, "title")
            .get_only()
            .mapping(|v, _| {
                let name = v.str().unwrap_or_default();
                Some(if name.is_empty() { "Unnamed" } else { name }.to_value())
            })
            .build();
        row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));

        let weak = Rc::downgrade(self);
        let for_row = id.clone();
        row.connect_activated(move |_| {
            if let Some(list) = weak.upgrade() {
                list.open(&for_row);
            }
        });
        Row {
            id,
            row,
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
        for r in self.rows.borrow().iter() {
            let text = status
                .mode(&r.id)
                .map(|s| rows::capitalize(&s.detail(today, clock_24h)))
                .unwrap_or_default();
            r.row.set_subtitle(&text);
        }
        self.run_buttons.borrow_mut().retain(|(id, button)| {
            let Some(button) = button.upgrade() else {
                return false;
            };
            let running = status.mode(id).is_some_and(|s| s.running);
            button.set_label(if running { "End Now" } else { "Start Now" });
            button.set_sensitive(self.client.borrow().is_some());
            true
        });
    }

    /// A button that starts or ends the mode, following its state.
    pub fn run_button(self: &Rc<Self>, id: &str) -> gtk::Button {
        let button = gtk::Button::builder()
            .halign(gtk::Align::Center)
            .css_classes(["pill"])
            .build();
        let weak = Rc::downgrade(self);
        let for_click = id.to_string();
        button.connect_clicked(move |button| {
            if let Some(list) = weak.upgrade() {
                list.run(&for_click, button.label().as_deref() == Some("Start Now"));
            }
        });
        self.run_buttons.borrow_mut().push((id.to_string(), button.downgrade()));
        self.refresh();
        button
    }

    fn run(self: &Rc<Self>, id: &str, start: bool) {
        let Some(client) = self.client.borrow().clone() else {
            return;
        };
        let list = self.clone();
        let id = id.to_string();
        glib::spawn_future_local(async move {
            let method = if start { "StartMode" } else { "EndMode" };
            if client.call_with(method, Some(&(id,).to_variant())).await.is_none() {
                list.toasts.add_toast(adw::Toast::new("The background service didn't respond"));
            }
        });
    }

    pub fn settings(&self) -> &gio::Settings {
        &self.settings
    }

    pub fn toasts(&self) -> &adw::ToastOverlay {
        &self.toasts
    }

    pub fn nav(&self) -> &adw::NavigationView {
        &self.nav
    }

    fn open(self: &Rc<Self>, id: &str) {
        let page = crate::mode_page::page(id, self);
        self.nav.push(&page);
    }

    fn add(self: &Rc<Self>) {
        let id = new_mode_id();
        let mut ids = self.ids();
        let _ = mode_settings(&id).set_string("name", &format!("Mode {}", ids.len() + 1));
        ids.push(id.clone());
        let _ = self.settings.set_strv("modes", ids);
        self.open(&id);
    }
}
