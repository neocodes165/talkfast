#!/bin/sh
# Installs TalkFast for the current user into ~/.local (or PREFIX=...). Run from the
# unpacked archive. Needs GTK 4.14+ and libadwaita 1.5+ (Ubuntu 24.04 or newer).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
prefix=${PREFIX:-$HOME/.local}
# The path goes into the desktop and D-Bus files unquoted.
case $prefix in
    /*) ;;
    *) echo "PREFIX muss ein absoluter Pfad sein: $prefix" >&2; exit 1 ;;
esac
case $prefix in
    *[!A-Za-z0-9._/+-]*) echo "PREFIX darf nur Buchstaben, Ziffern und ._/+- enthalten: $prefix" >&2; exit 1 ;;
esac
bindir=$prefix/bin
datadir=$prefix/share

install -Dm755 "$here/bin/talkfast" "$bindir/talkfast"
for mo in "$here"/share/locale/*/LC_MESSAGES/talkfast.mo; do
    lang=$(basename "$(dirname "$(dirname "$mo")")")
    install -Dm644 "$mo" "$datadir/locale/$lang/LC_MESSAGES/talkfast.mo"
done
mkdir -p "$datadir/applications" "$datadir/dbus-1/services"
sed "s|@BINDIR@|$bindir|" "$here/share/com.nbarby.TalkFast.desktop.in" \
    > "$datadir/applications/com.nbarby.TalkFast.desktop"
sed "s|@BINDIR@|$bindir|" "$here/share/com.nbarby.TalkFast.service.in" \
    > "$datadir/dbus-1/services/com.nbarby.TalkFast.service"
command -v update-desktop-database >/dev/null 2>&1 \
    && update-desktop-database "$datadir/applications" 2>/dev/null || true

# The menu starts TalkFast over D-Bus. A session bus started before the services folder
# existed does not see the new file until it reloads its configuration.
if command -v gdbus >/dev/null 2>&1; then
    gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
        --method org.freedesktop.DBus.ReloadConfig >/dev/null 2>&1 || true
elif command -v dbus-send >/dev/null 2>&1; then
    dbus-send --session --type=method_call --dest=org.freedesktop.DBus /org/freedesktop/DBus \
        org.freedesktop.DBus.ReloadConfig >/dev/null 2>&1 || true
fi

# Autostart switched on while running from the unpacked archive points into it; it
# moves to the installed program.
autostart=${XDG_CONFIG_HOME:-$HOME/.config}/autostart/com.nbarby.TalkFast.desktop
if [ -f "$autostart" ]; then
    sed -i "s|^Exec=.*|Exec=\"$bindir/talkfast\" --background|" "$autostart"
fi

echo "TalkFast ist installiert: $bindir/talkfast"
echo "Es erscheint nach dem nächsten Anmelden oder sofort im Startmenü, je nach Desktop."
