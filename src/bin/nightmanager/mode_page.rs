//! A mode's page: its name, when it runs, what it changes and its triggers.

use std::rc::Rc;

use adw::prelude::*;
use nightmanager::config::mode_settings;

use crate::modes::List;

use crate::schedule::{END, START};

pub fn page(id: &str, list: &Rc<List>) -> adw::NavigationPage {
    let (app_settings, toasts, nav) = (list.settings(), list.toasts(), list.nav());
    let settings = mode_settings(id);
    let prefs = adw::PreferencesPage::new();

    let name = adw::EntryRow::builder().title("Name").build();
    settings.bind("name", &name, "text").build();
    let name_group = adw::PreferencesGroup::new();
    name_group.add(&name);
    prefs.add(&name_group);
    let run_group = adw::PreferencesGroup::new();
    run_group.add(&list.run_button(id));
    prefs.add(&run_group);
    prefs.add(&crate::schedule::group(&settings, app_settings, &START));
    prefs.add(&crate::schedule::group(&settings, app_settings, &END));
    prefs.add(&crate::night::group(&settings));
    prefs.add(&crate::triggers::group(&settings, toasts));

    let delete = gtk::Button::builder()
        .label("Delete Mode")
        .halign(gtk::Align::Center)
        .css_classes(["pill", "destructive-action"])
        .build();
    let delete_group = adw::PreferencesGroup::new();
    delete_group.add(&delete);
    prefs.add(&delete_group);

    let header = adw::HeaderBar::new();
    let view = adw::ToolbarView::new();
    view.add_top_bar(&header);
    view.set_content(Some(&prefs));
    let page = adw::NavigationPage::builder()
        .child(&view)
        .tag(id)
        .build();
    settings
        .bind("name", &page, "title")
        .get_only()
        .mapping(|v, _| {
            let name = v.str().unwrap_or_default();
            Some(if name.is_empty() { "Unnamed" } else { name }.to_value())
        })
        .build();

    // The name row would otherwise take focus and open the on-screen keyboard.
    page.connect_shown(|page| {
        if let Some(window) = page.root().and_downcast::<gtk::Window>() {
            GtkWindowExt::set_focus(&window, None::<&gtk::Widget>);
        }
    });

    delete.connect_clicked({
        let (id, settings, app_settings, nav) =
            (id.to_string(), settings.clone(), app_settings.clone(), nav.clone());
        move |button| {
            let dialog = adw::AlertDialog::new(
                Some(&format!("Delete “{}”?", settings.string("name"))),
                Some("Settings it changed go back to their daytime values."),
            );
            dialog.add_responses(&[("cancel", "_Cancel"), ("delete", "_Delete")]);
            dialog.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            dialog.set_default_response(Some("cancel"));
            dialog.set_close_response("cancel");
            let (id, settings, app_settings, nav) =
                (id.clone(), settings.clone(), app_settings.clone(), nav.clone());
            dialog.connect_response(None, move |_, response| {
                if response == "delete" {
                    remove(&id, &settings, &app_settings);
                    nav.pop();
                }
            });
            dialog.present(Some(button));
        }
    });
    page
}

fn remove(id: &str, settings: &gio::Settings, app_settings: &gio::Settings) {
    let ids: Vec<String> = app_settings
        .strv("modes")
        .iter()
        .filter(|s| s.as_str() != id)
        .map(|s| s.to_string())
        .collect();
    let _ = app_settings.set_strv("modes", ids);
    if let Some(schema) = settings.settings_schema() {
        for key in schema.list_keys() {
            settings.reset(&key);
        }
    }
}
