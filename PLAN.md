# TalkFast – Planung

Stand: 2026-12-15. Quellen stehen im Anhang. Kennzeichnung:

- **[Annahme]** – nicht an einer Quelle geprüft
- **[ungeklärt]** – Quelle fehlt oder widerspricht sich

## Entscheidungen

| Thema | Entscheidung |
|---|---|
| Barrierefreiheit | BITV 2.0 / WCAG 2.1 AA ist verbindlich. Bewusste Einschränkung: Nachrichtentext ist für Screenreader nur als ganze Nachricht lesbar (siehe Abschnitt 6) |
| UI-Toolkit | GTK4 + libadwaita (gtk4-rs), siehe Abschnitt 2 |
| Zielserver (Firmeninstanz) | Nextcloud 35.0.2.2 mit Talk 25.0.8 (geprüft über `status.php`) |
| Echtzeit auf dem Zielserver | `notify_push` installiert (Typen `files`, `activities`, `notifications`); externe Signalisierung (HPB) aktiv (`spreed.config.signaling.mode = external`); geprüft über die Capabilities |
| IdP-Anbindung | Per `user_oidc` (Login-Weiterleitung über `/apps/user_oidc/`) |
| Anmeldung | Nur Verfahren A (Login Flow v2 mit SSO) und C (App-Passwort). Verfahren B (OIDC direkt gegen den IdP) ist zurückgestellt: A funktioniert mit dem Firmen-IdP, B bräuchte Client-ID und Bearer-Prüfung beim Admin und erzeugt derzeit eine Sitzung pro Anfrage (`user_oidc` #1584). Wieder aufnehmen nur, wenn eine Richtlinie Tokens direkt vom IdP verlangt |
| Mindestversion | Nextcloud 33 / Talk 23; ältere Server lehnt der Client beim Login ab (Abschnitt 4) |
| UI-Sprachen | Deutsch und Englisch ab M1 |
| Lokaler Cache | Erlaubt, verschlüsselt mit SQLCipher; Schlüssel im Secret Service (Abschnitt 5) |
| Accounts | Ein Account gleichzeitig |
| Konversationen starten | 1:1- und Gruppenchats anlegen ist im Scope |
| Lizenz | GPL-3.0-or-later |
| App-ID | `com.nbarby.TalkFast` (Domain `nbarby.com`) |
| Vertrieb | Wird entschieden, sobald die App einen veröffentlichungsreifen Stand hat; Paketierung bis dahin nur für interne Tests |
| Testpaket | Tarball für x86_64, gebaut in Ubuntu 24.04 (läuft auf Ubuntu 24.04 und neuer), verteilt als GitHub Release. Ein GitHub-Actions-Workflow baut und prüft beim Veröffentlichen eines Releases; Dateiname mit dem Tag. Sonst weiterhin keine CI |

## 1. Zusammenfassung und Abgrenzung

TalkFast ist ein nativer Desktop-Client für Linux und nur für den Chat von Nextcloud Talk. Ziel sind ein Start in unter 1 s und wenig RAM im Leerlauf. Zum Vergleich: Der offizielle Electron-Client liegt laut seinem Issue #886 bei typisch 250–450 MB, in Einzelfällen über 1 GB. Der Client verwendet weder Browser-Engine noch WebView. Er läuft auf x86_64; ARM64 folgt später optional.

**Im Scope**
- Anmeldung (Details in Abschnitt 3, „Authentifizierung“):
  - Login Flow v2 im Systembrowser. Damit funktioniert auch SSO über den Firmen-Identity-Provider (OIDC/SAML), sofern Nextcloud an ihn angebunden ist.
  - Optional OAuth 2.0 / OIDC direkt gegen den Firmen-IdP mit Bearer-Token.
  - Manuelle Eingabe eines App-Passworts als Rückfallweg.
  - Zugangsdaten liegen im Secret Service.
- Konversationsliste mit Unread- und Mention-Zählern, Suche und Filter
- Chat:
  - Nachrichten lesen mit Historie und Pagination
  - Nachrichten senden, auf Nachrichten antworten, Mentions mit Autocomplete
  - Lesemarker setzen, als ungelesen markieren
- Optional:
  - Reaktionen
  - Dateianhänge anzeigen (Vorschau, Öffnen extern)
  - Eigene Nachrichten bearbeiten und löschen
- Neue Konversationen starten: 1:1-Chat mit einer Person, Gruppenchat mit Name und Teilnehmenden (Personen, ggf. Gruppen)
- Desktop-Benachrichtigungen, Tray-Icon, eigener Benutzerstatus (online/away/dnd)
- Lokaler Cache für schnellen Start und Lesen im Offline-Modus

**Nicht im Scope**
- Anrufe, Video, Screen-Sharing, Aufnahmen
- Dateien hochladen bzw. senden: frühestens Post-Release, da es WebDAV-Upload und eine Freigabe mit `shareType=10` braucht
- Umfragen erstellen, Bots, Matterbridge, Breakout-Rooms
- Moderation: Konversationen verwalten (Rechte, Lobby, Passwort, Teilnehmende nachträglich entfernen, Konversation löschen). Anlegen ist dagegen im Scope.
- Threads (Talk 22+, Capability `threads`), Federation-Einladungen annehmen: frühestens Beta
- Ende-zu-Ende-Verschlüsselung: Talk-Chat ist serverseitig nicht E2E-verschlüsselt (spreed#1437, offen). Für den Client gibt es nichts umzusetzen.
- Windows, macOS, Mobile

## 2. Technologie-Empfehlung

### Empfehlung

- Sprache: **Rust**.
- Struktur: ein UI-unabhängiger Kern (`talk-core`) plus eine UI-Schicht.
- UI-Toolkit: **GTK4 + libadwaita (gtk4-rs)**. Ein Spike in M0 prüft die Performance-Ziele mit GTK4. Verfehlt GTK4 sie deutlich, wird die Entscheidung neu bewertet.

**Warum nicht egui wie ZapFast?** Barrierefreiheit nach BITV 2.0 / WCAG 2.1 AA ist verbindlich.

- **GTK4** hat unter Linux die reifste AT-SPI-Anbindung:
  - `GtkAccessibleText` und `gtk_accessible_announce()` seit GTK 4.14
  - Verbesserungen bei Listen in GTK 4.18
- **egui** bindet AccessKit seit 0.34 fest ein. Folgendes ist aber offen:
  - Ob Orca unter Linux damit zuverlässig arbeitet, ist nicht belegt. Das README von egui nennt nur Windows und macOS.
  - Laut AccessKit-Repo decken die Adapter noch nicht alle Elementtypen ab.
  - **[Annahme]** In virtualisierten Listen fehlen nicht gerenderte Nachrichten im Accessibility-Tree.
- **Chat-Text:** Fontconfig, Farb-Emoji, Bidi und IME funktionieren in GTK über Pango/HarfBuzz ohne Zusatzaufwand. Bei egui gilt:
  - Farb-Emoji und Systemschriften erst seit 0.37 (Oktober 2026)
  - Bidi-Unterstützung ist unklar
- **Lange Listen:**
  - GTK4 recycelt Widgets mit `GtkListView`, `scroll_to` gibt es seit 4.12. Fractal, ein Matrix-Client auf GTK4/Rust, zeigt, dass das für Chats trägt.
  - egui hat für variable Zeilenhöhen nur die Drittanbieter-Crate `egui_virtual_list`.

### Vergleich

| Kriterium | GTK4/gtk4-rs | egui/eframe | Qt 6 (QML, C++ oder cxx-qt) |
|---|---|---|---|
| Barrierefreiheit Linux | am reifsten (AT-SPI) | AccessKit, Orca-Verhalten **[ungeklärt]** | AT-SPI-Bridge mit bekannten Listen-Bugs (QTBUG-130116) |
| Wayland/X11, Fractional Scaling | nativ, `wp_fractional_scale_v1` (offene Unschärfe-Bugs) | über winit, IME seit 0.35/0.38 verbessert | reif **[Annahme]** |
| Text (Emoji, Bidi, IME) | gelöst (Pango) | Emoji seit 0.37, Bidi **[ungeklärt]** | reif, Emoji-Handling seit Qt 6.9 |
| Idle-RAM (Anekdoten, RSS) | ~100 MB mit GPU-Renderer, ~33 MB mit `GSK_RENDERER=cairo` | ~135 MB mit GPU | ~30 MB leere Qt-Quick-App (Qt 5) |
| Idle-CPU | ereignisgetrieben | Repaint nur bei Bedarf, aber Berichte über Dauerlast | ereignisgetrieben **[Annahme]** |
| Aufwand | GObject-Boilerplate (relm4 hilft) | am schnellsten zum Prototyp; Breaking Changes je 0.x-Release | C++ und QML, oder cxx-qt vor 1.0 |
| Paketierung | Flatpak (GNOME-Runtime) ideal; AppImage umständlich | ein statisches Binary, überall einfach **[Annahme]** | KDE-Runtime; LGPL-Pflichten |

- Belastbare Messungen zu Startzeit und RAM gibt es für keinen Stack. M0 misst selbst.
- iced fällt aus: Upstream hat keine Barrierefreiheit.
- Slint ist eine Reserveoption: niedrigster RAM mit Software-Renderer und AccessKit, aber ein dünnes Ökosystem für Chat-UIs.

### Crates

Kandidaten; Versionen werden bei Projektstart aus crates.io festgelegt.

| Zweck | Crate |
|---|---|
| Async-Laufzeit | `tokio` |
| HTTP | `reqwest` (rustls) |
| JSON | `serde` / `serde_json` |
| Datenbank | `rusqlite` (gebündelt, ggf. SQLCipher) |
| WebSocket für notify_push/HPB | `tokio-tungstenite` |
| Secret Service, auch im Flatpak über Portal | `oo7` |
| OIDC (Discovery, PKCE, ID-Token-Prüfung) | `openidconnect` (baut auf `oauth2` auf; Redirect-Following im HTTP-Client abschalten, SSRF-Hinweis der Doku) |
| Systembrowser öffnen | `ashpd` (Portal OpenURI), Fallback `xdg-open` |
| Benachrichtigungen | `notify-rust`, Portal via `ashpd` |
| Tray (StatusNotifierItem ohne GTK3) | `ksni` |
| Logging | `tracing` |

- Eine fertige Rust-Crate für die Talk-API gibt es nicht. Der API-Client entsteht neu.
- Fremdcode wird nicht übernommen: Wolkenfunk (`nextcloud-talk-legacy`) steht unter AGPL-3.0, `sechat-rs` unter GPL-3.0 (laut ecosyste.ms, nicht im Repo geprüft). Beide dienen nur als Verhaltensreferenz.

## 3. Architektur

### Module (Cargo-Workspace)

| Crate | Aufgabe |
|---|---|
| `talk-api` | Typisierter HTTP-Client für OCS/Talk; liefert reine Datentypen; kennt Capabilities; Fehler-Mapping (304, 412, 426, 429, 503 Wartung) |
| `talk-auth` | Anmeldeverfahren hinter einer gemeinsamen Schnittstelle `Credentials` (Basic mit App-Passwort oder Bearer mit Refresh); Login Flow v2, OIDC mit PKCE, Keyring, Logout |
| `talk-store` | SQLite-Cache, Migrationen, Schreib-Batching, Outbox |
| `talk-sync` | Sync-Engine: Raumliste, Long-Poll des offenen Chats, notify_push/HPB, Backoff, Online/Offline |
| `talk-notify` | Benachrichtigungen aus der Notifications-API, Dedup, Desktop-Notification, Tray-Badge |
| `talk-core` | Fassade: nimmt `Command`s an, sendet `Event`s; kapselt Runtime und Threads |
| `talkfast` (App) | UI im gewählten Toolkit; View-Modelle; Tastenkürzel; Theme; i18n |

### Authentifizierung

`talk-api` kennt nur `Credentials`. Jeder Request holt den aktuellen Auth-Header dort ab. Damit sind die Verfahren austauschbar, ohne den Rest zu ändern.

| # | Verfahren | Ablauf | Voraussetzung beim Nextcloud-Admin | Status im Plan |
|---|---|---|---|---|
| A | **Login Flow v2 mit SSO** (Standard) | Systembrowser öffnet die Nextcloud-Login-Seite. Diese leitet zum Firmen-IdP weiter (OIDC über `user_oidc` oder SAML über `user_saml`). Danach liefert Nextcloud ein App-Passwort. | Nextcloud ist an den IdP angebunden; App-Passwörter bzw. Login Flow sind erlaubt. Optional `allow_multiple_user_backends=0` für die direkte Weiterleitung ohne Auswahlseite. | M1 |
| B | **OAuth 2.0 / OIDC direkt gegen den Firmen-IdP** (optional) | Authorization Code + PKCE, Systembrowser, Loopback-Redirect `http://127.0.0.1:<freier Port>` nach RFC 8252. Der Client sendet das Access-Token als `Authorization: Bearer` an die OCS-API. Refresh-Token im Keyring; Erneuerung vor Ablauf im Backend. | IdP: öffentlicher Client (ohne Secret) mit Loopback-Redirect; Audience-Mapper, der die Nextcloud-Client-ID in `aud` schreibt. Nextcloud: `user_oidc` ab 5.0.3 (Prüfung von `iss`/`aud`/`azp`), Provider mit `check-bearer=1`, optional `bearer-provisioning=1`; bei opaken Tokens `userinfo_bearer_validation`. | M2, experimentell, hinter Einstellung |
| C | **App-Passwort manuell** | Nutzer:in erzeugt es in den Nextcloud-Einstellungen und trägt es ein. | Erstellung von App-Tokens erlaubt (`auth_can_create_app_token`). | M1, Rückfallweg |

Bewertung:

- **A ist die Empfehlung.** Die Nextcloud-Desktop-Sync-App nutzt denselben Weg für SSO (seit Version 2.6).
  - Das App-Passwort hängt nicht an der Laufzeit des IdP-Tokens. Für Long-Polling ist das stabil.
  - Kehrseite: Sperrt die Firma ein Konto im IdP, bleibt das App-Passwort gültig, bis es in Nextcloud widerrufen wird **[Annahme: abhängig von der user_oidc-Konfiguration, prüfen]**. Ungenutzte App-Passwörter löscht Nextcloud nach 365 Tagen (`token_auth_token_retention`).
- **B bindet die Sitzung echt an den IdP**, hat aber derzeit einen schweren Nachteil:
  - Laut `user_oidc` Issue #1584 (offen) legt jeder Bearer-Request eine eigene Session und einen Remember-me-Token an. Bei Chat-Polling erzeugt das ständig neue Einträge unter „Geräte & Sitzungen“.
  - Weitere offene Issues: #1672 (paralleler Erst-Request eines noch nicht angelegten Users → 500), #1255 (keine Gruppen bei Bearer-Provisioning).
  - Bearer gilt laut `user_oidc` PR #1221 nur für OCS-Endpunkte, nicht für andere Routen. Talk nutzt OCS. Für Datei-Vorschauen (`/index.php/core/preview`) ist das **[ungeklärt]**.
  - Daher: B erst produktiv freischalten, wenn #1584 behoben ist oder ein Test mit dem Firmenserver zeigt, dass es vertretbar ist.
- **Der eigene OAuth2-Server von Nextcloud** (`oauth2`-App) wird **nicht** verwendet. Er unterstützt laut Admin-Doku kein PKCE und nur vertrauliche Clients. Ein Desktop-Client kann sein Secret nicht geheim halten. PKCE-PRs sind offen (server#59930, #67563).

Ablauf in der UI:

1. Server-URL eingeben (oder per Konfiguration vorbelegt, siehe Offene Punkte, Nr. 3).
2. Client liest `status.php` und die Capabilities.
3. Ist der Firmen-IdP konfiguriert, bietet der Client „Mit Firmenkonto anmelden“ an, sonst Login Flow v2.
4. Fallback-Link „App-Passwort eingeben“.

Logout:

- A/C: `DELETE /ocs/v2.php/core/apppassword`.
- B: Token-Revocation am IdP, falls dieser einen Revocation-Endpunkt anbietet (aus Discovery), und lokales Löschen.
- Schlägt der Server-Aufruf fehl, wird lokal trotzdem gelöscht.

Sicherheit:

- Der Loopback-Listener bindet nur auf `127.0.0.1`, nimmt genau einen Callback an und prüft `state`.
- Kein eingebetteter Browser (RFC 8252 §8.12).
- Tokens erscheinen nie in Logs.

### Threading-Modell

- **UI-Thread:**
  - Er führt nur das Rendering und das Anwenden von Events auf View-Modelle aus.
  - Er macht nie Netzwerk- oder Datei-I/O und nie blockierende SQLite-Zugriffe.
- **Backend-Thread:**
  - Er hat eine eigene tokio-Runtime (Multi-Thread, klein dimensioniert).
  - Sync, HTTP, WebSocket und Notifications laufen dort als Tasks.
- **DB-Thread:**
  - Ein eigener Thread mit Zugriff auf `rusqlite`, den Rest erreicht er per Channel.
  - Lesen erfolgt über eine zweite, schreibgeschützte Verbindung (WAL-Modus).
  - Schreiben erfolgt in Batches in einer Transaktion. ZapFast hat ohne Batching das 15-Fache des Archivs geschrieben.
- **Kommunikation:** ausschließlich über Channels.
  - `Command` (UI → Core): z. B. `OpenRoom`, `Send`, `LoadOlder`, `MarkRead`.
  - `Event` (Core → UI): z. B. `RoomsChanged`, `MessagesAppended`, `SyncState`.
  - Jedes Event weckt die UI (`glib::MainContext` bzw. `ctx.request_repaint()`).
  - Protokolltypen gelangen nicht in Views.
- **Kaltstart:**
  - Das Fenster rendert sofort aus dem SQLite-Snapshot: Raumliste und die letzten N Nachrichten des zuletzt offenen Raums.
  - Der Netzwerk-Sync startet parallel. Er wartet nie auf die UI und die UI nie auf ihn.

### Datenfluss

```
Server ──HTTP/WS──▶ talk-sync ──▶ talk-store (SQLite, Batch) ──▶ Event ──▶ UI-View-Modell ──▶ Render
UI ──Command──▶ talk-core ──▶ Outbox (SQLite) ──▶ talk-api POST ──▶ Bestätigung (referenceId) ──▶ Event
```

### Sync-Strategie

Gestaffelt, Auswahl über Capabilities und Erreichbarkeit.

1. **Basis, funktioniert immer:**
   - Long-Poll auf den **offenen** Chat:
     - `lookIntoFuture=1`
     - `timeout=30`: Die Doku nennt max. 60, der Code begrenzt auf 30 (siehe Abschnitt 9).
     - `limit=100`, `setReadMarker=0`, `noStatusUpdate` siehe unten
   - Raumliste:
     - inkrementell mit `modifiedSince`, aus dem Header `X-Nextcloud-Talk-Modified-Before`
     - regelmäßig eine Vollabfrage, weil Deltas keine Löschungen liefern
   - Intervalle aus Referenz-Clients:
     - Wolkenfunk: Raumliste alle 10 s inkrementell, alle 60 s voll
     - talk-android: Backoff 1 s → 60 s
     - **[Annahme]** Für die Serverlast sind diese Werte vertretbar. Im Beta-Test messen.
2. **notify_push, falls installiert** (Capability `notify_push`):
   - Ein WebSocket mit Login per App-Passwort.
   - Auf `notify_notification` folgt sofort ein Notifications-Abruf plus ein Raumlisten-Delta, entprellt bei ca. 300 ms wie in Wolkenfunk.
   - Das Raumlisten-Polling sinkt dann auf ein Sicherheitsnetz.
   - Chat-Ereignisse liefert notify_push selbst nicht.
3. **HPB-WebSocket: zurückgestellt** (geprüft an spreed `main`@01b76dd und nextcloud-spreed-signaling `master`@417d781):
   - Eine Verbindung nur mit `hello` erhält je Benutzer nur `roomlist`-Ereignisse `invite`/`disinvite`. Nachrichten und Raum-Updates gehen nur an Sitzungen, die dem Raum beigetreten sind (`server/room.go` `publishLocal`, `server/backend_server.go`; spreed `lib/Signaling/Listener.php`).
   - Ein Beitritt je Raum braucht eine eigene Verbindung und eine Talk-Sitzung. Eine aktive Sitzung unterdrückt Benachrichtigungen für den Raum (spreed `lib/Chat/Notifier.php`, `SESSION_TIMEOUT` 30 s).
   - Echtzeit für die Raumliste ist damit nicht erreichbar; es bleibt bei notify_push plus Polling. Nutzen hätte HPB nur für den offenen Chat (statt Long-Poll) und für Tippanzeigen.
4. **Fehlerfall:**
   - Ab ca. 20 s ohne Antwort gilt die Verbindung als veraltet und wird neu aufgebaut.
   - Lücken werden nachgeladen, ab mehr als 500 Nachrichten wird der Cache des Raums verworfen.
   - Beide Werte stammen aus Wolkenfunk **[Annahme: übertragbar]**.
   - Der Netzwerkstatus kommt über das NetworkManager-/Portal-Signal **[Annahme: verfügbar]**.

**Präsenz:**

- `noStatusUpdate=1` bei allen Hintergrundabfragen.
- Den Status „online“ setzt nur Nutzeraktivität: Fenster fokussiert und Eingabe.
- Das schützt vor dem Online-Status als Dauerzustand.

## 4. Talk-API-Endpunkte

Präfixe:

- **v1** = `/ocs/v2.php/apps/spreed/api/v1`
- **v4** = `/ocs/v2.php/apps/spreed/api/v4`

Alle OCS-Aufrufe:

- Header `OCS-APIRequest: true`
- `Accept: application/json`
- Basic Auth mit Login-Name und App-Passwort, bei Verfahren B `Authorization: Bearer <Access-Token>`

| Zweck | Methode + Pfad | Hinweise / Capability |
|---|---|---|
| Login starten | `POST /index.php/login/v2` | Liefert `login`-URL (im Browser öffnen) und `poll.token`/`poll.endpoint` |
| Login abfragen | `POST {poll.endpoint}` mit `token` | 404 bis fertig, 200 genau einmal mit `server`, `loginName`, `appPassword`; Token 20 min gültig |
| Logout | `DELETE /ocs/v2.php/core/apppassword` | Bei Fehler trotzdem lokal löschen |
| Serverstatus | `GET /status.php` | Erreichbarkeit, Version, Wartungsmodus vor dem Login |
| OIDC-Discovery (Verfahren B) | `GET {issuer}/.well-known/openid-configuration` | Am Firmen-IdP: Authorization-, Token-, ggf. Revocation-Endpunkt |
| OIDC-Token (Verfahren B) | `POST {token_endpoint}` | `grant_type=authorization_code` mit `code_verifier` bzw. `refresh_token` |
| Capabilities | `GET /ocs/v2.php/cloud/capabilities` | Abschnitt `spreed` (Features, `config.chat.max-length`, `read-privacy`, `typing-privacy`, `config.signaling.mode`), `notify_push` |
| Konversationsliste | `GET v4/room` | `modifiedSince`, `noStatusUpdate=1`, `includeStatus=1`; Header `X-Nextcloud-Talk-Hash` (ändert er sich, Capabilities neu laden), `X-Nextcloud-Talk-Modified-Before`, `X-Nextcloud-Talk-Federation-Invites` |
| Eine Konversation | `GET v4/room/{token}` | Brute-Force-Schutz bei vielen 404 |
| Nachrichten (Historie) | `GET v1/chat/{token}` mit `lookIntoFuture=0` | `limit` ≤ 200, `lastKnownMessageId`, Header `X-Chat-Last-Given` als nächster Offset; 304 = nichts Älteres |
| Nachrichten (neu, Long-Poll) | `GET v1/chat/{token}` mit `lookIntoFuture=1` | `timeout` ≤ 30 (Code), `setReadMarker=0`, `markNotificationsAsRead` (`chat-keep-notifications`); 304 = nichts Neues; 412 = Lobby; Header `X-Chat-Last-Common-Read` (`chat-read-status`) |
| Kontext um Nachricht | `GET v1/chat/{token}/{messageId}/context` | Sprung zu Antwort/Suchtreffer; `chat-get-context`, `limit` ≤ 100 je Richtung |
| Senden | `POST v1/chat/{token}` | `message`, `replyTo`, `referenceId` (zufälliger SHA-256-Wert für Dedup/Outbox), `silent` (`silent-send`); 413 über `max-length` |
| Bearbeiten | `PUT v1/chat/{token}/{messageId}` | `edit-messages`; nur innerhalb von 24 h |
| Löschen | `DELETE v1/chat/{token}/{messageId}` | 6 h-Grenze, ohne Grenze mit `delete-messages-unlimited` |
| Gelesen markieren | `POST v1/chat/{token}/read` | `lastReadMessage`; `chat-read-marker` |
| Ungelesen markieren | `DELETE v1/chat/{token}/read` | `chat-unread` |
| Reaktionen | `GET`/`POST`/`DELETE v1/reaction/{token}/{messageId}` | Param `reaction`; `reactions` |
| Mentions | `GET v1/chat/{token}/mentions` | `search`, `limit`; im Text `mentionId` statt `id` nutzen |
| Teilnehmende | `GET v4/room/{token}/participants` | `includeStatus=1`; nur für Mention-Kontext/Info |
| Benachrichtigungsstufe | `POST v4/room/{token}/notify` | `level` 0–3 |
| Konversation anlegen | `POST v4/room` | `roomType` 1 (1:1, `invite` = User-ID) bzw. 2 (Gruppe, `roomName`); **[Annahme: Parameter aus `conversation.md` in Erinnerung, vor M2 gegen die Doku zu Talk 25 prüfen]** |
| Teilnehmende hinzufügen | `POST v4/room/{token}/participants` | `newParticipant`, `source` (`users`, `groups` …); für Gruppen beim Anlegen **[Annahme, wie oben prüfen]** |
| Personensuche | `GET /ocs/v2.php/core/autocomplete/get` | Suche nach Personen und Gruppen für „Neuer Chat“ **[ungeklärt: Parameter, die das Talk-Web-Frontend nutzt; vor M2 prüfen]** |
| Nachrichtensuche | `GET /ocs/v2.php/search/providers/talk-message/search` | Unified Search von Nextcloud, nicht in der Talk-Doku. Gegen Talk 25 geprüft: `term`, `limit`, `cursor`; Einträge mit `title`, `subline` (Text) und `attributes.conversation`, `messageId`, `timestamp` (Strings) |
| Geteilte Medien | `GET v1/chat/{token}/share/overview` | `rich-object-list-media` (optional) |
| Datei-Vorschau | `GET /index.php/core/preview?fileId=…&x=…&y=…&a=1` | Nicht in der Talk-Doku belegt, gegen Talk 25 geprüft: funktioniert mit App-Passwort für Absender und Empfänger. Dateinachrichten haben den Text `{file}` und einen Parameter vom Typ `file` mit `id`, `name`, `size`, `mimetype`, `etag`, `link`, `preview-available`, `width`, `height` (Werte als Strings) |
| Benachrichtigungen | `GET /ocs/v2.php/apps/notifications/api/v2/notifications` | `If-None-Match` mit ETag → 304; 204 = Polling stark drosseln; Header `X-Nextcloud-User-Status: dnd` → nicht anzeigen |
| Benachrichtigung löschen | `DELETE …/notifications/{id}` | Wenn der Raum gelesen wurde |
| Benutzerstatus | `GET /ocs/v2.php/apps/user_status/api/v1/user_status`, `PUT …/user_status/status` | `statusType`: online/away/dnd/invisible/offline |
| Status anderer | `GET …/user_status/api/v1/statuses` | Optional; meist reicht `includeStatus` der Raumliste |
| notify_push | WebSocket aus `capabilities.notify_push.endpoints.websocket` | Ereignisse `notify_notification`, `notify_file`, `notify_activity` |
| HPB-Signalisierung | `GET /ocs/v2.php/apps/spreed/api/v3/signaling/settings` | Server, Ticket, `helloAuthParams` (Beta) |

### Mindestversion

- Unterstützte Nextcloud-Versionen im Dezember 2026:
  - 33: EOL 2027-02
  - 34: EOL 2027-06
  - 35: EOL 2027-09
- Talk N gehört zu Nextcloud N+10.
- Der Zielserver läuft mit Talk 25.0.8.
- **Festgelegt:** Nextcloud 33 / Talk 23 als Untergrenze, damit alle unterstützten Nextcloud-Versionen funktionieren. Funktionen werden dennoch strikt per Capability ein- und ausgeschaltet.
- Technische Untergrenze, falls ältere Server nötig sind: Talk 19 / NC 29 (`edit-messages`, `delete-messages-unlimited`, `federation-v1`).
- Ältere Server führen zu einem klaren Hinweis „Server zu alt“. Das Gleiche gilt für HTTP 426 vom Server.

## 5. Lokales Datenmodell und Cache

SQLite pro Account unter `$XDG_DATA_HOME/talkfast/<account-id>/`, mit WAL-Modus.

| Tabelle | Wichtige Spalten |
|---|---|
| `account` | id, server_url, login_name, user_id, display_name, capabilities_json, talk_hash, modified_before |
| `room` | token (PK), type, name, display_name, last_activity, unread_messages, unread_mention, last_read_message, last_common_read, notification_level, read_only, permissions, is_archived, is_favorite, status_json, last_message_id, updated_at |
| `message` | (room_token, id) PK, actor_type, actor_id, actor_display_name, timestamp, message, message_parameters_json, message_type, system_message, parent_id, reference_id, last_edit_timestamp, deleted, reactions_json, reactions_self_json |
| `room_window` | room_token, oldest_known_id, newest_known_id, has_more_older: lückenlose Bereiche je Raum, um Lücken zu erkennen |
| `outbox` | local_id, room_token, reference_id, message, reply_to, silent, state (pending/sending/failed), attempts, created_at |
| `notification_seen` | notification_id, room_token, shown_at: Dedup |
| `attachment_cache` | file_id, etag, path, size, last_access: LRU, Größenlimit |

- Indizes auf `message(room_token, id DESC)` und `room(last_activity DESC)`.
- Volltextsuche lokal über FTS5 ist optional in Beta.

### Offline-Verhalten

- Raumliste und bereits geladene Nachrichten sind ohne Netz lesbar. Ein Banner zeigt „Offline, zuletzt synchronisiert …“.
- Senden offline:
  - Die Nachricht geht in die Outbox und wird als „wird gesendet“ angezeigt.
  - Nach dem Reconnect wird gesendet, mit derselben `referenceId`.
  - Erscheint die `referenceId` im Long-Poll, wird der Outbox-Eintrag ersetzt. So entstehen keine Duplikate.
- Lesemarker offline:
  - Er wird lokal gesetzt und später übertragen.
  - Lokal gilt der höchste Wert, weil der Server nicht monoton hält (Wolkenfunk `read_high`).
- Bearbeiten, Löschen und Reaktionen sind nur online möglich.

### Datenschutz

- Chatinhalte liegen im Klartext auf dem Server. Lokal liegen sie zusätzlich in SQLite.
- **Entschieden:** SQLCipher mit zufälligem Schlüssel im Secret Service, wie bei ZapFast. Fehlt der Schlüssel, startet die App nicht stillschweigend mit einem neuen Archiv.
  - Ist der Schlüssel verloren, wird der Cache verworfen und neu vom Server geladen. Das ist ohne Datenverlust möglich, weil der Server die Quelle der Wahrheit ist. Vorher fragt die App nach.
- Das kostet Startzeit **[Annahme: gering, in M0 messen]**.
- Rückfallweg, falls SQLCipher die Ziele verfehlt oder sich nicht sauber paketieren lässt: unverschlüsselter Cache nur nach ausdrücklicher Zustimmung in den Einstellungen.
- Logs enthalten keine Nachrichtentexte, Tokens oder Passwörter.

## 6. UI-Konzept

### Layout

- **Breit:** zwei Spalten.
  - Links die Konversationsliste mit Avatar/Initialen, Name, letzter Nachricht, Zeit, Unread-Badge und Mention-Marke. Darüber Suche und Filter (Ungelesen, Favoriten, Archiv).
  - Rechts der Chat mit Kopfzeile (Name, Status, Menü), virtualisiertem Nachrichtenverlauf und Eingabefeld (mehrzeilig, Antwort-Vorschau, Mention-Popup).
- **Schmal** (z. B. halber Bildschirm): eine Spalte mit Navigation „Liste → Chat“ (`AdwNavigationSplitView` bzw. Äquivalent). Kein horizontales Scrollen.
- **Nachrichten:**
  - Aufeinanderfolgende Nachrichten derselben Person werden gruppiert.
  - Datumstrenner, Linie „Neue Nachrichten“ ab dem Lesemarker.
  - Systemnachrichten gedämpft.
  - Antworten mit zitiertem Elternteil; ein Klick springt per Context-API dorthin.
  - Reaktionen als Chips.
- **Scroll-Verhalten:**
  - Unten verankert, solange man unten ist. Beim Nachladen älterer Nachrichten bleibt die Position stabil.
  - „Nach unten“-Button mit Zähler neuer Nachrichten.

### Tastenkürzel

**[Annahme]** Vorschlag, angelehnt an verbreitete Chat-Clients.

| Kürzel | Aktion |
|---|---|
| `Ctrl+K` | Schnellwechsler für Konversationen |
| `Alt+↑/↓` | Vorherige/nächste Konversation |
| `Alt+Shift+↑/↓` | Nächste ungelesene |
| `Ctrl+F` | Suche |
| `Enter` / `Shift+Enter` | Senden / Zeilenumbruch |
| `↑` im leeren Eingabefeld | Letzte eigene Nachricht bearbeiten |
| `Ctrl+R` | Auf fokussierte Nachricht antworten |
| `Esc` | Antwort/Popup schließen, sonst Fokus zur Liste |
| `Ctrl+,` | Einstellungen |
| `Ctrl+Q` | Beenden |
| `Ctrl+W` | In den Tray schließen |
| `F6` | Zwischen Liste, Verlauf und Eingabe wechseln |

- Alle Kürzel stehen in einem Hilfe-Dialog (`Ctrl+?`).
- Kein Kürzel ohne Alternative über Menü oder Buttons.

### Themes

- Hell und dunkel folgen der System-Einstellung (`org.freedesktop.appearance.color-scheme` über das Portal). Eine manuelle Übersteuerung ist möglich.
- Hochkontrast wird respektiert.
- Systemschriftgröße und Textskalierung werden übernommen. Bei 200 % Zoom gibt es keinen Inhaltsverlust.

### Barrierefreiheit (BITV 2.0 / WCAG 2.1 AA)

- Jede Aktion ist per Tastatur erreichbar.
  - Logische Tab-Reihenfolge, sichtbarer Fokusrahmen, keine Fokusfallen.
  - Dialoge setzen den Fokus beim Öffnen und stellen ihn beim Schließen wieder her.
- Zugängliche Namen:
  - Icon-Buttons haben Namen.
  - Avatare sind dekorativ.
  - Das Unread-Badge wird als Text angesagt („3 ungelesen, 1 Erwähnung“).
- Neue Nachrichten im offenen Chat werden über eine Live-Region bzw. `gtk_accessible_announce()` angesagt, gedrosselt. Fokus und Lesemarker springen dabei nicht.
- Nachrichtenverlauf als Liste mit Elementen „Name, Zeit, Text, Reaktionen“.
- **Bewusste Einschränkung:**
  - Der Nachrichtentext wird aus Performance-Gründen von einem eigenen Widget gezeichnet, nicht von `GtkLabel` (Messwerte in `spikes/gtk-chat/README.md`).
  - Das Widget stellt keinen Accessible Text (`GtkAccessibleText`) bereit. Zeichen- und wortweises Lesen innerhalb einer Nachricht ist mit Orca daher nicht möglich.
  - Zugängliche Alternative: Jede Nachricht wird als Ganzes über das Accessible Label ihrer Zeile vorgelesen („Name, Zeit: Text“).
  - Die Funktion „Nachricht kopieren“ (Kontextmenü und Tastenkürzel) muss den Text auch ohne Markieren verfügbar machen.
  - Die Einschränkung wird in die Erklärung zur Barrierefreiheit aufgenommen.
- Auch Nachrichten außerhalb des sichtbaren Bereichs müssen erreichbar sein. Das wird in M0 je Toolkit geprüft, Abnahmekriterium.
- Kontraste:
  - Text 4,5:1, UI-Elemente 3:1.
  - Status und Unread nie nur über Farbe, sondern zusätzlich Icon oder Text.
- Formulare (Login, Einstellungen): sichtbare Labels, Fehler am Feld, verständlich formuliert.
- Prüfung mit Orca (GNOME und KDE), Accerciser und einem Kontrast-Tool. Alles, was nicht erfüllbar ist, kommt in eine Erklärung zur Barrierefreiheit, zusammen mit einer Alternative.

### Sprache

- Deutsch und Englisch ab M1, über `gettext` (im GNOME-Umfeld und auf Flathub üblich **[Annahme]**).
- Die Sprache folgt der Systemsprache, Fallback Englisch.
- Datums- und Zahlenformate nach Locale.

## 7. Performance-Ziele und Messung

Hardware-Referenz für alle Messungen ist noch festzulegen, z. B. ein Mittelklasse-Laptop, **[Annahme]**.

| Ziel | Wert | Messung |
|---|---|---|
| Kaltstart bis erstes Frame mit Inhalten aus dem Cache | < 1 s (Ziel < 500 ms) | Zeitstempel beim Prozessstart → erstes Frame mit Raumliste (Log-Marke); `hyperfine` über einen `--measure-startup`-Modus, der nach dem ersten Frame beendet; 20 Läufe nach `drop_caches` (kalt) und ohne (warm) |
| Warmstart (zweiter Aufruf) | < 150 ms bis Fenster im Vordergrund | Single-Instance-Übergabe über D-Bus |
| Idle-RAM nach 5 min, 1 Account, 200 Räume, 1 offener Chat | PSS < 100 MB (Ziel < 60 MB) | `/proc/<pid>/smaps_rollup` (PSS, nicht RSS, wegen Grafiktreiber-Mappings); Renderer-Varianten vergleichen (GSK GL/Vulkan/Cairo bzw. wgpu/glow) |
| Idle-CPU | ~0 % und keine Wakeups ohne Ereignis | `pidstat -u 1`, `powertop`; Long-Poll-Wartezeit darf keine Frames erzeugen |
| Scrollen | 60 fps bzw. Bildwiederholrate, keine Frames > 16,7 ms bei 50 000 Nachrichten | Synthetischer Chat (Generator schreibt SQLite); automatisches Scrollen; Frame-Zeiten über GTK-Inspector/Sysprof bzw. `puffin` |
| Raumwechsel | < 100 ms bis Inhalt sichtbar | Log-Zeitstempel Command → gerendert |
| Senden (lokales Echo) | < 50 ms | dito |
| Binary-/Paketgröße | wird erfasst, kein hartes Ziel | CI-Artefakt |

- Die Werte sind **[Annahme]**: Zielvorgaben, keine Messwerte.
- Messungen laufen ab M1 in CI als Regressionstest mit Toleranz, damit Verschlechterungen auffallen.

### Messung M1 (2026-12-15)

Gerät: Laptop mit Intel Core i5-1335U, 15 GB RAM, CPU-Governor `powersave`. App im Release-Build in einem virtuellen KWin (Wayland), lokaler Nextcloud 35 mit 215 Räumen und einem Raum mit 5000 Nachrichten. Ablauf in `README.md`, Abschnitt „Performance messen“.

| Ziel | Ergebnis (Median) | Bewertung |
|---|---|---|
| Start bis Raumliste aus dem Cache < 1 s (Ziel < 500 ms) | 348 ms (Vulkan), 311 ms (Cairo); erstes Fenster nach 252 / 209 ms | erreicht |
| Idle-PSS < 100 MB (Ziel < 60 MB), 5 min, offener Raum | 67,8 MB (Vulkan), 63,1 MB (Cairo) | Grenze erreicht, Ziel knapp verfehlt |
| Idle-CPU ~0 % | 0,12 % (Long-Poll und Benachrichtigungsabfrage) | erreicht |
| Scrollen ohne Ruckler | 30 s mit 1000 px/s: p99 16,7 ms, 0,1–0,4 % Bilder über 1,5× Median, kein Warten am oberen Rand | erreicht |
| Binary-Größe | 10,7 MB | erfasst |

Nicht gemessen: Kaltstart nach `drop_caches`, Warmstart über D-Bus, Raumwechsel, lokales Echo beim Senden, Scrollen bei 50 000 Nachrichten.

## 8. Meilensteine

Aufwandsschätzungen sind bewusst weggelassen. Sie folgen nach M0, wenn Toolkit und Team feststehen.

### M0 – Spike und Toolkit-Entscheidung

- Ein Wegwerf-Prototyp in GTK4 mit:
  - Fenster
  - virtualisierter Liste mit 50 000 Nachrichten unterschiedlicher Höhe und Farb-Emoji
  - Eingabefeld
- Messen: Kaltstart, PSS, Idle-CPU, Scroll-Frame-Zeiten.
- Prüfen:
  - Orca liest Liste und Nachrichten und erreicht Elemente außerhalb des sichtbaren Bereichs.
  - fcitx5/ibus mit Compose.
  - 125 % Fractional Scaling auf GNOME und KDE, Wayland und X11.
  - RTL-Text.
- Auth-Spike gegen den Firmenserver (Testkonto):
  - Leitet die Login-Flow-v2-Seite zum Firmen-IdP weiter, und liefert sie danach ein App-Passwort?
  - Blockiert eine Admin-Richtlinie App-Passwörter (`auth_can_create_app_token`)?
  - Verfahren B: Wird das IdP-Token von Nextcloud akzeptiert, und wie viele Sessions entstehen beim Long-Polling?
- HPB-Spike: Verbindung mit `hello` v2, `roomlist`-Ereignisse, Chat-Ereignisse nach Room-Join; Nebenwirkungen auf Präsenz und Benachrichtigungen beobachten.
- Repository mit `LICENSE` (GPL-3.0-or-later) anlegen; Lizenzen der Abhängigkeiten auf Verträglichkeit prüfen (z. B. mit `cargo-deny`).
- Ergebnis: Entscheidungsnotiz (ADR) mit Messwerten.

### M1 – MVP (nur lesen und senden, ein Account)

- Workspace, CI (fmt, clippy, Tests), `talk-api` mit den Basisendpunkten.
- Login Flow v2 (inkl. SSO über den Firmen-IdP), manuelles App-Passwort, Keyring, Logout; Schnittstelle `Credentials` bereits für Bearer ausgelegt.
- Capabilities-Abfrage, Prüfung der Mindestversion.
- SQLite-Schema mit SQLCipher, Migrationen, DB-Thread.
- i18n-Gerüst mit Deutsch und Englisch.
- Raumliste mit Delta- und Vollabfrage, Long-Poll auf den offenen Chat, Historie nachladen.
- Senden mit Outbox und `referenceId`, Antworten (`replyTo`).
- Lesemarker setzen; Unread-Zähler.
- Desktop-Benachrichtigungen per Notifications-API-Polling mit ETag.
- Kaltstart aus dem Cache; Offline-Banner.
- Grundlegende Barrierefreiheit (Tastatur, Namen, Fokus); hell/dunkel.
- Paket: AppImage oder Tarball für interne Tests.

### M2 – Beta

- ~~OAuth 2.0 / OIDC direkt gegen den Firmen-IdP (Verfahren B)~~: zurückgestellt, siehe „Entscheidungen“.
- Erwähnungen mit Autocomplete; Markdown-Grundformatierung, Links, Mentions als Chips.
- Reaktionen; Bearbeiten und Löschen eigener Nachrichten; Als-ungelesen-markieren.
- Dateianhänge anzeigen: Vorschau, extern öffnen (Portal OpenURI); Klärung von Preview und `messageParameters`.
- notify_push-Anbindung; Polling bleibt als Fallback. HPB-WebSocket zurückgestellt (Abschnitt 3, Sync-Strategie).
- Tray mit Badge, Single Instance, Autostart (Portal Background).
- Benutzerstatus setzen; Status in 1:1-Räumen anzeigen; Benachrichtigungsstufe je Raum.
- Neue Konversation: Dialog „Neuer Chat“ mit Personensuche; 1:1 und Gruppe (Name, Teilnehmende); bestehender 1:1-Chat wird geöffnet statt doppelt angelegt.
- Nachrichtensuche über die Unified Search des Servers (ganzer Verlauf statt nur Cache; lokale FTS5-Suche entfällt vorerst), Schnellwechsler `Ctrl+K`.
- Volle Barrierefreiheits-Prüfung mit Orca; Kontrast-Audit; Live-Regionen.
- Performance-Regressionstests in CI.
- Build für interne Tests (z. B. Flatpak-Bundle oder Tarball).

### M3 – Release 1.0

- Federation-Räume (Anzeige, Einladungen), Archiv, Threads lesend (je Capability).
- Übersetzungen de/en vollständig; Erklärung zur Barrierefreiheit.
- Paketierung: Kanäle (Flathub, `.deb`, AUR, AppImage) werden zu diesem Zeitpunkt festgelegt; reproduzierbare Release-Builds, signierte Artefakte.
- Absturzberichte nur lokal bzw. opt-in; Doku (README, Bedienhilfe, Tastenkürzel).
- Optional: ARM64-Build.

## 9. Risiken und offene Fragen

| Thema | Risiko / offene Frage | Umgang |
|---|---|---|
| Long-Poll-Timeout | Doku nennt max. 60 s, Code begrenzt auf 30 s | Mit 30 s planen, Verhalten gegen Server testen |
| Serverlast und Rate-Limits | Kein dokumentiertes Senden-Rate-Limit; 429 bei Brute-Force-Schutz (z. B. viele 404 auf Raum-Tokens); Polling vieler Clients belastet den Server | Nur den offenen Raum long-pollen; Raumliste per Delta; exponentielles Backoff; bei 429 `Retry-After` beachten **[ungeklärt: ob der Header gesendet wird]**; keine automatischen Wiederholungen auf 404 von Raum-Tokens |
| Präsenz | Jede Abfrage ohne `noStatusUpdate=1` setzt den Nutzer online | Überall `noStatusUpdate=1`; Online-Status nur bei Aktivität |
| Benachrichtigungsunterdrückung | **[ungeklärt]** Ob der Server Benachrichtigungen für Räume unterdrückt, in denen der Client per Join „aktiv“ ist, und ob ein Join für reinen Chat nötig ist | MVP ohne Join; in M2 gegen den Server testen |
| HPB-Signalisierung | Liefert ohne Raumbeitritt keine Nachrichten-Ereignisse; Beitritt unterdrückt Benachrichtigungen | Zurückgestellt; höchstens später für den offenen Chat |
| notify_push | Nicht auf jedem Server installiert; liefert keine Chat-Ereignisse; ob Talk `notify_custom` sendet, ist **[ungeklärt]** | Nur als Auslöser für Abrufe nutzen |
| Mobile-Push-Proxy | Nur FCM/APNs, für Desktop nicht nutzbar | Nicht verwenden |
| Serverversionen | Felder und Verhalten ändern sich zwischen Talk-Versionen; NC 33 ist ab 2027-02 EOL | Capability-Schalter; CI gegen NC 33/34/35; JSON tolerant parsen (unbekannte Felder ignorieren, optionale Felder) |
| Dateianhänge | Preview-Endpunkt und `messageParameters`-Format für `file` nicht in der Talk-Doku belegt; gegen Talk 25 geprüft (Abschnitt 4), kann sich in künftigen Versionen ändern | Felder tolerant lesen; ohne Vorschau bleibt der Button „In Nextcloud öffnen“ |
| E2E-Verschlüsselung | Talk-Chat ist nicht E2E-verschlüsselt (spreed#1437 offen); Anrufe ggf. schon, nicht relevant | Kein Client-Aufwand; lokalen Cache verschlüsseln (Abschnitt 5) |
| Federation | 406/422 bei föderierten Räumen ohne passende Capability bzw. bei nicht erreichbarem Remote-Server; Details zu `remoteServer` **[ungeklärt]** | Fehler verständlich anzeigen; Federation-Funktionen erst in M3 |
| Toolkit-Reife | GTK4: Unschärfe bei Fractional Scaling (offene Bugs); RAM mit GPU-Renderer | M0-Spike mit harten Kriterien; Renderer-Varianten messen; Kern UI-unabhängig halten |
| Lizenz | Projekt steht unter GPL-3.0-or-later. AGPL-Code (Wolkenfunk) wird nicht übernommen, weil das die Lizenz des Ganzen auf AGPL ändern würde | Nur Verhalten nachbauen, eigenen Code schreiben; Abhängigkeiten mit `cargo-deny` prüfen |
| SSO über Login Flow v2 | Dass die Login-Flow-Seite der `user_oidc`-Weiterleitung folgt, ist plausibel, aber nicht dokumentiert **[ungeklärt]**; Admin-Richtlinien können App-Passwörter sperren; Berichte über Abmeldungen nach ~10 min bei Desktop-Clients mit `user_oidc` (Issue #1152, offen) | Auth-Spike in M0 gegen den Firmenserver |
| OIDC-Bearer | Eine Session pro Request (`user_oidc` #1584); Token-Ablauf mitten im Long-Poll; IdP muss Loopback-Redirects mit beliebigem Port erlauben und `aud` passend setzen | Experimentell hinter Einstellung; Refresh vor Ablauf; bei 401 einmal erneuern, dann erneut anmelden lassen |
| Kontosperrung im IdP | App-Passwort (Verfahren A) bleibt evtl. gültig, bis Nextcloud es widerruft | Mit Admin klären; ggf. Verfahren B bevorzugen, sobald stabil |
| Keyring | Kein Secret-Service-Dienst aktiv (z. B. minimale WMs) | Klare Fehlermeldung mit Anleitung; kein Klartext-Fallback ohne ausdrückliche Zustimmung |

## 10. Teststrategie

- **Unit-Tests:**
  - Parsing aller Antworttypen gegen aufgezeichnete JSON-Fixtures je Talk-Version.
  - Merge-Logik der Sync-Engine: Deltas, Lücken, Outbox-Dedup per `referenceId`, monotone Lesemarker.
  - Backoff-Zustandsautomat.
- **Property-Tests (`proptest`):**
  - Beliebige Reihenfolgen von Server-Ereignissen ergeben denselben Cache-Zustand.
  - Pagination ergibt keine Lücken und keine Duplikate.
- **HTTP-Mock-Tests (`wiremock`):**
  - 304, 412, 426, 429, 503 mit Wartungs-Header.
  - Abbruch mitten im Long-Poll, langsame Antworten, Login Flow v2 inkl. Ablauf nach 20 min.
  - OIDC: Mock-IdP (Discovery, Token-Endpunkt), PKCE, falscher `state`, abgelaufenes Access-Token mit Refresh, 401 ohne gültigen Refresh-Token.
- **Integrationstest mit IdP:** Keycloak-Container als Test-IdP plus Nextcloud mit `user_oidc` (SSO über Login Flow v2 und Bearer-Validierung) **[Annahme: Keycloak als neutraler Stellvertreter für den Firmen-IdP genügt]**.
- **Integrationstests in CI:**
  - Nextcloud-Container 33, 34, 35 mit der Talk-App; Testnutzer per `occ`.
  - Echte Abläufe: Login per App-Passwort, Raum anlegen (per API in der Testvorbereitung), senden, empfangen, lesen, reagieren.
  - Optional notify_push im Container.
- **DB-Tests:** Migrationen von jeder früheren Schema-Version; Verhalten bei beschädigter Datenbank (sauberer Neuaufbau aus dem Server).
- **UI-Tests:**
  - View-Modelle ohne Toolkit testbar halten (reine Rust-Strukturen).
  - Smoke-Tests der Oberfläche über AT-SPI (z. B. dogtail) **[Annahme: im CI unter Xvfb/headless Wayland lauffähig]**. Dadurch sind sie zugleich ein Barrierefreiheits-Test, ob alle Bedienelemente einen Namen haben.
- **Manuelle Barrierefreiheits-Prüfung vor jedem Meilenstein:**
  - Checkliste nach WCAG 2.1 AA / BITV 2.0.
  - Orca auf GNOME und KDE, nur Tastatur, 200 % Zoom, Hochkontrast, schmales Fenster.
- **Performance-Tests:** wie in Abschnitt 7, automatisiert mit Schwellwerten; synthetische Datenbank mit 200 Räumen und 50 000 Nachrichten.
- **Plattform-Matrix (manuell):**
  - GNOME und KDE, jeweils Wayland und X11.
  - Flatpak und natives Paket.
  - Fractional Scaling 125/150 %, IME (fcitx5, ibus).

## Offene Punkte

1. **IdP-Produkt und Bearer-Validierung:** Entfällt, solange Verfahren B zurückgestellt ist. Nur relevant für Verfahren B. Der Nextcloud-Admin muss angeben, welcher IdP es ist und ob `check-bearer` für den `user_oidc`-Provider aktiviert werden kann. Verfahren A (Login Flow v2 mit SSO) braucht das nicht.
2. **Vertrieb:** Wird entschieden, sobald ein veröffentlichungsreifer Stand erreicht ist.
3. **Firmenspezifische Werte** (Server-URL, IdP) gehören nicht ins öffentliche Repository. Eine Vorbelegung für Firmeninstallationen erfolgt, falls gewünscht, über eine separate Konfigurationsdatei.

## Anhang: Quellen

**Talk-API** (`nextcloud/spreed`, `docs/`; identisch mit nextcloud-talk.readthedocs.io):
- `chat.md`, `conversation.md`, `capabilities.md`, `participant.md`, `reaction.md`, `constants.md`, `signaling-messages.md`, `internal-signaling.md`, `global.md`, `settings.md`, `changelog.md`
- `lib/Controller/ChatController.php` (Timeout-Grenze)

**Nextcloud Server und Apps:**
- Login Flow v2: https://docs.nextcloud.com/server/latest/developer_manual/client_apis/LoginFlow/index.html
- User Status: https://docs.nextcloud.com/server/latest/developer_manual/client_apis/OCS/ocs-status-api.html
- Notifications: https://github.com/nextcloud/notifications/blob/master/docs/ocs-endpoint-v2.md, `push-v2.md`
- notify_push: https://github.com/nextcloud/notify_push (`DEVELOPING.md`)
- HPB: https://github.com/strukturag/nextcloud-spreed-signaling (`docs/standalone-signaling-api-v1.md`)
- Release-Zeitplan: https://github.com/nextcloud/server/wiki/Maintenance-and-Release-Schedule
- E2E Chat: https://github.com/nextcloud/spreed/issues/1437

**Authentifizierung mit Firmen-IdP:**
- user_oidc: https://github.com/nextcloud/user_oidc (README, `CHANGELOG.md`, `SelfEncodedValidator.php`, `UpsertProvider.php`), Issues #1584, #1672, #1255, #1152, PR #1221
- Nextcloud OAuth2-App: https://docs.nextcloud.com/server/latest/admin_manual/configuration_server/oauth2.html; PKCE-PRs server#59930, #67563
- App-Token-Laufzeit: https://docs.nextcloud.com/server/stable/admin_manual/configuration_user/authentication.html
- Sync-Client SSO via Login Flow: https://github.com/nextcloud/desktop/issues/1084
- RFC 8252 (OAuth für native Apps): https://www.rfc-editor.org/rfc/rfc8252
- `openidconnect`: https://docs.rs/openidconnect/latest/openidconnect/

**Referenz-Clients:**
- https://github.com/nextcloud/talk-desktop (Issue #886, `notifications.store.js`)
- https://github.com/CarlSchwan/talk-desktop
- https://github.com/raph-ael/nextcloud-talk-legacy (`engine.rs`, `login.rs`)
- https://github.com/kalinbogatzevski/talq-desktop
- talk-android `OfflineFirstChatRepository.kt`
- https://github.com/crmne/zapfast (`Cargo.toml`, `AGENTS.md`)

**Toolkits:**
- egui `CHANGELOG.md` und Releases (0.34–0.38), eframe `Cargo.toml`
- AccessKit: https://github.com/AccessKit/accesskit, `accesskit_unix`
- GTK-Blog 2024-03-08 und 2025-05-12
- GTK4-RAM: gtk4-rs #1732
- QTBUG-130116, KDE-Bug 452132
- iced #552
- `egui_virtual_list`, GTK `ListView.scroll_to`
- oo7, ksni, tray-icon
