use gio::prelude::*;
use nightmanager::config::{DAEMON_BUS_NAME, DAEMON_INTERFACE, DAEMON_OBJECT_PATH};

/// The GUI's view of the daemon. Creating the proxy starts the daemon through
/// D-Bus activation if it isn't running.
#[derive(Clone)]
pub struct Client {
    proxy: gio::DBusProxy,
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub legacy_installed: bool,
    /// Per mode ID.
    pub modes: Vec<(String, nightmanager::status::Status)>,
}

impl Status {
    pub fn mode(&self, id: &str) -> Option<nightmanager::status::Status> {
        self.modes.iter().find(|(i, _)| i == id).map(|(_, s)| *s)
    }
}

impl Client {
    pub async fn connect() -> anyhow::Result<Client> {
        if let Ok(bus) = gio::bus_get_future(gio::BusType::Session).await {
            replace_outdated(&bus).await;
        }
        let proxy = gio::DBusProxy::for_bus_future(
            gio::BusType::Session,
            gio::DBusProxyFlags::NONE,
            None,
            DAEMON_BUS_NAME,
            DAEMON_OBJECT_PATH,
            DAEMON_INTERFACE,
        )
        .await?;
        Ok(Client { proxy })
    }

    pub fn status(&self) -> Status {
        let b = |name: &str| {
            self.proxy
                .cached_property(name)
                .and_then(|v| v.get::<bool>())
                .unwrap_or(false)
        };
        let modes = self
            .proxy
            .cached_property("Modes")
            .and_then(|v| v.get::<Vec<(String, bool, i64, bool, bool)>>())
            .unwrap_or_default()
            .into_iter()
            .map(|(id, running, next_change, next_is_start, next_is_solar)| {
                let status = nightmanager::status::Status {
                    running,
                    next_change,
                    next_is_start,
                    next_is_solar,
                };
                (id, status)
            })
            .collect();
        Status {
            legacy_installed: b("LegacyInstalled"),
            modes,
        }
    }

    pub fn connect_changed(&self, f: impl Fn(Status) + 'static) {
        let client = self.clone();
        self.proxy
            .connect_local("g-properties-changed", false, move |_| {
                f(client.status());
                None
            });
    }

    pub fn connect_signal(&self, signal: &'static str, f: impl Fn() + 'static) -> glib::SignalHandlerId {
        self.proxy.connect_local("g-signal", false, move |args| {
            if args.get(2).and_then(|v| v.get::<String>().ok()).as_deref() == Some(signal) {
                f();
            }
            None
        })
    }

    pub fn disconnect(&self, id: glib::SignalHandlerId) {
        self.proxy.disconnect(id);
    }

    pub async fn call(&self, method: &str) -> Option<glib::Variant> {
        self.call_with(method, None).await
    }

    pub async fn call_with(&self, method: &str, args: Option<&glib::Variant>) -> Option<glib::Variant> {
        self.call_timeout(method, args, -1).await
    }

    pub async fn call_timeout(
        &self,
        method: &str,
        args: Option<&glib::Variant>,
        timeout_ms: i32,
    ) -> Option<glib::Variant> {
        match self
            .proxy
            .call_future(method, args, gio::DBusCallFlags::NONE, timeout_ms)
            .await
        {
            Ok(v) => Some(v),
            Err(err) => {
                tracing::warn!(method, %err, "daemon call failed");
                None
            }
        }
    }
}

/// A service left running from an older version is told to quit, so the one
/// installed now starts. Services from before 0.2.4 have no `Version`.
async fn replace_outdated(bus: &gio::DBusConnection) {
    let reply = bus
        .call_future(
            Some(DAEMON_BUS_NAME),
            DAEMON_OBJECT_PATH,
            "org.freedesktop.DBus.Properties",
            "Get",
            Some(&(DAEMON_INTERFACE, "Version").to_variant()),
            Some(glib::VariantTy::new("(v)").expect("valid type string")),
            gio::DBusCallFlags::NO_AUTO_START,
            5_000,
        )
        .await;
    let running = match reply {
        Ok(reply) => reply.child_value(0).as_variant().and_then(|v| v.get::<String>()),
        Err(err) => {
            let remote = gio::DBusError::remote_error(&err);
            if matches!(
                remote.as_deref(),
                Some("org.freedesktop.DBus.Error.ServiceUnknown")
                    | Some("org.freedesktop.DBus.Error.NameHasNoOwner")
            ) {
                return;
            }
            None
        }
    };
    if running.as_deref().is_some_and(|v| !is_older(v, env!("CARGO_PKG_VERSION"))) {
        return;
    }
    tracing::info!(running = running.as_deref().unwrap_or("0.2.3 or older"), "replacing an older background service");
    let quit = bus
        .call_future(
            Some(DAEMON_BUS_NAME),
            DAEMON_OBJECT_PATH,
            DAEMON_INTERFACE,
            "Quit",
            None,
            None,
            gio::DBusCallFlags::NO_AUTO_START,
            5_000,
        )
        .await;
    if quit.is_err() {
        return;
    }
    for _ in 0..100 {
        let owned = bus
            .call_future(
                Some("org.freedesktop.DBus"),
                "/org/freedesktop/DBus",
                "org.freedesktop.DBus",
                "NameHasOwner",
                Some(&(DAEMON_BUS_NAME,).to_variant()),
                Some(glib::VariantTy::new("(b)").expect("valid type string")),
                gio::DBusCallFlags::NONE,
                1_000,
            )
            .await
            .ok()
            .and_then(|reply| reply.child_value(0).get::<bool>());
        if owned != Some(true) {
            return;
        }
        glib::timeout_future(std::time::Duration::from_millis(100)).await;
    }
}

/// Compares dotted version numbers part by part, so 0.1.10 is newer than 0.1.9.
fn is_older(a: &str, b: &str) -> bool {
    let parts = |v: &str| v.split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    parts(a) < parts(b)
}

#[cfg(test)]
mod tests {
    use super::is_older;

    #[test]
    fn versions_compare_by_number() {
        assert!(is_older("0.1.9", "0.1.10"));
        assert!(is_older("0.2.3", "0.2.4"));
        assert!(!is_older("0.2.4", "0.2.4"));
        assert!(!is_older("0.2.5", "0.2.4"));
        assert!(!is_older("1.0", "0.9.9"));
    }
}
