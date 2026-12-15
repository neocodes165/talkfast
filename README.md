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
cargo test -p talk-api --test live -- --ignored # Tests gegen den lokalen Server
cargo test -p talk-auth --test live -- --ignored --test-threads=1 # Login, Logout, Schlüsselbund
cargo test -p talk-core --test live -- --ignored # zwei Kerne: Chat, Lesemarker, Neustart, Logout
scripts/dev-server.sh down                      # Container und Testdaten entfernen
```

`scripts/dev-server.sh` legt die Testnutzer `alice` und `bob` mit Zufallspasswörtern an. Die Zugangsdaten stehen in `target/dev-server.env`, das nicht eingecheckt wird.

Der Schlüsselbund-Test schreibt einen Testeintrag (Anwendung `talkfast-test`) in den Schlüsselbund der Sitzung und löscht ihn danach wieder.

## Lizenz

GPL-3.0-or-later, siehe [`LICENSE`](LICENSE).
