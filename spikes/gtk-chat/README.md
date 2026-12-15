# Spike: GTK4-Chatansicht (M0)

Wegwerf-Prototyp aus Meilenstein M0 in [`PLAN.md`](../../PLAN.md). Er prüft, ob GTK4 + libadwaita (gtk4-rs) die Ziele für Startzeit, RAM, Scrollen und Barrierefreiheit erreichen kann. Code daraus wird nicht ins Produkt übernommen.

## Inhalt

- Zweispaltiges Layout mit `AdwNavigationSplitView`, unter 600sp einspaltig.
- Links eine Konversationsliste mit 200 Räumen und Unread-Badges.
- Rechts der Nachrichtenverlauf als `GtkListView` mit lazy erzeugten Zeilenobjekten. Die Nachrichten sind synthetisch und deterministisch, mit Emoji, Hebräisch, Arabisch, Japanisch und Zeilenumbrüchen.
- Der Nachrichtentext ist ein eigenes Widget (`WrappedText`, [`src/text.rs`](src/text.rs)) statt `GtkLabel`, siehe „Scrollen“.
- Zuerst werden nur die neuesten 30 Nachrichten angezeigt, der Rest folgt nach dem ersten Frame in Blöcken. Das entspricht dem geplanten Paging aus SQLite.
- Eingabefeld mit sichtbarem Label: `Enter` sendet, `Shift+Enter` fügt einen Zeilenumbruch ein.
- Accessible Labels für Räume („Raum 4, 4 ungelesen“) und Nachrichten („Name, Zeit: Text“).
- Optional simulierte eingehende Nachrichten mit Ansage über `gtk_accessible_announce()`.

## Bauen und starten

```sh
cargo build --release
target/release/spike-gtk-chat                       # interaktiv
target/release/spike-gtk-chat --simulate-incoming   # alle 5 s neue Nachricht inkl. Ansage
```

| Option | Wirkung |
|---|---|
| `--messages N` | Anzahl Nachrichten (Standard 50 000) |
| `--initial N` | Nachrichten im ersten Frame (Standard 30, `0` = alle) |
| `--latin-only` | Nur lateinische Schrift, um die Kosten des Font-Fallbacks abzugrenzen |
| `--measure-startup` | Beendet sich nach dem ersten Frame und gibt Phasenzeiten aus |
| `--autoscroll` | Scrollt automatisch und gibt Frame-Statistiken aus |
| `--scroll-speed PX`, `--scroll-seconds S`, `--scroll-down` | Parameter für `--autoscroll` |

## Messen

```sh
spikes/gtk-chat/measure.sh startup              # Median aus RUNS=10 Starts
spikes/gtk-chat/measure.sh idle                 # PSS/RSS und Idle-CPU je GSK-Renderer
spikes/gtk-chat/measure.sh scroll --scroll-speed 1000 --scroll-seconds 45
```

- Gemessen wird PSS statt RSS, weil RSS gemeinsam genutzte Mappings des Grafiktreibers voll mitzählt.
- Kaltstart-Messungen (`drop_caches`) brauchen root-Rechte. Das Skript misst deshalb nur Warmstarts.

## Ergebnisse vom 2026-12-15

**Messumgebung**
- Intel Core i5-1335U, 15 GB RAM, Intel-Grafik (RPL-U)
- KDE Plasma unter Wayland, GTK 4.24.2, libadwaita 1.10.0
- CPU-Governor `powersave`, Desktop mit Hintergrundlast (Browser)
- Einzelmessungen schwanken um ±100 ms. Startwerte sind daher Mediane aus 10 Läufen.

### Startzeit

Warmstart, Programmstart bis zum ersten gezeichneten Frame:

| Variante | Median |
|---|---|
| Leeres Chatfenster (0 Nachrichten) | ~810 ms |
| 50 000 Nachrichten, die neuesten 30 im ersten Frame (Standard) | ~1020 ms |
| 200 Nachrichten, alle im ersten Frame | ~1380–1480 ms |
| 200 Nachrichten ohne Zeilenumbruch in den Labels | ~1080 ms |
| Mit `WrappedText`, 50 000 Nachrichten, die neuesten 30 im ersten Frame | ~970 ms |
| Mit `WrappedText`, 200 Nachrichten, alle im ersten Frame | ~1020 ms |

