# TalkFast

Schneller, schlanker Linux-Desktop-Client für den Chat von Nextcloud Talk. Er ist nativ mit Rust und GTK4/libadwaita gebaut und kommt ohne Browser-Engine aus.

**Status:** Planung und Prototypen (Meilenstein M0). Noch nicht benutzbar.

- Planung: [`PLAN.md`](PLAN.md)
- Prototyp der Chatansicht mit Messwerten: [`spikes/gtk-chat`](spikes/gtk-chat/README.md)

## Entwicklung

```sh
cargo test --workspace                          # Unit- und Mock-Tests
scripts/dev-server.sh up                        # lokales Nextcloud 35 + Talk in Docker (Port 18080)
set -a; . target/dev-server.env; set +a
cargo test -p talk-api --test live -- --ignored --test-threads=1 # Tests gegen den lokalen Server
cargo test -p talk-auth --test live -- --ignored --test-threads=1 # Login, Logout, Schlüsselbund
cargo test -p talk-core --test live -- --ignored # zwei Kerne: Chat, Lesemarker, Benachrichtigung, Neustart, Logout
scripts/dev-server.sh down                      # Container und Testdaten entfernen
```

`scripts/dev-server.sh` legt die Testnutzer `alice` und `bob` mit Zufallspasswörtern an. Die Zugangsdaten stehen in `target/dev-server.env`, das nicht eingecheckt wird.

Der Schlüsselbund-Test schreibt einen Testeintrag (Anwendung `talkfast-test`) in den Schlüsselbund der Sitzung und löscht ihn danach wieder.

### App starten

```sh
cargo run -p talkfast                           # Sprache folgt dem System (Deutsch oder Englisch)
LANGUAGE=en cargo run -p talkfast               # Englisch erzwingen
```

Voraussetzungen: GTK ≥ 4.14, libadwaita ≥ 1.5, gettext (`msgfmt`) zum Bauen, ein Secret-Service-Schlüsselbund (z. B. GNOME Keyring oder KWallet). Die App speichert ihren Cache unter `$XDG_DATA_HOME/talkfast`. Die App-ID ist `com.nbarby.TalkFast`.

### Protokoll

Die App schreibt Warnungen und fehlgeschlagene Anfragen (Methode, Pfad ohne Raum-Token, HTTP-Status; keine Query, Header oder Inhalte) nach stderr. Aus dem Startmenü oder per D-Bus gestartet, landen sie im Journal:

```sh
journalctl --user -t talkfast -e
TALKFAST_LOG=debug target/release/talkfast   # zusätzlich erfolgreiche Anfragen
```

### Performance messen

```sh
set -a; . target/dev-server.env; set +a
scripts/seed-dev-load.py                        # 200 Räume und „Lasttest“ mit 5000 Nachrichten (dauert ~20 min)
cargo build --release -p talkfast               # danach einmal in der App anmelden
kwin_wayland --virtual --no-lockscreen --socket talkfast-measure &
export WAYLAND_DISPLAY=talkfast-measure
scripts/measure-app.sh startup                  # Start bis zur Raumliste aus dem Cache
scripts/measure-app.sh scroll <token>           # Bildzeiten beim Hochscrollen
scripts/measure-app.sh idle <token>             # PSS und CPU nach 5 min mit offenem Raum
```

Gemessen wird in einem eigenen, virtuellen KWin: Ein vom Terminal verdecktes Fenster bekommt vom Compositor keine Frame-Callbacks und zeichnet nicht. `XDG_DATA_HOME` auf ein Testverzeichnis setzen, damit der Cache der Messung getrennt bleibt.

### Übersetzungen

Quelltexte sind englisch, Übersetzungen liegen in `crates/talkfast/po/`. Nach Textänderungen Vorlage und Kataloge aktualisieren:

```sh
cd crates/talkfast
xgettext --from-code=UTF-8 --language=Rust --keyword=gettext --keyword=ngettext:1,2 \
  --keyword=gettext_f --keyword=ngettext_f:1,2 --add-comments=Translators \
  --package-name=talkfast --files-from=po/POTFILES -o po/talkfast.pot
msgmerge --update --backup=none po/de.po po/talkfast.pot
```

Neue Sprachen kommen in `po/LINGUAS`.

### Testpaket bauen

```sh
scripts/package.sh
```

Baut in einem Ubuntu-24.04-Container (Docker) das Archiv
`target/dist/talkfast-<version>-x86_64.tar.gz` mit Prüfsumme. Es läuft auf Ubuntu 24.04
und neueren Distributionen (GTK 4.14, libadwaita 1.5). Das Archiv enthält `install.sh`,
das nach `~/.local` installiert, und `uninstall.sh`. `PACKAGE_LABEL=<name>` ersetzt die
Version im Dateinamen.

### Release veröffentlichen

Die Rust-Version für Releases steht in `rust-toolchain.toml` und wird bewusst angehoben.

Auf GitHub einen Release anlegen und veröffentlichen, z. B. mit dem Tag `v0.1.0-test2`.
Der Workflow `.github/workflows/release.yml` prüft dann (fmt, clippy, Tests), baut auf
Ubuntu 24.04 und hängt `talkfast-<tag>-x86_64.tar.gz` mit Prüfsumme an den Release.
Schlägt ein Schritt fehl, bleibt der Release ohne Dateien.

## Lizenz

GPL-3.0-or-later, siehe [`LICENSE`](LICENSE).
