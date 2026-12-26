#!/usr/bin/env bash
# Runs nightmanager-daemon on a private session bus with its own dconf database
# and checks what it does to the host settings.
#
#   cargo build && tests/daemon.sh

set -u
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(dirname "$HERE")
DAEMON="$ROOT/target/debug/nightmanager-daemon"
APP=net.dunevent.NightManager
SCHEMA_S=net.dunevent.NightManager.Mode
SCH="$SCHEMA_S:/net/dunevent/NightManager/modes/night/"
DEST=(--dest net.dunevent.NightManager.Daemon --object-path /net/dunevent/NightManager/Daemon)
IFACE=net.dunevent.NightManager.Daemon

PASS=0
FAIL=0
PIDS=()
DAEMON_PID=""

WORK=$(mktemp -d)
mkdir -p "$WORK/schemas"
cp "$ROOT"/data/*.gschema.xml "$ROOT"/data/schemas/*.gschema.xml "$WORK/schemas/"
glib-compile-schemas "$WORK/schemas" || exit 1
read -ra GIO_FLAGS <<<"$(pkg-config --cflags --libs gio-2.0)"
gcc -o "$WORK/fake-screensaver" "$HERE/fake-screensaver.c" "${GIO_FLAGS[@]}" || exit 1
gcc -o "$WORK/fake-services" "$HERE/fake-services.c" "${GIO_FLAGS[@]}" || exit 1

cleanup() {
  for p in "${PIDS[@]}" $DAEMON_PID; do kill "$p" 2>/dev/null; done
  wait 2>/dev/null
  rm -rf "$WORK"
}
trap cleanup EXIT

# new_env [bare]: "bare" leaves out the stand-ins for gsd, feedbackd and the light
# sensor, like a device without those features.
new_env() {
  local d
  d=$(mktemp -d -p "$WORK")
  export HOME="$d/home" XDG_CONFIG_HOME="$d/config" XDG_STATE_HOME="$d/state" XDG_RUNTIME_DIR="$d/run"
  export GSETTINGS_SCHEMA_DIR="$WORK/schemas" GSETTINGS_BACKEND=dconf
  mkdir -p "$HOME" "$XDG_CONFIG_HOME" "$XDG_STATE_HOME" "$XDG_RUNTIME_DIR"
  chmod 700 "$XDG_RUNTIME_DIR"
  local out
  out=$(dbus-daemon --session --fork --print-address=1 --print-pid=1)
  DBUS_SESSION_BUS_ADDRESS=$(sed -n 1p <<<"$out")
  export DBUS_SESSION_BUS_ADDRESS
  PIDS+=("$(sed -n 2p <<<"$out")")
  out=$(dbus-daemon --session --fork --print-address=1 --print-pid=1)
  DBUS_SYSTEM_BUS_ADDRESS=$(sed -n 1p <<<"$out")
  export DBUS_SYSTEM_BUS_ADDRESS
  PIDS+=("$(sed -n 2p <<<"$out")")
  if [[ ${1:-} != bare ]]; then
    "$WORK/fake-services" org.gnome.SettingsDaemon.Color org.gnome.SettingsDaemon.Power \
      org.sigxcpu.Feedback & PIDS+=("$!")
    "$WORK/fake-services" --system net.hadess.SensorProxy & PIDS+=("$!")
    sleep 0.3
  fi
  host org.gnome.desktop.interface color-scheme "'default'"
  host org.gnome.desktop.interface gtk-theme "'DayTheme'"
  host org.gnome.settings-daemon.plugins.color night-light-enabled false
  host org.gnome.settings-daemon.plugins.power ambient-enabled false
  host org.sigxcpu.feedbackd profile "'full'"
  # One mode like the defaults before 0.2.0, with no times unless a test
  # sets them.
  app modes "['night']"; app modes-migrated true
  sch name "'Night'"
  sch night-light true; sch ambient-light true; sch dark-style true
  sch accent-color "'slate'"; sch feedback-level "'silent'"
  sch evening-times "['', '', '', '', '', '', '']"
  sch morning-times "['', '', '', '', '', '', '']"
}

app() { gsettings set $APP "$1" "$2"; }
# sch KEY VALUE [ID]: a mode's setting; "night" is the one migrated at first start.
sch() { gsettings set "$SCHEMA_S:/net/dunevent/NightManager/modes/${3:-night}/" "$1" "$2"; }
host() { gsettings set "$1" "$2" "$3"; }
get() { gsettings get "$1" "$2"; }

start_daemon() {
  RUST_LOG=debug "$DAEMON" >>"$WORK/daemon.log" 2>&1 &
  DAEMON_PID=$!
  for _ in $(seq 1 50); do
    gdbus introspect --session "${DEST[@]}" >/dev/null 2>&1 && break
    sleep 0.1
  done
  sleep 0.3
}

stop_daemon() { kill "$DAEMON_PID" 2>/dev/null; wait "$DAEMON_PID" 2>/dev/null; DAEMON_PID=""; }
call() { gdbus call --session "${DEST[@]}" --method "$IFACE.$1" >/dev/null; sleep 0.4; }
prop() {
  gdbus call --session "${DEST[@]}" --method org.freedesktop.DBus.Properties.Get "$IFACE" "$1" \
    | sed -E 's/^\(<(.*)>,\)$/\1/'
}

check() {
  local desc=$1 expected=$2 got=$3
  if [[ $got == "$expected" ]]; then
    PASS=$((PASS + 1)); printf 'PASS  %s\n' "$desc"
  else
    FAIL=$((FAIL + 1)); printf 'FAIL  %s\n      expected: %s\n      got:      %s\n' "$desc" "$expected" "$got"
  fi
}

# An `as` value with only the weekday of now+<offset> set, to that time.
slot() {
  local when="$1" day time list=()
  day=$(( $(date -d "$when" +%u) - 1 ))
  time=$(date -d "$when" +%H:%M)
  for i in 0 1 2 3 4 5 6; do
    if [[ $i -eq $day ]]; then list+=("'$time'"); else list+=("''"); fi
  done
  local IFS=,
  echo "[${list[*]}]"
}

echo "-- schedule start and end"
new_env; start_daemon
sch evening-times "$(slot '-10 min')"; sleep 0.8
check "night starts at a past evening boundary" "true" "$(prop Running)"
check "dark style" "'prefer-dark'" "$(get org.gnome.desktop.interface color-scheme)"
check "night light" "true" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
check "automatic brightness" "true" "$(get org.gnome.settings-daemon.plugins.power ambient-enabled)"
check "feedback silent" "'silent'" "$(get org.sigxcpu.feedbackd profile)"
sch morning-times "$(slot '-1 min')"; sleep 0.8
check "night ends at a later morning boundary" "false" "$(prop Running)"
check "dark style restored" "'default'" "$(get org.gnome.desktop.interface color-scheme)"
check "night light restored" "false" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
check "brightness restored" "false" "$(get org.gnome.settings-daemon.plugins.power ambient-enabled)"
check "feedback restored" "'full'" "$(get org.sigxcpu.feedbackd profile)"
call StartAll; call StartAll
check "starting twice keeps the first day values" "true" "$(prop Running)"
call EndAll
check "and restores them" "'default'" "$(get org.gnome.desktop.interface color-scheme)"
stop_daemon

echo "-- manual triggers"
new_env; start_daemon
sch trigger-dark-style true; sleep 0.4
call StartAll
host org.gnome.desktop.interface color-scheme "'prefer-light'"; sleep 0.5
check "leaving dark style ends night mode" "false" "$(prop Running)"
check "other settings restored" "'full'" "$(get org.sigxcpu.feedbackd profile)"
host org.gnome.desktop.interface color-scheme "'prefer-dark'"; sleep 0.5
check "choosing dark style starts night mode" "true" "$(prop Running)"
call EndAll
sch trigger-dark-style false
sch trigger-feedback "['quiet', 'silent']"; sleep 0.4
host org.sigxcpu.feedbackd profile "'quiet'"; sleep 0.5
check "Not Full trigger starts on quiet" "true" "$(prop Running)"
check "night level applied" "'silent'" "$(get org.sigxcpu.feedbackd profile)"
host org.sigxcpu.feedbackd profile "'quiet'"; sleep 0.5
check "move within the group keeps night mode" "true" "$(prop Running)"
host org.sigxcpu.feedbackd profile "'full'"; sleep 0.5
check "Full ends night mode" "false" "$(prop Running)"
stop_daemon

echo "-- configuration changes during the night"
new_env; start_daemon
call StartAll
sch dark-style false; sleep 0.6
check "dropped behavior restored at once" "'default'" "$(get org.gnome.desktop.interface color-scheme)"
check "night mode still on" "true" "$(prop Running)"
sch gtk-theme "'Late'"; sleep 0.6
check "new behavior applied at once" "'Late'" "$(get org.gnome.desktop.interface gtk-theme)"
call EndAll
check "and restored with the rest" "'DayTheme'" "$(get org.gnome.desktop.interface gtk-theme)"
stop_daemon

echo "-- restart keeps the night"
new_env; start_daemon
call StartAll; stop_daemon; start_daemon
check "active after restart" "true" "$(prop Running)"
call EndAll
check "day values restored after restart" "'default'" "$(get org.gnome.desktop.interface color-scheme)"
stop_daemon

echo "-- version and handover to a newer service"
new_env; start_daemon
check "reports its version" "'$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)'" "$(prop Version)"
call StartAll
host org.gnome.desktop.interface color-scheme "'prefer-light'"; sleep 0.4
OLD_PID=$DAEMON_PID
RUST_LOG=debug "$DAEMON" --gapplication-replace >>"$WORK/daemon.log" 2>&1 &
DAEMON_PID=$!; sleep 1.5
check "the old service quits" "gone" "$(kill -0 "$OLD_PID" 2>/dev/null && echo running || echo gone)"
check "the new one owns the name" "yes" "$(prop Version >/dev/null 2>&1 && kill -0 "$DAEMON_PID" 2>/dev/null && echo yes || echo no)"
check "modes keep running" "true" "$(prop Running)"
check "a setting changed by hand is kept" "'prefer-light'" "$(get org.gnome.desktop.interface color-scheme)"
call EndAll
check "day values restored by the new service" "'default'" "$(get org.gnome.desktop.interface color-scheme)"
stop_daemon

echo "-- quitting waits for a brief screen wake"
new_env
"$WORK/fake-screensaver" active & PIDS+=("$!"); sleep 0.5
start_daemon
gdbus call --session "${DEST[@]}" --method "$IFACE.StartAll" >/dev/null
gdbus call --session "${DEST[@]}" --method "$IFACE.Quit" >/dev/null; sleep 0.5
check "still running while the screen is awake" "running" "$(kill -0 "$DAEMON_PID" 2>/dev/null && echo running || echo gone)"
sleep 3
check "quits once the wake is done" "gone" "$(kill -0 "$DAEMON_PID" 2>/dev/null && echo running || echo gone)"
check "Night Light was applied first" "true" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
DAEMON_PID=""

echo "-- Night Light waits for the screen"
new_env
"$WORK/fake-screensaver" active & PIDS+=("$!"); sleep 0.5
app screen-off-mode "'wait'"; start_daemon
call StartAll
check "other settings applied with the screen off" "'prefer-dark'" "$(get org.gnome.desktop.interface color-scheme)"
check "Night Light held while off" "false" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
gdbus call --session --dest org.gnome.ScreenSaver --object-path /org/gnome/ScreenSaver \
  --method test.Control.SetActive false >/dev/null; sleep 0.5
check "Night Light applied when the screen turns on" "true" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
stop_daemon

echo "-- a waiting Night Light change survives a restart"
new_env
"$WORK/fake-screensaver" active & PIDS+=("$!"); sleep 0.5
app screen-off-mode "'wait'"; start_daemon
call StartAll
check "Night Light held while off" "false" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
stop_daemon
start_daemon
check "still held after a restart with the screen off" "false" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
gdbus call --session --dest org.gnome.ScreenSaver --object-path /org/gnome/ScreenSaver \
  --method test.Control.SetActive false >/dev/null; sleep 0.5
check "applied when the screen turns on after the restart" "true" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
stop_daemon
start_daemon
check "not applied twice" "true" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
check "nothing left waiting" "yes" "$(grep -qF '"night_light_due": null' "$XDG_STATE_HOME/nightmanager/state.json" && echo yes || echo no)"
stop_daemon

echo "-- old package present"
new_env
mkdir -p "$HOME/.config/systemd/user/timers.target.wants" "$HOME/.config/nightmanager" \
  "$HOME/.config/systemd/user/nightmanager-on.timer.d" "$HOME/.config/systemd/user/nightmanager-off.timer.d" \
  "$HOME/.local/state/nightmanager"
touch "$HOME/unit"
ln -s "$HOME/unit" "$HOME/.config/systemd/user/timers.target.wants/nightmanager-on.timer"
printf 'NLT_ON=0\nBRT_ON=1\nDRK_ON=1\nLEG_ON="adw-gtk3-dark"\nACT_ON="0"\nICN_ON="0"\nFB_LEV=2\n' \
  >"$HOME/.config/nightmanager/nightmanager.conf"
printf '[Timer]\nOnCalendar=\nOnCalendar=*-*-* %s:00\n' "$(date -d '-3 min' +%H:%M)" \
  >"$HOME/.config/systemd/user/nightmanager-on.timer.d/10-override.conf"
printf '[Timer]\nOnCalendar=\nOnCalendar=*-*-* %s:00\n' "$(date -d '-1 min' +%H:%M)" \
  >"$HOME/.config/systemd/user/nightmanager-off.timer.d/10-override.conf"
printf "NLT_STATE=0\nBRT_STATE=0\nDRK_STATE='prefer-light'\nLEG_STATE='OldDay'\nACT_STATE=0\nICN_STATE=0\nFBK_STATE='full'\n" \
  >"$HOME/.local/state/nightmanager/restore.conf"
app modes-migrated false; app modes "[]"
start_daemon
check "blocked while installed" "true" "$(prop LegacyInstalled)"
check "config imported: night light off" "false" "$(get $SCH night-light)"
check "config imported: GTK3 theme" "'adw-gtk3-dark'" "$(get $SCH gtk-theme)"
check "config imported: feedback quiet" "'quiet'" "$(get $SCH feedback-level)"
check "config imported: times" "'$(date -d '-3 min' +%H:%M)'" "$(gsettings get $SCH evening-times | tr -d '[]' | cut -d, -f1)"
call StartAll
check "nothing changes while blocked" "'default'" "$(get org.gnome.desktop.interface color-scheme)"
check_legacy() { gdbus call --session "${DEST[@]}" --method "$IFACE.CheckLegacy"; sleep 0.4; }
check "still installed" "(true,)" "$(check_legacy)"
rm "$HOME/.config/systemd/user/timers.target.wants/nightmanager-on.timer"
check "removed" "(false,)" "$(check_legacy)"
check "unblocked" "false" "$(prop LegacyInstalled)"
check "old night ended with its saved day values" "'prefer-light'" "$(get org.gnome.desktop.interface color-scheme)"
check "old saved theme restored" "'OldDay'" "$(get org.gnome.desktop.interface gtk-theme)"
check "night mode off per imported schedule" "false" "$(prop Running)"
stop_daemon

echo "-- features the device lacks"
new_env bare; start_daemon
call StartAll
check "night light left alone" "false" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
check "brightness left alone" "false" "$(get org.gnome.settings-daemon.plugins.power ambient-enabled)"
check "feedback left alone" "'full'" "$(get org.sigxcpu.feedbackd profile)"
check "dark style still applied" "'prefer-dark'" "$(get org.gnome.desktop.interface color-scheme)"
call EndAll
check "day restored" "'default'" "$(get org.gnome.desktop.interface color-scheme)"
stop_daemon

echo "-- no ambient light sensor"
FAKE_NO_AMBIENT_LIGHT=1 new_env; start_daemon
call StartAll
check "brightness left alone without a sensor" "false" "$(get org.gnome.settings-daemon.plugins.power ambient-enabled)"
check "night light still applied" "true" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
call EndAll
stop_daemon

echo "-- property change signal"
new_env; start_daemon
gdbus monitor --session "${DEST[@]:0:2}" >"$WORK/props.log" 2>&1 & MON=$!
sleep 0.3
call StartAll
sleep 0.3
kill "$MON" 2>/dev/null; wait "$MON" 2>/dev/null
check "PropertiesChanged carries a{sv}" "yes" "$(grep -F "PropertiesChanged ('net.dunevent.NightManager.Daemon', {" "$WORK/props.log" | grep -qF "'Running': <true>" && echo yes || echo no)"
call EndAll
stop_daemon

echo "-- no system bus"
new_env bare
DBUS_SYSTEM_BUS_ADDRESS=unix:path=/nonexistent start_daemon
sleep 0.5
check "daemon keeps running" "running" "$(kill -0 "$DAEMON_PID" 2>/dev/null && ps -o stat= -p "$DAEMON_PID" | grep -qv Z && echo running || echo gone)"
stop_daemon

echo "-- a service appearing or leaving at night"
new_env bare
start_daemon
call StartAll
check "night light skipped without gsd" "false" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
"$WORK/fake-services" org.gnome.SettingsDaemon.Color & GSD=$!
sleep 0.6
check "night light applied once gsd appears" "true" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
kill "$GSD"; wait "$GSD" 2>/dev/null
sleep 0.4
check "night light kept when gsd leaves" "true" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
call EndAll
check "night light restored in the morning" "false" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
stop_daemon

echo "-- sunset and sunrise"
COLOR=org.gnome.settings-daemon.plugins.color
new_env; start_daemon
sch evening-times "$(slot '+1 hour')"; sleep 0.5
check "custom times aren't solar" "false" "$(prop NextIsSolar)"
host $COLOR night-light-schedule-automatic true
sch start-source "'night-light'"; sch end-source "'night-light'"; sleep 0.8
check "night light's automatic schedule is solar" "true" "$(prop NextIsSolar)"
check "next change is sunset or sunrise" "yes" "$(date -d @"$(prop NextChange | awk '{print $2}')" +%H:%M | grep -qx -e 17:15 -e 07:30 && echo yes || echo no)"
host $COLOR night-light-schedule-automatic false; sleep 0.5
check "night light's manual times aren't solar" "false" "$(prop NextIsSolar)"
stop_daemon

echo "-- several modes: the most recent wins"
ACC() { get org.gnome.desktop.interface icon-theme; }
on() { gdbus call --session "${DEST[@]}" --method "$IFACE.StartMode" "$1" >/dev/null; sleep 0.3; }
off() { gdbus call --session "${DEST[@]}" --method "$IFACE.EndMode" "$1" >/dev/null; sleep 0.3; }
new_env
host org.gnome.desktop.interface icon-theme "'blue'"
NONE="['', '', '', '', '', '', '']"
untimed() { sch evening-times "$NONE" "$1"; sch morning-times "$NONE" "$1"; }
for id in a b c; do sch name "'${id^^}'" "$id"; untimed "$id"; done
sch icon-theme "'green'" a; sch icon-theme "'purple'" b; sch icon-theme "'red'" c
app modes "['a', 'b', 'c']"
start_daemon
# Example 1: B, then A inside it.
on b; check "1: B" "'purple'" "$(ACC)"
on a; check "1: A over B" "'green'" "$(ACC)"
off a; check "1: back to B" "'purple'" "$(ACC)"
off b; check "1: day value" "'blue'" "$(ACC)"
# Example 2: C, B, A; C ends under A.
on c; on b; on a; check "2: A on top" "'green'" "$(ACC)"
off c; check "2: C ending under A changes nothing" "'green'" "$(ACC)"
off a; check "2: then B" "'purple'" "$(ACC)"
off b; check "2: day value" "'blue'" "$(ACC)"
# Example 3: B, C, A; then A, C, B end.
on b; on c; on a
off a; check "3: C after A" "'red'" "$(ACC)"
off c; check "3: B after C" "'purple'" "$(ACC)"
off b; check "3: day value" "'blue'" "$(ACC)"
check "modes listed" "yes" "$(prop Modes | grep -q "('a', false" && echo yes || echo no)"
stop_daemon

echo "-- several modes holding one key"
new_env
host org.gnome.settings-daemon.plugins.color night-light-enabled false
for id in early late; do sch night-light true "$id"; untimed "$id"; done
app modes "['early', 'late']"
start_daemon
on early; check "first holder sets it" "true" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
host org.gnome.settings-daemon.plugins.color night-light-enabled false; sleep 0.3
on late; check "a later start sets a manual change back" "true" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
off early; check "kept while another holds it" "true" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
off late; check "restored when the last lets go" "false" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
on early; on late
app modes "['early']"; sleep 0.6
check "removing a running mode releases its hold" "true" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
app modes "[]"; sleep 0.6
check "removing the last restores" "false" "$(get org.gnome.settings-daemon.plugins.color night-light-enabled)"
check "nothing running" "false" "$(prop Running)"
stop_daemon

echo "-- sunset with an offset"
minutes() { TZ=UTC date -d @"$(prop NextChange | awk '{print $2}')" +'%H %M' | awk '{print $1 * 60 + $2}'; }
between() { [[ $1 -ge $2 && $1 -le $3 ]] && echo yes || echo no; }
new_env
app location "'manual'"; app latitude 0.0; app longitude 0.0
sch start-source "'sunset'"; sch start-offset -30; sch end-source "'sunrise'"; sch end-offset 15
TZ=UTC start_daemon
call EndAll
# On the equator at longitude 0, sunset is within about 20 minutes of 18:05 UTC
# all year, and sunrise of 06:05.
check "starts 30 minutes before sunset" "yes" "$(between "$(minutes)" $((17 * 60 + 10)) $((17 * 60 + 55)))"
check "an offset isn't called sunset" "false" "$(prop NextIsSolar)"
call StartAll
check "ends 15 minutes after sunrise" "yes" "$(between "$(minutes)" $((6 * 60)) $((6 * 60 + 45)))"
call EndAll
app location "'automatic'"; sleep 0.5
check "no sunset without a known location" "0" "$(prop NextChange | awk '{print $2}')"
host $COLOR night-light-last-coordinates "(0.0, 0.0)"; sleep 0.5
check "automatic uses Night Light's last position" "yes" "$(between "$(minutes)" $((17 * 60 + 10)) $((17 * 60 + 55)))"
stop_daemon

echo "-- moving the single schedule into a mode"
new_env
app modes-migrated false; app modes "[]"
gsettings reset-recursively "$SCH" 2>/dev/null
app icon-theme "'Orange'"; app schedule-source "'night-light'"
app evening-times "['21:00', '21:00', '21:00', '21:00', '21:00', '21:00', '21:00']"
mkdir -p "$XDG_STATE_HOME/nightmanager"
printf '{"active":true,"day":{"IconTheme":"%s"},"last_boundary":%s}' "'blue'" "$(date +%s)" \
  >"$XDG_STATE_HOME/nightmanager/state.json"
start_daemon
check "mode list made" "['night']" "$(get $APP modes)"
check "values moved" "'Orange'" "$(get $SCH icon-theme)"
check "times moved" "'21:00'" "$(gsettings get $SCH evening-times | tr -d '[]' | cut -d, -f1)"
check "source moved" "'night-light'" "$(get $SCH start-source)"
check "night still running" "true" "$(prop Running)"
call EndAll
check "old day value restored" "'blue'" "$(get org.gnome.desktop.interface icon-theme)"
stop_daemon

echo "-- daytime settings"
daytime() {
  gdbus call --session "${DEST[@]}" --method "$IFACE.SetDaytime" "$1" "$2" 2>&1 | tr -d '\n'
  sleep 0.3
}
new_env; start_daemon
check "day: applied now" "(false,)" "$(daytime icon-theme "<'DayIcons'>")"
check "day: host changed" "'DayIcons'" "$(get org.gnome.desktop.interface icon-theme)"
call StartAll
gdbus monitor --session "${DEST[@]:0:2}" >"$WORK/monitor.log" 2>&1 & MON=$!
sleep 0.3
check "night: managed key waits" "(true,)" "$(daytime color-scheme "<'prefer-light'>")"
kill "$MON" 2>/dev/null; wait "$MON" 2>/dev/null
check "saved day value announced" "yes" "$(grep -q DaytimeChanged "$WORK/monitor.log" && echo yes || echo no)"
check "night: host keeps night value" "'prefer-dark'" "$(get org.gnome.desktop.interface color-scheme)"
check "night: saved value listed" "yes" "$(gdbus call --session "${DEST[@]}" --method "$IFACE.GetDaytime" \
  | grep -qF "('color-scheme', <'prefer-light'>, true)" && echo yes || echo no)"
check "night: unmanaged key applied now" "(false,)" "$(daytime gtk-theme "<'OtherTheme'>")"
check "night: unmanaged host changed" "'OtherTheme'" "$(get org.gnome.desktop.interface gtk-theme)"
check "missing key refused" "yes" "$(daytime nope "<'x'>" | grep -q InvalidArgs && echo yes || echo no)"
check "wrong type refused" "yes" "$(daytime color-scheme "<true>" | grep -q InvalidArgs && echo yes || echo no)"
call EndAll
check "morning uses the new day value" "'prefer-light'" "$(get org.gnome.desktop.interface color-scheme)"
check "unmanaged key kept" "'OtherTheme'" "$(get org.gnome.desktop.interface gtk-theme)"
stop_daemon

echo "-- wallpaper and lock screen"
BG=org.gnome.desktop.background
new_env
host $BG picture-uri "'file:///day.png'"
host $BG picture-uri-dark "'file:///day-dark.png'"
host $BG primary-color "'#123456'"
host org.gnome.desktop.screensaver picture-uri "'file:///day-lock.png'"
sch wallpaper "'image'"; sch wallpaper-image "'file:///night.png'"; sch lock-screen "'blank'"
start_daemon
call StartAll
check "night picture" "'file:///night.png'" "$(get $BG picture-uri)"
check "night picture in dark style too" "'file:///night.png'" "$(get $BG picture-uri-dark)"
check "color left alone for a picture" "'#123456'" "$(get $BG primary-color)"
check "lock screen picture cleared" "''" "$(get org.gnome.desktop.screensaver picture-uri)"
call EndAll
check "day picture restored" "'file:///day.png'" "$(get $BG picture-uri)"
check "day dark picture restored" "'file:///day-dark.png'" "$(get $BG picture-uri-dark)"
check "day lock screen restored" "'file:///day-lock.png'" "$(get org.gnome.desktop.screensaver picture-uri)"
sch wallpaper "'blank'"; sleep 0.4
call StartAll
check "no picture" "''" "$(get $BG picture-uri)"
check "no dark picture" "''" "$(get $BG picture-uri-dark)"
check "color untouched" "'#123456'" "$(get $BG primary-color)"
call EndAll
check "day picture back after no picture" "'file:///day.png'" "$(get $BG picture-uri)"
sch wallpaper "'image'"; sch wallpaper-image "''"; sleep 0.4
call StartAll
check "picture mode without a picture changes nothing" "'file:///day.png'" "$(get $BG picture-uri)"
call EndAll
stop_daemon

echo "-- quit"
new_env; start_daemon
call StartAll
call Quit
# An exited child stays a zombie until reaped, so the state is read from ps.
sleep 0.5
check "daemon exited" "gone" "$(ps -o stat= -p "$DAEMON_PID" | grep -qv Z && echo running || echo gone)"
wait "$DAEMON_PID" 2>/dev/null; DAEMON_PID=""
start_daemon
check "night still active after restart" "true" "$(prop Running)"
call EndAll
check "day restored after restart" "'default'" "$(get org.gnome.desktop.interface color-scheme)"
stop_daemon

echo
echo "== $PASS passed, $FAIL failed"
if [[ $FAIL -gt 0 ]]; then tail -n 40 "$WORK/daemon.log"; fi
[[ $FAIL -eq 0 ]]
