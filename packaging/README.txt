TalkFast – Testversion
======================

Nativer Linux-Client für den Chat von Nextcloud Talk.

Voraussetzungen
- Linux x86_64 mit GTK 4.14 und libadwaita 1.5 oder neuer,
  z. B. Ubuntu 24.04, Debian 13, Fedora 40, Arch Linux
- Ein Schlüsselbund-Dienst (GNOME Keyring oder KWallet)
- Ubuntu/Debian: sudo apt install libgtk-4-1 libadwaita-1-0

Installieren
    ./install.sh
installiert nach ~/.local. Danach steht TalkFast im Startmenü.
Ohne Installation starten: ./bin/talkfast
Den Start beim Anmelden (Einstellungen) erst nach der Installation einschalten,
sonst zeigt er auf das entpackte Verzeichnis.

Entfernen
    ./uninstall.sh
Vorher in der App „Abmelden“ wählen, damit Anmeldung und lokaler Cache gelöscht werden.

Fehler melden
Protokoll anzeigen: journalctl --user -t talkfast -e
Das Protokoll enthält keine Passwörter und keine Nachrichtentexte.

Lizenz: GPL-3.0-or-later, siehe LICENSE.
