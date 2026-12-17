# TalkFast – Bedienung

TalkFast ist ein Linux-Client nur für den Chat von Nextcloud Talk. Anrufe und Video gibt es nicht.

English version: [user-guide.md](user-guide.md)

## Installieren und starten

- Voraussetzungen und Installation: `README.txt` im Testpaket (Ubuntu 24.04 und neuer).
- Gestartet wird TalkFast über das Startmenü oder mit `talkfast` im Terminal.
- Die Sprache folgt dem System (Deutsch oder Englisch). Englisch erzwingen: `LANGUAGE=en talkfast`.

## Anmelden

1. Serveradresse eingeben, z. B. `cloud.example.org`. Eine aus dem Browser kopierte Adresse funktioniert auch.
2. **Im Browser anmelden** wählen. Der Browser öffnet die Anmeldeseite der Nextcloud. Mit Firmenkonto (SSO) leitet sie zum Identity Provider weiter.
3. Den Zugriff im Browser bestätigen. TalkFast übernimmt die Anmeldung von selbst.

Klappt das nicht: **Stattdessen mit App-Passwort anmelden** und ein App-Passwort eintragen. Es wird in der Nextcloud unter *Einstellungen → Sicherheit* erzeugt.

Die Anmeldung liegt im Schlüsselbund des Systems (GNOME Keyring oder KWallet). Ohne Schlüsselbund zeigt TalkFast „Kein Schlüsselbund verfügbar“ und speichert nichts.

## Aufbau

- **Links:** die Unterhaltungen, neueste zuerst.
  - Fett mit Zahl: ungelesene Nachrichten.
  - `@`: du wurdest erwähnt.
  - Durchgestrichene Glocke: Benachrichtigungen aus.
  - In Direktnachrichten steht der Status der anderen Person vor der Vorschau, z. B. „Abwesend“.
- **Rechts:** die geöffnete Unterhaltung mit Eingabefeld.
- **Kopfzeile des Chats:** Art der Unterhaltung, in Direktnachrichten auch Status und Statusnachricht.
- **Schmales Fenster** (unter etwa 600 Pixel): nur eine Spalte. Der Zurück-Pfeil führt zur Liste.
- **Hauptmenü** (☰ oben links): Neuer Chat, Zur Unterhaltung wechseln, Nachrichten suchen, Status, Einstellungen, Tastenkürzel, Abmelden, Beenden.

## Nachrichten

| Aktion | So geht es |
|---|---|
| Senden | Eingabetaste. Neue Zeile: Umschalt+Eingabetaste |
| Antworten | Pfeil-Symbol an der Nachricht, Eingabetaste auf einer fokussierten Nachricht oder Strg+R |
| Erwähnen | `@` und Namensanfang tippen, Vorschlag mit Tab oder Eingabetaste übernehmen |
| Reagieren | ⋮ an der Nachricht → *Reaktion hinzufügen …*. Ein Klick auf eine vorhandene Reaktion setzt oder entfernt die eigene |
| Bearbeiten | ⋮ → *Bearbeiten*, oder Pfeil hoch im leeren Eingabefeld für die letzte eigene Nachricht. Eingabetaste speichert, Escape bricht ab |
| Löschen | ⋮ → *Löschen …*. Die Nachricht verschwindet für alle |
| Text kopieren | ⋮ → *Text kopieren*. Kopiert die Nachricht so, wie sie geschrieben wurde |
| Link öffnen | Klick auf den Link oder ⋮ → *… öffnen* |

Grenzen setzt der Server: Bearbeiten geht 24 Stunden lang. Löschen geht 6 Stunden lang, falls der Server keine unbegrenzte Löschung erlaubt.

**Formatierung:** `**fett**`, `*kursiv*`, `~~durchgestrichen~~`, `` `Code` ``, Codeblöcke mit ` ``` `, Überschriften mit `#` am Zeilenanfang und Links als `[Text](https://…)`. Adressen werden von selbst zu Links.

**Links mit abweichendem Text:** Sieht der Linktext wie eine andere Adresse aus als das echte Ziel, fragt TalkFast vor dem Öffnen nach und zeigt das Ziel. Beim Überfahren mit der Maus steht das Ziel als Tooltip.

**Dateien:** Geteilte Bilder erscheinen als Vorschau, andere Dateien mit Namen. *In Nextcloud öffnen* öffnet die Datei im Browser. Dateien senden kann TalkFast nicht.

## Unterhaltungen

