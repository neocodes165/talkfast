#!/bin/sh
# Removes what install.sh installed. Login, cache and settings stay; "Log out" in the
# app removes the login and the cache first.
set -eu
prefix=${PREFIX:-$HOME/.local}
rm -f "$prefix/bin/talkfast" \
    "$prefix/share/applications/com.nbarby.TalkFast.desktop" \
    "$prefix/share/dbus-1/services/com.nbarby.TalkFast.service" \
    "${XDG_CONFIG_HOME:-$HOME/.config}/autostart/com.nbarby.TalkFast.desktop"
rm -f "$prefix"/share/locale/*/LC_MESSAGES/talkfast.mo
echo "TalkFast ist entfernt."
