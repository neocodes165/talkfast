# Spike: GTK4 chat view (M0)

Throwaway prototype from milestone M0 in [`PLAN.md`](../../PLAN.md). It checks whether GTK4 + libadwaita (gtk4-rs) can meet the targets for startup time, RAM, scrolling and accessibility. No code from it goes into the product.

## Contents

- Two-column layout with `AdwNavigationSplitView`, single column below 600sp.
- On the left, a conversation list with 200 rooms and unread badges.
- On the right, the message history as a `GtkListView` with lazily created row objects. The messages are synthetic and deterministic, with emoji, Hebrew, Arabic, Japanese and line breaks.
- The message text is a custom widget (`WrappedText`, [`src/text.rs`](src/text.rs)) instead of `GtkLabel`, see "Scrolling".
- At first only the newest 30 messages are shown. The rest follows in blocks after the first frame. This matches the planned paging from SQLite.
- Input field with a visible label: `Enter` sends, `Shift+Enter` inserts a line break.
- Accessible labels for rooms ("Raum 4, 4 ungelesen") and messages ("Name, time: text").
- Optional simulated incoming messages with an announcement via `gtk_accessible_announce()`.

## Build and run

```sh
cargo build --release
target/release/spike-gtk-chat                       # interactive
target/release/spike-gtk-chat --simulate-incoming   # new message every 5 s incl. announcement
```

| Option | Effect |
|---|---|
| `--messages N` | Number of messages (default 50 000) |
| `--initial N` | Messages in the first frame (default 30, `0` = all) |
| `--latin-only` | Latin script only, to isolate the cost of font fallback |
| `--measure-startup` | Exits after the first frame and prints phase timings |
| `--autoscroll` | Scrolls automatically and prints frame statistics |
| `--scroll-speed PX`, `--scroll-seconds S`, `--scroll-down` | Parameters for `--autoscroll` |

## Measuring

```sh
spikes/gtk-chat/measure.sh startup              # median of RUNS=10 starts
spikes/gtk-chat/measure.sh idle                 # PSS/RSS and idle CPU per GSK renderer
spikes/gtk-chat/measure.sh scroll --scroll-speed 1000 --scroll-seconds 45
```

- PSS is measured instead of RSS, because RSS fully counts shared mappings of the graphics driver.
- Cold start measurements (`drop_caches`) need root privileges. The script therefore measures warm starts only.

## Results from 2026-12-15

**Test environment**
- Intel Core i5-1335U, 15 GB RAM, Intel graphics (RPL-U)
- KDE Plasma on Wayland, GTK 4.24.2, libadwaita 1.10.0
- CPU governor `powersave`, desktop with background load (browser)
- Single measurements vary by ±100 ms. Startup values are therefore medians of 10 runs.

### Startup time

Warm start, from program start to the first drawn frame:

| Variant | Median |
|---|---|
| Empty chat window (0 messages) | ~810 ms |
| 50 000 messages, the newest 30 in the first frame (default) | ~1020 ms |
| 200 messages, all in the first frame | ~1380–1480 ms |
| 200 messages without line wrapping in the labels | ~1080 ms |
| With `WrappedText`, 50 000 messages, the newest 30 in the first frame | ~970 ms |
| With `WrappedText`, 200 messages, all in the first frame | ~1020 ms |

**Findings**
- **Base cost:** GTK and libadwaita initialization plus `GApplication` startup until `activate` take 420–500 ms. `adw::init()` alone takes ~150 ms.
  - This time is mostly CPU work, not waiting on D-Bus. Checked with `G_DBUS_DEBUG`.
  - Without an app ID the work only moves into the phase until `map`. The total time stays the same.
  - Icon theme, portal (`ADW_DISABLE_PORTAL`) and `GTK_A11Y=none` have no measurable effect.
- **Initial rows:** `GtkListView` creates up to 200 rows on the first layout, regardless of how many are visible.
  - Each row with a wrapping label costs ~3.5 ms. The total number of messages in the model does not matter.
  - That is why the first frame only gets the newest messages (`--initial`).
- **Font fallback** (emoji, CJK, RTL) and accessible labels cost almost nothing at startup.

### Scrolling

50 000 messages, 60 Hz display. A frame counts as janky if it takes longer than 1.5 times the median.

| Test | p50 | p95 | Janky frames |
|---|---|---|---|
| 500 px/s, 15 s (within the 200 prebuilt rows) | 16.7 ms | 16.7 ms | 0 % |
| 1000 px/s, 45 s, first version | 16.7 ms | 83 ms | ~34 % |
| 1000 px/s, 30 s, unchanged labels are not set again | 16.7 ms | 67 ms | ~21 % |
| 1000 px/s, 30 s, labels without line wrapping (diagnosis) | 16.7 ms | 16.8 ms | 0.3 % |
| **`WrappedText`**, 1000 px/s upwards, 45 s | 16.7 ms | 16.7 ms | 0.2 % (p99 16.8 ms) |
| **`WrappedText`**, 1000 px/s downwards, 45 s | 16.7 ms | 16.7 ms | 0.07 % |
| **`WrappedText`**, 3000 px/s upwards, 15 s | 16.7 ms | 16.8 ms | 0.9 % (p99 17.3 ms) |

