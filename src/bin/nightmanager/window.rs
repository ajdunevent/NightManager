use std::rc::Rc;

use adw::prelude::*;
use nightmanager::config::APP_ID;

use crate::client::{Client, Status};
use crate::modes::{ClientCell, List};

struct Ui {
    client: ClientCell,
    toasts: adw::ToastOverlay,
    banner: adw::Banner,
    content: adw::PreferencesPage,
    modes: Rc<List>,
}

impl Ui {
    fn toast(&self, text: &str) {
        self.toasts.add_toast(adw::Toast::new(text));
    }

    fn client(&self) -> Option<Client> {
        self.client.borrow().clone()
    }

    fn show_status(&self, status: Status) {
        self.banner.set_revealed(status.legacy_installed);
        self.content.set_sensitive(!status.legacy_installed);
        self.modes.show(status);
    }
}

pub fn build(app: &adw::Application) -> adw::ApplicationWindow {
    let settings = gio::Settings::new(APP_ID);
    let client: ClientCell = Rc::default();

    let banner = adw::Banner::builder()
        .title("Remove the old package to start: sudo apt remove nightmanager")
        .button_label("Check Again")
        .build();
    let toasts = adw::ToastOverlay::new();
    let nav = adw::NavigationView::new();
    let modes = List::new(&settings, &nav, &toasts, &client);


    let ui = Rc::new(Ui {
        client: client.clone(),
        toasts: toasts.clone(),
        banner: banner.clone(),
        content: modes.page().clone(),
        modes,
    });

    banner.connect_button_clicked({
        let ui = ui.clone();
        move |_| {
            let Some(client) = ui.client() else { return };
            let ui = ui.clone();
            glib::spawn_future_local(async move {
                let installed = client
                    .call("CheckLegacy")
                    .await
                    .and_then(|v| v.get::<(bool,)>())
                    .is_none_or(|(b,)| b);
                if installed {
                    ui.toast("The old package is still installed");
                }
            });
        }
    });

    let primary_menu = gio::Menu::new();
    primary_menu.append(Some("Preferences"), Some("app.preferences"));
    primary_menu.append(Some("Daytime Settings…"), Some("app.daytime"));
    primary_menu.append(Some("About NightManager"), Some("app.about"));
    primary_menu.append(Some("Quit"), Some("app.quit"));
    let menu_button = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&primary_menu)
        .tooltip_text("Main Menu")
        .build();
    let header = adw::HeaderBar::new();
    header.pack_end(&menu_button);

    let content = adw::ToolbarView::new();
    content.add_top_bar(&header);
    content.add_top_bar(&banner);
    content.set_content(Some(ui.modes.page()));
    let root = adw::NavigationPage::builder()
        .title("NightManager")
        .tag("root")
        .child(&content)
        .build();
    nav.add(&root);
    toasts.set_child(Some(&nav));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("NightManager")
        .default_width(400)
        .default_height(720)
        .content(&toasts)
        .build();
    window.set_size_request(360, 294);
    add_actions(app, &window, &ui, &settings);
    crate::background::first_launch(&settings, &toasts);

    glib::spawn_future_local({
        let ui = ui.clone();
        async move {
            match Client::connect().await {
                Ok(client) => {
                    ui.show_status(client.status());
                    let weak = Rc::downgrade(&ui);
                    client.connect_changed(move |status| {
                        if let Some(ui) = weak.upgrade() {
                            ui.show_status(status);
                        }
                    });
                    *ui.client.borrow_mut() = Some(client);
                }
                Err(err) => {
                    tracing::error!(%err, "daemon unavailable");
                    ui.toast("Background service unavailable");
                }
            }
        }
    });
    window
}

fn add_actions(app: &adw::Application, window: &adw::ApplicationWindow, ui: &Rc<Ui>, settings: &gio::Settings) {
    let preferences = gio::SimpleAction::new("preferences", None);
    preferences.connect_activate({
        let (window, settings) = (window.clone(), settings.clone());
        move |_, _| crate::preferences::show(&window, &settings)
    });
    app.add_action(&preferences);
    app.set_accels_for_action("app.preferences", &["<Control>comma"]);

    let daytime = gio::SimpleAction::new("daytime", None);
    daytime.connect_activate({
        let window = window.clone();
        let ui = Rc::downgrade(ui);
        move |_, _| {
            let client = ui.upgrade().and_then(|ui| ui.client());
            crate::daytime::show(&window, client);
        }
    });
    app.add_action(&daytime);

    let about = gio::SimpleAction::new("about", None);
    about.connect_activate({
        let window = window.clone();
        move |_, _| show_about(&window)
    });
    app.add_action(&about);

    // Quit also stops the daemon; opening the app or logging in starts it.
    let quit = gio::SimpleAction::new("quit", None);
    quit.connect_activate({
        let (app, window) = (app.clone(), window.clone());
        let ui = Rc::downgrade(ui);
        move |_, _| {
            let dialog = adw::AlertDialog::new(
                Some("Quit NightManager?"),
                Some("Modes won't start or end until you open it again."),
            );
            dialog.add_responses(&[("cancel", "_Cancel"), ("quit", "_Quit")]);
            dialog.set_response_appearance("quit", adw::ResponseAppearance::Destructive);
            dialog.set_default_response(Some("cancel"));
            dialog.set_close_response("cancel");
            let (app, ui) = (app.clone(), ui.clone());
            dialog.connect_response(Some("quit"), move |_, _| {
                let app = app.clone();
                let client = ui.upgrade().and_then(|ui| ui.client());
                glib::spawn_future_local(async move {
                    if let Some(client) = client {
                        client.call_timeout("Quit", None, 3000).await;
                    }
                    app.quit();
                });
            });
            dialog.present(Some(&window));
        }
    });
    app.add_action(&quit);
    app.set_accels_for_action("app.quit", &["<Control>q"]);
}

fn show_about(parent: &adw::ApplicationWindow) {
    let about = adw::AboutWindow::builder()
        .transient_for(parent)
        .modal(true)
        .application_name("NightManager")
        .application_icon(APP_ID)
        .version(env!("CARGO_PKG_VERSION"))
        .developer_name("NightManager contributors")
        .developers(["AJ Dunevent"])
        .copyright("\u{a9} 2026 NightManager contributors")
        .license_type(gtk::License::Gpl30)
        .comments("Switch to night mode on a schedule.")
        .website("https://dev.dunevent.net/aj/NightManager")
        .issue_url("https://dev.dunevent.net/aj/NightManager/issues")
        .build();
    about.add_link("Donate", "https://dunevent.net/donate");
    about.add_acknowledgement_section(Some("With thanks to"), &["FuriLabs — for the FLX1s"]);
    about.add_legal_section(
        "Place Names",
        Some("GeoNames, https://www.geonames.org"),
        gtk::License::Custom,
        Some("Licensed under the <a href=\"https://creativecommons.org/licenses/by/4.0/\">Creative Commons Attribution 4.0 License</a>."),
    );
    about.present();
}
