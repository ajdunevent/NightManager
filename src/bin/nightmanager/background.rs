//! Starting the daemon at login through the portal.

use std::time::Duration;

use adw::prelude::*;
use nightmanager::sandbox;

/// Asks the portal and records the answer. Returns a message for the user when
/// it didn't go as asked.
async fn request(settings: &gio::Settings, on: bool) -> Option<&'static str> {
    let result = glib::future_with_timeout(Duration::from_secs(120), sandbox::request_autostart(on)).await;
    let (enabled, message) = match result {
        Ok(Ok(enabled)) => (enabled, (on && !enabled).then_some("Starting at login wasn't allowed")),
        Ok(Err(err)) => {
            tracing::warn!(%err, "autostart request failed");
            (false, Some("Couldn't change starting at login"))
        }
        Err(_) => {
            tracing::warn!("autostart request got no answer");
            (false, Some("Couldn't change starting at login"))
        }
    };
    let _ = settings.set_boolean("autostart-requested", enabled);
    message
}

/// Asked once on first launch, since nothing runs after a restart without it.
pub fn first_launch(settings: &gio::Settings, toasts: &adw::ToastOverlay) {
    if settings.user_value("autostart-requested").is_some() {
        return;
    }
    let (settings, toasts) = (settings.clone(), toasts.clone());
    glib::spawn_future_local(async move {
        if let Some(message) = request(&settings, true).await {
            toasts.add_toast(adw::Toast::new(message));
        }
    });
}

pub fn group(settings: &gio::Settings, dialog: &adw::PreferencesDialog) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title("Background").build();
    let row = adw::SwitchRow::builder()
        .title("Start at Login")
        .subtitle("Needed for modes to start and end after a restart")
        .active(settings.boolean("autostart-requested"))
        .build();
    settings.connect_changed(Some("autostart-requested"), {
        let row = row.clone();
        move |s, k| row.set_active(s.boolean(k))
    });
    row.connect_active_notify({
        let (settings, dialog) = (settings.clone(), dialog.downgrade());
        move |row| {
            if !row.is_sensitive() || row.is_active() == settings.boolean("autostart-requested") {
                return;
            }
            let send = {
                let (settings, row, dialog, on) = (settings.clone(), row.clone(), dialog.clone(), row.is_active());
                move || {
                    row.set_sensitive(false);
                    let (settings, row, dialog) = (settings.clone(), row.clone(), dialog.clone());
                    glib::spawn_future_local(async move {
                        let message = request(&settings, on).await;
                        row.set_active(settings.boolean("autostart-requested"));
                        row.set_sensitive(true);
                        if let (Some(message), Some(dialog)) = (message, dialog.upgrade()) {
                            dialog.add_toast(adw::Toast::new(message));
                        }
                    });
                }
            };
            if row.is_active() {
                send();
                return;
            }
            let confirm = adw::AlertDialog::new(
                Some("Turn Off Start at Login?"),
                Some("Modes won't start or end after a restart until you open NightManager."),
            );
            confirm.add_responses(&[("cancel", "_Cancel"), ("off", "_Turn Off")]);
            confirm.set_response_appearance("off", adw::ResponseAppearance::Destructive);
            confirm.set_default_response(Some("cancel"));
            confirm.set_close_response("cancel");
            let row_back = row.clone();
            confirm.connect_response(None, move |_, response| {
                if response == "off" {
                    send();
                } else {
                    row_back.set_active(true);
                }
            });
            confirm.present(Some(row));
        }
    });
    group.add(&row);
    group
}