**Findings**
- While scrolling, `GtkListView` rebinds the same positions repeatedly: ~10 000 binds for ~600 messages actually scrolled through.
- That alone is cheap. It becomes expensive through re-measuring wrapping labels (height-for-width).
- So the jank comes from text layout, not from the list size.

**Solution: `WrappedText`**
- The widget shapes the text once per message and width (`pango::Layout`) and keeps layout and height with the message.
- Rebinding the same message therefore costs almost nothing. Text is reshaped only for a new width, that is, when the window is resized.
- The layouts of the 600 most recently used messages are cached (LRU). During 60 s of scrolling at 3000 px/s, PSS stayed stable at 94–96 MB.
- The widget reports 0 as its natural width, so that the list does not have to shape every row unwrapped just to determine its width.

**What the custom widget cannot do yet compared to `GtkLabel`**
- The product has to add these points:
  - Selecting and copying text.
  - Detecting and clicking links and mentions.
- No accessible text (`GtkAccessibleText`) and therefore no character- or word-wise reading with Orca. This is a deliberate limitation, see PLAN.md, section 6. Orca reads each message as a whole via the row's accessible label.
- The cache is not yet discarded when the font, font size or scaling changes. The product needs a generation counter for this, tied to the GTK settings and the scale factor.

### Idle RAM and CPU

50 000 messages, 15–25 s after startup:

| Renderer | PSS | RSS | Idle CPU |
|---|---|---|---|
| Vulkan (GTK 4.24 default on this system) | 91 MB | 114 MB | 0 % |
| NGL | 139 MB | 171 MB | 0 % |
| Cairo | 84 MB | 109 MB | 0 % |

- With 200 instead of 50 000 messages, PSS is 71 MB (Vulkan).
- With `WrappedText` and layout cache: Vulkan 93 MB, Cairo 85 MB, idle CPU 0 % (measured from 20 s after startup).
- When idle, the app draws no frames.
- Exception: the blinking text cursor in the input field causes measurable CPU load during the first 10 s after input. With Cairo this was ~4.5 %.

## Assessment against the targets from PLAN.md

| Target | Status | Assessment |
|---|---|---|
| Cold start < 1 s (target < 500 ms) | ~0.97 s warm, under `powersave` with load | Just met. Target < 500 ms is unreachable, because GTK and libadwaita alone need ~450 ms. |
| Idle PSS < 100 MB (target < 60 MB) | 93 MB (Vulkan), 85 MB (Cairo) | < 100 MB met, < 60 MB not |
| Idle CPU ~0 % | 0 % | Met |
| Scrolling without frames > 16.7 ms | With `WrappedText` 0.1–0.9 % janky frames, p99 ≤ 17.3 ms | Met, provided the features from "What the custom widget cannot do yet" do not make it worse again |

### Next steps

1. **Orca check** (see below): Are whole messages read out, and are all of them reachable?
2. **Startup time:** Measure under the `performance` governor or on a second machine.
   - Measure without libadwaita (plain GTK4) to quantify the share of libadwaita.
3. **Manual checks**, see below.
4. **Auth and HPB spike** against the company server (separate step, needs a test account).

## Manual checks

These checks cannot run automatically, because Orca, IME and scaling need real interaction.

- [ ] **Orca (KDE and GNOME):**
  - Room list and messages are read out.
  - Messages outside the visible area are also reachable with the arrow keys.
  - `--simulate-incoming` is announced without the focus jumping.
  - The input field is announced as "Nachricht".
- [ ] **Keyboard only:**
  - `Tab` and `Shift+Tab` reach list, history, input and send.
  - Focus is always visible.
  - `Enter` in the room list opens the room, in narrow mode also with back navigation.
- [ ] **IME:** With fcitx5 or ibus (e.g. Pinyin) and the Compose key, `Enter` does not send anything during composition.
- [ ] **Scaling:**
  - Fractional scaling 125 % and 150 % on Wayland, plus X11 (`GDK_BACKEND=x11`).
  - Text is sharp, there are no clipped lines.
- [ ] **RTL:** Hebrew and Arabic messages are right-aligned or correctly mixed.
- [ ] **Narrow window:** Single column below 600sp, no horizontal scrolling.
- [ ] **200 % text scaling** (system setting): no loss of content.
- [ ] **Contrast** light and dark, also with the high contrast setting.