**Befunde**
- **Grundkosten:** GTK- und libadwaita-Initialisierung plus `GApplication`-Startup bis `activate` liegen bei 420–500 ms. Allein `adw::init()` braucht ~150 ms.
  - Diese Zeit ist überwiegend CPU-Arbeit, kein Warten auf D-Bus. Geprüft mit `G_DBUS_DEBUG`.
  - Ohne App-ID verlagert sich die Arbeit nur in die Phase bis `map`. Die Gesamtzeit bleibt gleich.
  - Icon-Theme, Portal (`ADW_DISABLE_PORTAL`) und `GTK_A11Y=none` haben keinen messbaren Einfluss.
- **Initiale Zeilen:** `GtkListView` legt beim ersten Layout bis zu 200 Zeilen an, unabhängig davon, wie viele sichtbar sind.
  - Jede Zeile mit umbrechendem Label kostet ~3,5 ms. Die Gesamtzahl der Nachrichten im Model spielt keine Rolle.
  - Deshalb bekommt der erste Frame nur die neuesten Nachrichten (`--initial`).
- **Font-Fallback** (Emoji, CJK, RTL) und Accessible Labels kosten beim Start kaum etwas.

### Scrollen

50 000 Nachrichten, 60-Hz-Display. Als ruckelnd gilt ein Frame, der länger als das 1,5-Fache des Medians dauert.

| Test | p50 | p95 | Ruckelnde Frames |
|---|---|---|---|
| 500 px/s, 15 s (innerhalb der 200 vorab gebauten Zeilen) | 16,7 ms | 16,7 ms | 0 % |
| 1000 px/s, 45 s, erste Fassung | 16,7 ms | 83 ms | ~34 % |
| 1000 px/s, 30 s, unveränderte Labels werden nicht neu gesetzt | 16,7 ms | 67 ms | ~21 % |
| 1000 px/s, 30 s, Labels ohne Zeilenumbruch (Diagnose) | 16,7 ms | 16,8 ms | 0,3 % |
| **`WrappedText`**, 1000 px/s nach oben, 45 s | 16,7 ms | 16,7 ms | 0,2 % (p99 16,8 ms) |
| **`WrappedText`**, 1000 px/s nach unten, 45 s | 16,7 ms | 16,7 ms | 0,07 % |
| **`WrappedText`**, 3000 px/s nach oben, 15 s | 16,7 ms | 16,8 ms | 0,9 % (p99 17,3 ms) |

**Befunde**
- `GtkListView` bindet beim Scrollen dieselben Positionen wiederholt neu, ~10 000 Binds für ~600 tatsächlich durchlaufene Nachrichten.
- Das ist an sich billig. Teuer wird es durch das Neuvermessen umbrechender Labels (Height-for-Width).
- Das Ruckeln entsteht also durch Text-Layout, nicht durch die Listengröße.

**Lösung: `WrappedText`**
- Das Widget formt den Text einmal je Nachricht und Breite (`pango::Layout`) und hält Layout und Höhe an der Nachricht.
- Ein erneutes Binden derselben Nachricht kostet dadurch fast nichts. Neu geformt wird nur bei neuer Breite, also beim Ändern der Fenstergröße.
- Gecacht werden die Layouts der zuletzt genutzten 600 Nachrichten (LRU). Bei 60 s Scrollen mit 3000 px/s blieb PSS stabil bei 94–96 MB.
- Als natürliche Breite meldet das Widget 0, damit die Liste nicht jede Zeile ungebrochen formen muss, nur um ihre Breite zu bestimmen.

**Was das eigene Widget gegenüber `GtkLabel` noch nicht kann**
- Das Produkt muss diese Punkte nachrüsten:
  - Text markieren und kopieren.
  - Links und Mentions erkennen und anklicken.
  - Accessible Text (`GtkAccessibleText`, GTK 4.14) für zeichen- und wortweises Lesen mit Orca.
- Bisher liest Orca die Nachricht über das Accessible Label der Zeile. Ob das für BITV reicht, klärt die Orca-Prüfung.
- Der Cache wird bei Änderung von Schriftart, Schriftgröße oder Skalierung noch nicht verworfen. Das Produkt braucht dafür einen Generationszähler, der an den GTK-Settings und am Scale-Factor hängt.

