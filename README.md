<p align="center">
  <img src="data/icons/hicolor/scalable/apps/net.dunevent.NightManager.svg" alt="NightManager icon">
</p>

# NightManager

NightManager keeps your phone from disturbing your sleep. It switches to the
settings you choose on a schedule, and when it's done it puts your day settings
back. Built for the FuriLabs FLX1s with Phosh, and usable on GNOME.

## Screenshots

<p align="center">
  <img src="docs/screenshots/main.png" height="600" alt="The list of modes">
  <img src="docs/screenshots/mode.png" height="600" alt="A mode that starts 30 minutes before sunset and ends at set times each day">
  <img src="docs/screenshots/mode-changes.png" height="600" alt="Everything a mode can change">
  <img src="docs/screenshots/preferences.png" height="600" alt="Preferences">
  <img src="docs/screenshots/find-place.png" height="600" alt="Finding a place for sunrise and sunset">
</p>

## Modes

Each mode has a name, a start and an end, the settings it changes, and its own
manual triggers. Add as many as you like, for example one that turns on
Night Light at sunset and another that silences the phone at bedtime.

### What a mode can change

* Night Light
* Automatic brightness (ambient light sensor)
* Dark style
* Accent color
* Legacy (GTK3) theme, such as [adw-gtk3](https://github.com/lassekongo83/adw-gtk3)
* Icon theme, such as [Adwaita-colors](https://github.com/dpejoh/Adwaita-colors)
* Feedback profile: Quiet or Silent
* Wallpaper: a picture, or none
* Lock screen picture, or none

Each one is optional. The value in effect when the first mode changing a
setting starts is saved, and put back when the last one changing it ends. While
several modes change the same setting, the one that started most recently
wins; when it ends, the setting goes to the next most recent one's value. A
mode starting also puts back any of its settings you changed by hand.

A wallpaper is set for both the default and the dark style, so it shows
whichever style is on. Chosen pictures are used where they are, so moving or
deleting one leaves the wallpaper without it.

Rows for features the device lacks (no feedbackd, no Night Light) are hidden.

### When a mode runs

* **Start and end:** set times for each day, either of which can be off;
  sunset or sunrise; or Night Light's own schedule. Sunset, sunrise and Night
  Light's times can be moved earlier or later by a number of minutes.
* **Location:** sunrise and sunset are worked out for the place set in
  Preferences: the last one Location Services found, a city or town you search
  for, or a latitude and longitude you enter. Without a known location, a mode set to sunset or sunrise
  doesn't start or end on its own.
* **Manual triggers:** Dark Style, Night Light, or a feedback profile changed
  from the quick settings can start or end the mode. It stays that way until
  its next scheduled change.
* **Start Now** and **End Now** on a mode's page do the same.

Night Light changes while the screen is off can leave it stuck on some phones,
so those either turn the screen on for about two seconds or wait for the
screen to come on, as set in Preferences.

## Install

### Flatpak (recommended)

| <a href="https://ajdunevent.github.io/AJHub/"><picture><source media="(prefers-color-scheme: dark)" srcset="https://ajdunevent.github.io/AJHub/badges/button-dark.svg"><img src="https://ajdunevent.github.io/AJHub/badges/button-light.svg" alt="AJHub, published with FrogPak" height="48"></picture></a> | <a href="https://furihub.github.io/repo/"><picture><source media="(prefers-color-scheme: dark)" srcset="https://furihub.github.io/repo/badges/button-dark.svg"><img src="https://furihub.github.io/repo/badges/button-light.svg" alt="FuriHub, published with FrogPak" height="48"></picture></a> |
| --- | --- |
| x86_64 & aarch64 | aarch64 only |

Open the app once after installing: it asks to start its background service at
login.

To change the theme of legacy (GTK3) Flatpak apps too, install the matching
GTK3 theme Flatpak, for example
`flatpak install flathub org.gtk.Gtk3theme.adw-gtk3 org.gtk.Gtk3theme.adw-gtk3-dark`.

### Moving from the old package

The settings and schedule of the old script-based version are imported
automatically. NightManager stays idle until the old package is removed:

```bash
sudo apt remove nightmanager
```

Then press **Check Again** in the app. If the old version was in night mode,
its saved day settings are restored at the next scheduled end.

### Moving from 0.1

The single schedule becomes a mode named "Night" in the mode list, with the
same times and settings. If it was running, it keeps running.

### If Night Light stops responding

On the FLX1s, a Night Light change made with the screen off can leave the
display's PQ service stuck. To recover without rebooting:

```bash
sudo lxc-attach -n android -- /system/bin/sh -c 'stop pq-2-2; sleep 1; start pq-2-2'
systemctl --user restart gsd-adapter pqdbus
```

## Building

For quick incremental builds, `build-aux/dev.sh` asks for the architecture,
whether to write a bundle to `dist/` and/or install it, and the build profile.
It needs `org.flatpak.Builder` (or `flatpak-builder`), and QEMU user emulation
for the other architecture.

A full build from the manifest, as the release workflow does it:

```bash
flatpak-builder --user --install --force-clean build-aux/.build build-aux/net.dunevent.NightManager.json
```

Tests:

```bash
cargo test
cargo build && tests/daemon.sh
```

`tests/sandbox-dconf.sh` checks, on a device with the Flatpak installed, that
the sandbox can read, write and watch the host's settings.

## Design

Two programs share the `nightmanager` library:

* `nightmanager-daemon`: no GTK. Started at login through the Background portal
  or on demand through D-Bus activation. It owns
  `net.dunevent.NightManager.Daemon`, keeps the schedule on a `CLOCK_REALTIME`
  timerfd, watches the trigger settings, and saves its state to
  `~/.var/app/net.dunevent.NightManager/.local/state/nightmanager/state.json`.
* `nightmanager`: the libadwaita settings window.

Host settings are reached through dconf, using a dconf GIO module built into
the Flatpak. It carries a small patch so that `DCONF_USER_CONFIG_DIR` points
its reads at the host's `~/.config/dconf`; without it, writes reach the host
but reads see only the schema defaults. The daemon checks this at startup and
won't run if a value it writes can't be read back. Trimmed copies of the gnome-settings-daemon and feedbackd schemas
are bundled because the GNOME runtime doesn't include them.

## Feedback and support

Bugs and ideas are welcome in the [issue tracker](https://dev.dunevent.net/aj/NightManager/issues). If you would like to support the work, [donations](https://dunevent.net/donate) are appreciated.

## Shout out

* [FuriLabs](https://furilabs.com) for making the FLX1s, the first mobile Linux
  phone many of us have been able to comfortably (enjoyably even!) daily drive.

## AI Disclaimer

This project has relied extensively on AI-assisted development, primarily Anthropic's Claude (various models), under human direction and manual testing.

## Credits

Place names are from [GeoNames](https://www.geonames.org), licensed under the
[Creative Commons Attribution 4.0 License](https://creativecommons.org/licenses/by/4.0/).
`build-aux/update-places.py` rebuilds `data/places.tsv.xz` from their current
data.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
