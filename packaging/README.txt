TalkFast – test version
=======================

Native Linux client for the chat of Nextcloud Talk.

Requirements
- Linux x86_64 with GTK 4.14 and libadwaita 1.5 or newer,
  e.g. Ubuntu 24.04, Debian 13, Fedora 40, Arch Linux
- A keyring service (GNOME Keyring or KWallet)
- Ubuntu/Debian: sudo apt install libgtk-4-1 libadwaita-1-0

Install
    ./install.sh
installs into ~/.local. TalkFast is then in the application menu.
Run without installing: ./bin/talkfast
Turn on "Start at login" (Preferences) only after installing;
otherwise it points to the unpacked folder.

Remove
    ./uninstall.sh
First choose "Log out" in the app, so the login and the local cache are deleted.

Usage
See USER-GUIDE.md (German: USER-GUIDE.de.md) in this folder.
Ctrl+? in the app shows all keyboard shortcuts.

Reporting problems
Show the log: journalctl --user -t talkfast -e
The log contains no passwords and no message texts.

License: GPL-3.0-or-later, see LICENSE.