- **Neuer Chat** (Strg+N): *Direktnachricht* öffnet nach einem Klick auf die Person sofort den Chat. Für eine *Gruppenunterhaltung* einen Namen eingeben, Mitglieder hinzufügen, dann *Erstellen*.
- **Zur Unterhaltung wechseln** (Strg+K): Namen tippen, Eingabetaste öffnet den ersten Treffer.
- **Nachrichten suchen** (Strg+F): durchsucht alle Unterhaltungen auf dem Server, ab zwei Zeichen. Ein Treffer öffnet die Unterhaltung und springt zur Nachricht.
- **Menü der Unterhaltung** (⋮ oben rechts):
  - *Als ungelesen markieren*.
  - *Benachrichtigungen*: *Alle Nachrichten*, *Nur Erwähnungen* oder *Aus*.

  In Gruppen entscheidet ohne eigene Wahl eine Einstellung des Admins. Dann ist kein Eintrag markiert.

## Status

Hauptmenü → *Status*: *Online*, *Abwesend*, *Nicht stören* oder *Unsichtbar*. Der Haken springt erst um, wenn der Server die Änderung bestätigt. Eine Änderung im Browser zeigt TalkFast erst nach der nächsten Anmeldung.

## Benachrichtigungen, Tray und Autostart

- **Desktop-Benachrichtigungen:** für das, was der Server meldet, z. B. Erwähnungen und Direktnachrichten. Ein Klick öffnet die Unterhaltung. Für die offene, sichtbare Unterhaltung kommt keine Benachrichtigung.
- **Aktualität:**
  - Der offene Chat aktualisiert sich sofort.
  - Die Liste aktualisiert sich alle 10 Sekunden.
  - Benachrichtigungen kommen mit notify_push auf dem Server nach wenigen Sekunden, sonst nach bis zu 30 Sekunden.
- **Tray:** Schließen (X oder Strg+W) versteckt das Fenster, TalkFast läuft im Tray weiter. Ein Klick auf das Symbol holt das Fenster zurück. Beenden mit Strg+Q oder *Beenden* im Tray-Menü. Ohne Tray (z. B. GNOME ohne AppIndicator-Erweiterung) beendet Schließen die App.
- **Autostart:** *Einstellungen* (Strg+,) → *Beim Anmelden starten*. TalkFast startet dann im Hintergrund.

## Ohne Verbindung

- Ein Hinweis oben zeigt, dass keine Verbindung besteht.
- Gespeicherte Unterhaltungen bleiben lesbar.
- Neue Nachrichten warten mit „Wird gesendet …“ und gehen raus, sobald die Verbindung zurück ist.
- Scheitert das Senden endgültig, steht an der Nachricht „Nicht gesendet“ mit *Erneut senden* und *Verwerfen*.

## Tastenkürzel

Alle Kürzel zeigt auch Strg+? in der App.

| Kürzel | Aktion |
|---|---|
| Strg+K | Zur Unterhaltung wechseln |
| Strg+F | Nachrichten suchen |
| Strg+N | Neuer Chat |
| Strg+, | Einstellungen |
| Strg+? | Tastenkürzel |
| Strg+W | Fenster schließen (in den Tray) |
| Strg+Q | Beenden |
| Alt+↑ / Alt+↓ | Vorherige / nächste Unterhaltung |
| Alt+Umschalt+↑ / ↓ | Vorherige / nächste ungelesene Unterhaltung |
| F6 / Umschalt+F6 | Nächster / vorheriger Bereich: Liste, Nachrichten, Eingabefeld |
| Escape im Eingabefeld | Antworten oder Bearbeiten abbrechen, sonst zurück zur Liste |
| Eingabetaste / Umschalt+Eingabetaste | Senden / neue Zeile |
| ↑ im leeren Eingabefeld | Letzte eigene Nachricht bearbeiten |
| Strg+R | Auf die fokussierte Nachricht antworten |
| Tab oder Eingabetaste | Erwähnungsvorschlag übernehmen |

## Screenreader

- Jede Nachricht wird als Ganzes vorgelesen: Name, Uhrzeit, Text, Reaktionen.
- Zeichen- oder wortweises Lesen innerhalb einer Nachricht ist nicht möglich. Als Ersatz kopiert *Text kopieren* den vollständigen Text, etwa zum Nachlesen in einem Editor.
- Neue Nachrichten im offenen Chat werden angesagt.

## Daten und Datenschutz

- **Nachrichten-Cache:** `~/.local/share/talkfast/`, verschlüsselt. Der Schlüssel liegt im Schlüsselbund.
- **Einstellungen:** `~/.config/talkfast/settings.ini`.
- **Abmelden** (Hauptmenü): widerruft das App-Passwort auf dem Server und löscht die gespeicherten Nachrichten auf diesem Rechner.

## Probleme melden

- Das Protokoll zeigt `journalctl --user -t talkfast -e`. Es enthält keine Passwörter, Raum-Tokens oder Nachrichtentexte.
- Fehlende Symbole (leere Kästchen) kommen meist vom Icon-Theme. Mit Adwaita erscheinen sie richtig.