### RAM und CPU im Leerlauf

50 000 Nachrichten, 15–25 s nach dem Start:

| Renderer | PSS | RSS | Idle-CPU |
|---|---|---|---|
| Vulkan (Standard von GTK 4.24 auf diesem System) | 91 MB | 114 MB | 0 % |
| NGL | 139 MB | 171 MB | 0 % |
| Cairo | 84 MB | 109 MB | 0 % |

- Mit 200 statt 50 000 Nachrichten liegt PSS bei 71 MB (Vulkan).
- Mit `WrappedText` und Layout-Cache: Vulkan 93 MB, Cairo 85 MB, Idle-CPU 0 % (gemessen ab 20 s nach dem Start).
- Im Leerlauf zeichnet die App keine Frames.
- Ausnahme: Der blinkende Textcursor im Eingabefeld erzeugt in den ersten 10 s nach einer Eingabe messbare CPU-Last. Mit Cairo waren das ~4,5 %.

## Bewertung gegen die Ziele aus PLAN.md

| Ziel | Stand | Bewertung |
|---|---|---|
| Kaltstart < 1 s (Ziel < 500 ms) | ~0,97 s warm, unter `powersave` mit Last | Knapp erreicht. Ziel < 500 ms unerreichbar, weil allein GTK und libadwaita ~450 ms brauchen. |
| Idle-PSS < 100 MB (Ziel < 60 MB) | 93 MB (Vulkan), 85 MB (Cairo) | < 100 MB erreicht, < 60 MB nicht |
| Idle-CPU ~0 % | 0 % | Erreicht |
| Scrollen ohne Frames > 16,7 ms | Mit `WrappedText` 0,1–0,9 % ruckelnde Frames, p99 ≤ 17,3 ms | Erreicht, sofern die Funktionen aus „Was das eigene Widget noch nicht kann“ das nicht wieder verschlechtern |

### Nächste Schritte

1. **Orca-Prüfung** des `WrappedText`-Ansatzes (siehe unten). Hängt die BITV-Konformität an `GtkAccessibleText`, wird das vor M1 prototypisch umgesetzt und erneut gemessen.
2. **Startzeit:** Messung unter `performance`-Governor bzw. auf einer zweiten Maschine.
   - Ohne libadwaita (reines GTK4) messen, um den Anteil von libadwaita zu beziffern.
3. **Manuelle Prüfungen**, siehe unten.
4. **Auth- und HPB-Spike** gegen den Firmenserver (eigener Schritt, braucht ein Testkonto).

## Manuelle Prüfungen

Diese Prüfungen lassen sich nicht automatisch ausführen, weil Orca, IME und Skalierung echte Bedienung brauchen.

- [ ] **Orca (KDE und GNOME):**
  - Raumliste und Nachrichten werden vorgelesen.
  - Mit Pfeiltasten sind auch Nachrichten außerhalb des sichtbaren Bereichs erreichbar.
  - `--simulate-incoming` wird angesagt, ohne dass der Fokus springt.
  - Das Eingabefeld wird als „Nachricht“ angesagt.
- [ ] **Nur Tastatur:**
  - `Tab` und `Shift+Tab` erreichen Liste, Verlauf, Eingabe und Senden.
  - Der Fokus ist immer sichtbar.
  - `Enter` in der Raumliste öffnet den Raum, schmal auch mit Zurück-Navigation.
- [ ] **IME:** Mit fcitx5 bzw. ibus (z. B. Pinyin) und Compose-Taste schickt `Enter` während der Komposition nichts ab.
- [ ] **Skalierung:**
  - Fractional Scaling 125 % und 150 % unter Wayland, dazu X11 (`GDK_BACKEND=x11`).
  - Text ist scharf, es gibt keine abgeschnittenen Zeilen.
- [ ] **RTL:** Hebräische und arabische Nachrichten sind rechtsbündig bzw. korrekt gemischt dargestellt.
- [ ] **Schmales Fenster:** Unter 600sp einspaltig, kein horizontales Scrollen.
- [ ] **200 % Textskalierung** (Systemeinstellung): kein Inhaltsverlust.
- [ ] **Kontrast** hell und dunkel, außerdem mit Hochkontrast-Einstellung.
