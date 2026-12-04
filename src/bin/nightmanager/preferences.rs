//! The Preferences window.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use nightmanager::keys::COLOR_SCHEMA;

use crate::rows::{self, Choice};

pub fn show(parent: &impl IsA<gtk::Widget>, settings: &gio::Settings) {
    let dialog = adw::PreferencesDialog::builder()
        .title("Preferences")
        .content_height(640)
        .build();
    let page = adw::PreferencesPage::new();
    page.add(&crate::background::group(settings, &dialog));
    page.add(&location_group(settings, &dialog));
    page.add(&crate::screen_off::group(settings));
    dialog.add(&page);
    dialog.present(Some(parent));
}

fn location_group(settings: &gio::Settings, dialog: &adw::PreferencesDialog) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title("Location")
        .description("Used to determine sunset and sunrise")
        .build();
    let mode = Choice::bound(
        settings,
        "location",
        "Location",
        vec![
            ("automatic".into(), "Automatic".into()),
            ("manual".into(), "Manual".into()),
        ],
    );
    let find = adw::ActionRow::builder().title("Find a Place").activatable(true).build();
    find.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
    let latitude = coordinate_row(settings, "latitude", "Latitude", "Degrees; south is negative", 90.0);
    let longitude = coordinate_row(settings, "longitude", "Longitude", "Degrees; west is negative", 180.0);
    rows::show_when(settings, "location", "manual", &find);
    rows::show_when(settings, "location", "manual", &latitude);
    rows::show_when(settings, "location", "manual", &longitude);

    // Set while a picked place's coordinates are saved, so its name stays.
    let picking = Rc::new(Cell::new(false));
    find.connect_activated({
        let (settings, dialog, picking) = (settings.clone(), dialog.downgrade(), picking.clone());
        move |_| {
            if let Some(dialog) = dialog.upgrade() {
                dialog.push_subpage(&place_picker(&settings, &dialog, &picking));
            }
        }
    });
    for key in ["latitude", "longitude"] {
        let picking = picking.clone();
        settings.connect_changed(Some(key), move |s, _| {
            if !picking.get() && !s.string("location-name").is_empty() {
                let _ = s.set_string("location-name", "");
            }
        });
    }

    let color = gio::SettingsSchemaSource::default()
        .and_then(|src| src.lookup(COLOR_SCHEMA, true))
        .filter(|schema| schema.has_key("night-light-last-coordinates"))
        .map(|_| gio::Settings::new(COLOR_SCHEMA));
    let describe = {
        let (row, settings, held) = (mode.row.clone(), settings.clone(), color.clone());
        move || {
            // Keeps the color settings alive.
            let _ = &held;
            let name = settings.string("location-name");
            let text = if settings.string("location") == "manual" {
                name.as_str()
            } else if nightmanager::sun::coordinates(&settings).is_some() {
                "From Location Services"
            } else {
                "Unknown: turn on Location Services, or enter it manually"
            };
            row.set_subtitle(text);
        }
    };
    describe();
    for key in ["location", "location-name"] {
        let describe = describe.clone();
        settings.connect_changed(Some(key), move |_, _| describe());
    }
    if let Some(color) = color {
        color.connect_changed(Some("night-light-last-coordinates"), move |_, _| describe());
    }

    group.add(&mode.row);
    group.add(&find);
    group.add(&latitude);
    group.add(&longitude);
    group
}

fn coordinate_row(settings: &gio::Settings, key: &str, title: &str, subtitle: &str, limit: f64) -> adw::SpinRow {
    let row = adw::SpinRow::with_range(-limit, limit, 0.01);
    row.set_title(title);
    row.set_subtitle(subtitle);
    row.set_digits(4);
    settings.bind(key, &row, "value").build();
    row
}

const RESULTS: usize = 30;

