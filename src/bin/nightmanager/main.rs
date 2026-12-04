mod background;
mod client;
mod daytime;
mod night;
mod pictures;
mod places;
mod preferences;
mod rows;
mod schedule;
mod mode_page;
mod modes;
mod screen_off;
mod time_row;
mod triggers;
mod window;

use adw::prelude::*;
use nightmanager::config::APP_ID;

fn main() -> glib::ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(|app| {
        if let Some(window) = app.active_window() {
            window.present();
            return;
        }
        window::build(app).present();
    });
    app.run()
}