/// Searches the bundled place list, loaded only while this page is open.
fn place_picker(
    settings: &gio::Settings,
    dialog: &adw::PreferencesDialog,
    picking: &Rc<Cell<bool>>,
) -> adw::NavigationPage {
    let entry = gtk::SearchEntry::builder()
        .placeholder_text("City or town")
        .hexpand(true)
        .sensitive(false)
        .build();
    let entry_box = gtk::Box::builder()
        .margin_start(12)
        .margin_end(12)
        .margin_bottom(6)
        .build();
    entry_box.append(&entry);

    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .valign(gtk::Align::Start)
        .build();
    let clamp = adw::Clamp::builder()
        .child(&list)
        .margin_top(12)
        .margin_bottom(12)
        .margin_start(12)
        .margin_end(12)
        .build();
    let scrolled = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&clamp)
        .vexpand(true)
        .build();
    let loading = adw::StatusPage::builder()
        .title("Loading Places")
        .child(&gtk::Spinner::builder().spinning(true).width_request(32).height_request(32).build())
        .build();
    let empty = adw::StatusPage::builder()
        .icon_name("edit-find-symbolic")
        .title("No Places Found")
        .description("Try the nearest larger town, or enter the coordinates")
        .build();
    let stack = gtk::Stack::new();
    stack.add_named(&loading, Some("loading"));
    stack.add_named(&empty, Some("empty"));
    stack.add_named(&scrolled, Some("results"));

    let credit = gtk::Label::builder()
        .label("Place names from GeoNames")
        .css_classes(["dim-label", "caption"])
        .margin_top(6)
        .margin_bottom(6)
        .build();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&adw::HeaderBar::new());
    view.add_top_bar(&entry_box);
    view.set_content(Some(&stack));
    view.add_bottom_bar(&credit);
    let page = adw::NavigationPage::builder().title("Find a Place").child(&view).build();

    let places: Rc<RefCell<Option<crate::places::Places>>> = Rc::default();
    let search = {
        let (places, list, stack, settings, dialog, picking) =
            (places.clone(), list.clone(), stack.clone(), settings.clone(), dialog.downgrade(), picking.clone());
        move |query: &str| {
            let Some(places) = places.borrow().as_ref().map(|p| p.search(query, RESULTS)) else {
                return;
            };
            while let Some(child) = list.first_child() {
                list.remove(&child);
            }
            if query.trim().is_empty() {
                stack.set_visible_child_name("results");
                return;
            }
            stack.set_visible_child_name(if places.is_empty() { "empty" } else { "results" });
            for found in places {
                let row = adw::ActionRow::builder()
                    .title(glib::markup_escape_text(&found.name))
                    .subtitle(glib::markup_escape_text(&found.area))
                    .activatable(true)
                    .build();
                let (settings, dialog, picking) = (settings.clone(), dialog.clone(), picking.clone());
                row.connect_activated(move |_| {
                    picking.set(true);
                    let _ = settings.set_double("latitude", found.latitude);
                    let _ = settings.set_double("longitude", found.longitude);
                    let _ = settings.set_string("location-name", &found.label());
                    picking.set(false);
                    if let Some(dialog) = dialog.upgrade() {
                        dialog.pop_subpage();
                    }
                });
                list.append(&row);
            }
        }
    };
    let search = Rc::new(search);
    entry.connect_search_changed({
        let search = search.clone();
        move |e| search(&e.text())
    });
    page.connect_hidden({
        let places = places.clone();
        move |_| *places.borrow_mut() = None
    });

    let langs = crate::places::user_languages();
    glib::spawn_future_local({
        let (entry, stack) = (entry.clone(), stack.clone());
        async move {
            let path = crate::places::data_path();
            let loaded = gio::spawn_blocking(move || crate::places::Places::load(&path, &langs)).await;
            match loaded {
                Ok(Ok(loaded)) => {
                    *places.borrow_mut() = Some(loaded);
                    stack.set_visible_child_name("results");
                    entry.set_sensitive(true);
                    entry.grab_focus();
                    search(&entry.text());
                }
                Ok(Err(err)) => {
                    tracing::warn!(%err, "place list unreadable");
                    stack.set_visible_child_name("empty");
                }
                Err(_) => stack.set_visible_child_name("empty"),
            }
        }
    });
    page
}
