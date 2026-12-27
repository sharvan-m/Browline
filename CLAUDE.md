# Browline: how the code works

For contributors and coding agents.

- **Defaults:** 7 tabs (`DEFAULT_PANELS` in `config/mod.rs`), the `browline`
  theme, not started with Windows.
- **No signed package** yet, so notifications can't be set up
  (`identity::PACKAGED` in `setup/identity.rs`).
- **Updates** (`update/`): `update.json` in the newest release describes
  `Browline-Setup.exe` and is signed with the project's key. The key is outside
  the repository (`..\Browline-Keys`), its public half in `res/update-key.txt`.
  Without that key, installed copies can't be updated: keep a copy, never
  publish it. Each release needs both files:
  `scripts\sign-update.ps1 -File dist\Browline-Setup.exe -Version 1.2.3 -Out dist\update.json`.
- **Focus:** `focus.rs` keeps the session; the glasses on the notch and at the
  tabs' foot fill with it (`Painter::glasses_filled`). With `island.gauges` they
  show memory and the battery instead.
- **Commands in Find:** `search/command.rs` reads what is typed ("focus 25"),
  the app does it (`App::on_do`); `search/units.rs` turns one unit into another.
- **Tab names** say what is done there (`PanelId::title`); `about` says what is
  in it, for Settings. Files, config names and code keep the old words.
- **A setting that waits for another** has `Row::needs`: it is drawn faded and
  takes no clicks.
- **Claude usage:** `usage.rs` draws what `scripts/claude-usage.js` writes.

## The look

A theme is colours and a `Look` (`config/look.rs`): where the tabs are, corners,
lettering, how the chosen one is marked, sliders, graphs. Panels never ask which
theme it is; they draw with `Painter`'s parts (`card`, `choice`, `slider`,
`bars`, `field_line`, `side_mark`, `top_mark`), which do as the look says. A new
theme needs a look that differs from every other in three things at least.
Browline's own: near-black glass with white on it and no other colour, round, a
dock along the bottom. (`amber` is what it was until 0.6.)

- **The size:** `island.expanded_w` and `_h` are the open island without its
  tabs; `tabs::room` is added at a side or in height (`layout::island_size_dip`).
- **The brow:** a heavy line on top, for the looks that have one.
- **The room:** one scale for every tab, in `ui/tabs.rs`: `EDGE` (14) from the
  outline to everything at every side, `APART` between the parts. A panel fills
  the area it is given and adds no margin of its own.
- **The notch:** closed and open, the island hangs from the top edge and runs
  into it with one smooth curve (`render/shoulder.rs`), with the glasses in the
  middle (`draw_logo` in `app.rs`) and no brow.
- **Dynamic Island:** a switch (`island.dynamic_island`, off at first) that turns
  the notch into a floating pill (`Shape::Floating`), with the cover, the time
  and the sound bars while music plays. Its thin line hangs like the notch's.
- **Sliding away:** by default (`Dodge::Windows`), with any window open, only a thin line stays of the
  closed island, also while music plays. It lets every click through, and a
  click on what is under it keeps it closed.
- **On its way to the line** the island takes the line's colour by its height
  (`IslandVisual::set_line`), so it arrives in it.
- **The glass:** `island.transparency` (off, some, more) goes for every theme
  (`Theme::see_through`). Without Windows' transparency effects, or with Energy
  saver on, it is one solid colour (`render::glass_on`). Words must read over a
  white window at every step (test in `config/accent.rs`).
- **The time** has styles (`ui/timeface.rs`): fonts every Windows has, and
  digits drawn line by line. No font is bundled.
- **The song on the closed island** (`song_places` in `app.rs`): cover, title,
  and a ring that is drawn again a hundredth of the song at a time.
- **The edge:** a fine line runs round the island (`Theme::edge`, else the
  accent; `IslandVisual::set_edge`), and the thin line has a dark rim, so both
  show on dark and on light windows.
  Tests in `config/accent.rs` hold the contrast.
- **The tabs** (`ui/tabs.rs`): a dock, a strip along the top, or a column at
  either side, with the glasses after them.
- **Words on the accent** take `Painter::ink_on`.

Settings and the setup use the same parts through `settings/widgets.rs`;
`widgets::wear` dresses the window in the chosen theme.

## Commands

```powershell
cargo test                    # all tests; a few minutes the first time
cargo build --release         # target\release\browline.exe
python scripts\pictures.py    # draws docs\pictures again (needs Pillow)
python scripts\make-icon.py   # draws the icon again (needs Pillow)
```

- Rust 2024, MSVC toolchain. `.cargo/config.toml` links the C runtime
  statically, so no redistributable is needed.
- `#[ignore]`d tests touch the real PC. Read one before running it. Those called
  `picture_...` only draw pictures and are safe.
- `app\`, `dist\` and `target\` are not in git.
- Every text in `tr("")` is a key: add it to `src/i18n/lang/keys.txt` and to each
  language file, or the tests fail.

## Setup

There is one program. Named `Browline-Setup.exe` it opens the setup, which puts
a copy of itself in `%LOCALAPPDATA%\Programs\Browline`, adds a Start menu entry
and lists itself in Windows' installed apps, all for the current account only.

## How it is put together

**One UI thread, one `App`** (`src/app.rs`). It owns the config, graphics,
panels and tray icon, and reacts to window messages. Everything slow runs on a
thread from `net::spawn` (COM ready, multithreaded) and answers with an
`AppEvent` through `EventSender` (`src/events.rs`). Never block the UI thread.

**Drawing.** The glass, sizes and springs are Windows.UI.Composition visuals
(`src/render/island.rs`), animated by Windows itself: the app does no work per
frame. Content is drawn with Direct2D and DirectWrite through `Painter`
(`src/ui/painter.rs`), in DIPs, only when something changed. While drawing,
panels push `HitRegion`s; clicks are matched against those.

**Panels.** Each tab implements `Panel` (`src/panels/mod.rs`): `draw`,
`on_open`, `on_close`, `on_action`, `on_event`, and more with defaults
(`on_press` and `on_press_move` for selecting text, `on_hover` for what the
wheel is over, `holds_open` while it has the keyboard). A tab costs nothing
while closed: what it needs starts in `on_open` and stops in `on_close`. Two
work from the start: reminders are waited for (only while there are any), and
screen time is counted. Both end when their tab is switched off (`Drop`).

To add a tab: a variant in `PanelId` (names, title, glyph), a line in
`make_panel` (`app.rs`), its `Action` variant (`ui/hit.rs`), its place in
`PANELS` (`config/mod.rs`), a `picture_` test, and the README. People who have a
`panels` list of their own don't get a new tab from `PANELS`: add it to
`LATER_PANELS` and raise `PANELS_VERSION`, and it is added to their list once.
Settings lists every tab by itself.

What a tab keeps goes through `kept.rs`: a JSON file written whole or not at
all, and put aside as `.bad` when it can't be read. Text is typed into a
`Field` (one line) or a `TextBox` (several, with selection and undo).

**Memory.** 15 seconds after the island closes, `RenderDevice::rest` hands back
what Direct2D, the driver and the heaps keep (`TIMER_REST` in `app.rs`). Tabs
that read a lot wait a moment after opening (`OPEN_FIRST` in `wallpaper/mod.rs`),
so turning past them reads nothing. The GPU's
temperature comes from Windows (`gpu_temperature` in `taskmgr/sys.rs`):
NVIDIA's library leaves 20 MB behind when it is unloaded.

**Ready when it opens.** `Panel::on_near` comes when the pointer reaches the
closed island: what is slow the first time starts there. Watch's readings
(`taskmgr/sampler.rs`) run all the time while the tab is on: the totals every 5
seconds and the apps every 15, each second only while it is open. Measure with
the ignored tests `live_speed_of_the_tabs` and `live_cost_of_a_reading`.

**A lost graphics device** (`render/lost.rs`): after a driver restart everything
made with the old device is dead, so the app starts again by itself once there
is one that works.

**Languages** (`i18n/`). English and 12 others. The English text is the key, and
every word a user sees goes through `tr("...")` or `k!("...")` with a literal.
`i18n/lang/<code>.txt` has one line per key, a tab between key and translation;
`build.rs` packs the files with Windows' own compression. After changing a
string, add it to every language file, then run
`NP_WRITE_KEYS=1 cargo test keys_txt`, which writes `keys.txt` again. Hebrew runs
right to left: `Painter` turns the reading direction, so use `Align::Left` and
`Align::Right` as for English.

**Config.** `data\config.toml` next to the exe. Every key is optional, unknown
keys are reported, and edits take effect at once (`config/watch.rs`). The
Settings window only changes single keys in the text (`settings/edit.rs`), so
comments and order stay.

| Folder | What is in it |
|---|---|
| `app.rs`, `layout.rs`, `presence.rs`, `monitors.rs` | the island: sizes, when it hides, goes slim or opens, which screen |
| `window/` | the overlay window, tray icon, hotkeys, keyboard hooks, watching other windows |
| `render/`, `ui/` | compositor visuals, devices, pictures; painter, tabs, text field, logos |
| `music/`, `search/`, `ai/`, `calendar/` (with reminders), `todo/`, `notes/`, `widgets/`, `wallpaper/`, `tools/`, `shelf/`, `taskmgr/`, `screentime/`, `clipboard/`, `notifications/`, `controls/` | one per tab |
| `popups/` | volume, brightness, Caps Lock and so on, and keeping Windows' own popups away |
| `preview/` | Space on a file in Explorer |
| `taskbar/` | the dock |
| `settings/` | the Settings window |
| `i18n/` | the words in every language |
| `setup/`, `update/` | installing, package identity, removing; updates |
| `winver.rs`, `launch.rs` | which Windows this is; when a second start brings Settings forward |
| `backup.rs` | Export and Restore: settings, notes, tasks and reminders in one file |
| `kept.rs`, `net.rs`, `log.rs`, `support.rs`, `autostart.rs` | small files in `data\`, web requests, debug output (never to disk), "this PC doesn't have that", starting with Windows |

Every file starts with a `//!` comment saying what it is for. Read that first.

## Windows 10 and ARM64

`src/winver.rs` says which Windows it is; ask `is_11()` there and nowhere else.
The oldest is build 19041, the first that gives a program in a folder of its own
an identity; the setup refuses older ones. What differs on Windows 10:

- **No blur and glass** (`render/mod.rs`): it counts as
  "transparency off", so the glass is the denser tint. Asking for the blur anyway
  gives a black rectangle.
- **Fonts and icons**: Segoe UI and Segoe MDL2 Assets instead of the Variable and
  Fluent ones. Some glyphs aren't in MDL2: `old_glyph` in `ui/painter.rs` gives
  each another. A new icon needs a look there.
- **Windows' own volume popup** has another window (`CLASS_10` in `popups/osd.rs`).
- `NP_AS_10=1` makes tests draw as Windows 10 does.

ARM64 is the same source built for `aarch64-pc-windows-msvc`, with files of its
own that end in `-arm64`. No ARM64 release is made yet.

## The dock

`src/taskbar/`. A thread-local `Host` on the UI thread owns a `Bar` per screen.

- **Speed** (`[taskbar] speed`): `IslandVisual::set_pace` scales its springs
  and fades; the bars get it from the config, popups from the thread-local
  `taskbar::pace()`, the zoom from `Lens::step(pace)`.

- **Hiding Windows' taskbar** (`explorer.rs`): it is set to auto-hide and its
  windows are hidden. What it was before goes into `data\taskbar-hidden.txt`
  *first*, so every way out can restore it: quitting, the next start, and the
  watchdog (`--watchdog <pid>`, a second copy of the exe that waits for the
  first to end). Never change this order. Explorer shows its bar again whenever
  it likes, so a hook (`Keeper`) hides it at once; it must end before `restore`.
- **Calling a tucked dock** (`tuck.rs`, `hide.rs`): its window is then a strip of
  2 px, at the bottom along the whole edge. The time runs from the first touch,
  never from the last move.
- **Space for maximised windows** (`workarea.rs`): set without announcing it.
  Explorer puts its own value back whenever it hears of a change, and the two
  would argue for ever. A floating dock keeps its gap on both sides, and room
  for the icon zoom, free on purpose (`geometry::reserve_rect`).
- **Win+D must leave nothing on top**. Windows brings each window
  back behind the one it was behind before; behind a dock that has just come to
  the front, it stays above everything for good. So a dock keeps its place when
  it moves and comes forward only once the windows have settled (`raise` in
  `bar.rs`), and `ontop.rs` takes the mark off any window that still got it.
- **Windows that get no "created" message** (`unheard_of` in `mod.rs`): one that
  comes forward or flashes without a button, like a UAC prompt, is read then
 .
- **Windows of programs run as administrator** (`winwatch.rs`): `ShowWindow`
  does nothing to them, so `activate` opens a minimised one with
  `SwitchToThisWindow`.
- **A click past the Start menu** (`PAST_PANEL` in `winwatch.rs`): when
  Start or Search closes, Windows gives the front back to the window that had it
  before, which may be a fullscreen game covering the app just clicked. So for
  two seconds after such a click the app is brought forward once more, and only
  if a real fullscreen window (not a maximised one) took the front without a
  click or key of the user's.
- **Browline's own windows** are known by process id, not by path, and their
  button falls back to the window's own icon (`icon_sources`).
- **A tucked dock comes out when an app flashes** (`Hiding::flash` in `hide.rs`,
  `show_flash` in `tuck.rs`), never over a game.
- **Items beside the clock** (`[taskbar] status_order`) have an order of
  their own; what the list leaves out follows in the usual order. **IME mode**
  (`[taskbar] ime`, `lang.rs`) is off at first.
- **Which apps a dock shows** (`[taskbar] apps`): all, only those open on its
  screen with the pins ("screen"), or without them ("open").
- **Right-clicking the dock** (`buttons.rs`, `dock_lines`) also offers
  Settings, Pause notch, Restart and Quit, so the tray icon can be hidden
  (`general.show_tray_icon`, on by default; its menu stays while shown). It
  is visible whenever the dock is off, whatever the switch says: then it is
  the only way to Settings and Quit.
- **Jump Lists** (`jumplist.rs`): read on demand when an app is right-clicked,
  capped in file size (2 MB) and time (120 ms). Recent and Frequent items come
  from `IApplicationDocumentLists` where Windows provides them; tasks, custom
  categories and pinned items come from `.customDestinations-ms` and
  `.automaticDestinations-ms`. Items launch through their shell link, PIDL or
  activation manager, never raw command lines, and any missing or malformed file
  is skipped so the rest of the menu stays usable. Tall menus drop lines from
  the longest non-Tasks list first (Tasks last) to fit the screen
  (`flyout::fit_jump_sections`).
- **Tray icons** (`tray/`): our own `Shell_TrayWnd` window gets them first and
  passes everything on to Windows' taskbar. Icons of programs run as
  administrator never reach us, nor do those added while Windows' taskbar is in
  front of ours (at sign-in, when everything starts at once); `held.rs` adopts
  them, and one we missed is taken from its next change (`take_missed` in
  `store.rs`). An adopted icon doesn't say where its clicks go, so
  until its app has
  answered `ask_silent` it is "silent": a click opens its program instead.
- **Space previews** (`preview/handler.rs`): pictures and text are drawn by
  us; any other file goes to the preview handler Windows has for its kind
  (the one Explorer's Alt+P pane uses), nothing named. Out of process only
  (`CLSCTX_LOCAL_SERVER`, never loaded into ours), driven from a thread of its
  own so a hung handler can't stop the island, and unloaded when the preview
  closes. `cargo test live_preview_handlers -- --ignored --nocapture` opens a
  file of each kind from Downloads, Documents… (`PREVIEW_ONLY=pdf`,
  `PREVIEW_WAIT=15` for slow ones) and saves what was drawn in `.tmp/handlers`.
- **Apps that leave the taskbar and come back** (`tray/host.rs`): an app that
  goes to the tray calls `ITaskbarList::DeleteTab`, and later `AddTab`. Windows
  finds the taskbar for that through the `TaskbandHWND` property of the first
  `Shell_TrayWnd`, which is ours. Without Explorer's own value on it, `AddTab`
  fails, the window keeps its `ITaskList_Deleted` mark, and the app is missing
  from the dock until it is restarted. `AddTab` sends no message either, so the
  dock looks again half a second after a window has changed.
- **Everything Windows reports to the dock goes to its first bar**: windows, power,
  clock, Win+number, the tray's place. Whoever makes bars anew calls
  `report_to_first_bar`, or the dock hears of no new window.
- **Re-entrancy**: menus and COM calls pump messages while `Host` is borrowed.
  Messages that come then are queued (`Deferred`). Keep to that pattern, or it
  panics, and a panic ends the app (`panic = "abort"`).
- **Pins** are imported from Windows once, then kept in the config.
- **Grouping** (`matches_pin`): when a pin and a window both name an app id, the
  id alone decides, as on Windows; else the program does. A browser's profiles
  each name their own, so each gets a button, with the icon, name and command
  its window gives Windows (`relaunch.rs`).
- `[taskbar] preview = true` draws the dock over Windows' taskbar without
  hiding it. Use that to look at changes.
- **Icons on hover**: some apps ship another drawing for large sizes
  (DBeaver). The zoom takes the largest size with the dock icon's outline,
  else that icon made larger (`icons::zoom_pixels`); `audit_icon_sizes_match`
  checks every pin and window.

The island and dock must survive "minimise all" and "show desktop": while that
happens, the desktop briefly looks like a fullscreen window, so both look again
once the windows have settled (`window/foreground.rs`, `TIMER_SETTLE` in
`app.rs`, `taskbar/tuck.rs`).

## Style

- Comments and texts are short, plain English that says *why*. Test names are
  sentences about behaviour (`a_running_program_can_be_replaced`).
- Work out positions and decisions in pure functions and test those; keep the
  Win32 part thin.
- Errors are handled or logged with `log::debug`; user-facing ones are one
  short sentence without codes.
- Commits: `feat:`, `fix:`, `docs:`, `test:`, `chore:`, `refactor:`, `build:`.
- Some files have CRLF line endings, some LF. Keep what the file has.

## Looking at the result

`painter::shot` draws without a window. `shot::take` and `shot::clear` write
raw BGRA pictures into the folder named in `NP_SHOTS`; `shot::tab` draws a whole
tab, `shot::landscape` and `shot::app_icon` stand in for real pictures. This is
the safest way to check a change, and the README's pictures are made like this.
Never put real content of anybody's PC into pictures, tests or logs.

Draw a changed tab at the usual width and at the narrowest one (`NP_WIDTH=520`,
`layout::OPEN_WIDTH_MIN`), and with long values. A hanging island's contents are
narrower than `expanded_w`: its shoulders take 12 on each side.

When trying things in the running app on somebody's PC:

- Check first that no fullscreen game or call is going on.
- Put back the pointer, the clipboard and `config.toml`. Don't print the
  clipboard, window titles or network names.
- Don't switch the microphone, Wi-Fi, Bluetooth or display mode. Don't close or
  move windows that aren't ours.
- Don't turn the dock on or off for the user, and ask before restarting
  Explorer.

## Pitfalls that cost time before

- Setting a composition property plainly is ignored while a spring still runs on
  it (nearly a second), even after `StopAnimation`. Put things in place with
  `at_once2`/`at_once3` (`render/island.rs`), and set the plain value too: a
  spring started right after starts from the plain value, not the key frame.
  The ignored `live_highlight_*` and `live_shape_*` tests there show a small
  window and read its pixels.
- Bash heredocs here drop a backslash before `,`, `;` and `u` in some scripts:
  write code with backslashes through the editor, not `cat <<EOF` or `python -c`.
- A popup pushed while the island is open, hidden or paused is dropped. One that
  must be seen says so in `PopupKind::can_wait` and is shown afterwards.
- A character outside the basic plane (an emoji) comes as two `WM_CHAR`s;
  `app.rs` joins them.
- Explorer moves dragged files itself and then reports that nothing was done. It
  moves to another drive only when the preferred drop effect says so
  (`clipboard/dragout.rs`).
- Names in a program's version resource may come with a wrong length; they end at
  the first zero (`first_string` in `taskmgr/sys.rs`).
- `WM_CLOSE` to the app's windows is not "quit". `WM_APP_QUIT` is.
- A running exe can be renamed but not deleted. Updating relies on that;
  `browline.old` is removed at the next start.
- The text painter centres vertically in its rectangle. Give text only the
  height of the lines it needs.
- Text on a composition surface must sit at whole pixels, or it shakes from one
  redraw to the next (`place` in `painter.rs`).
- Windows' "Transparency effects" may be off. Then there is no blur, and a
  denser tint is used (`render::glass_tint`).
- `SHGetFileInfo`-style icon bitmaps may have plain instead of premultiplied
  alpha; `render/image.rs` fixes that.
- In PowerShell 5.1, `$null` for a string parameter of a P/Invoke becomes "".
  Use `[NullString]::Value`.
- `Remove-Item -DeleteKey` works only with a literal `Cert:\` path, not through
  the pipeline.
- **A player's sound may come from another program** (Spotifast plays
  through a helper). While music plays, the island's volume slider follows the
  player's own level only if that program is heard (`player_row` in
  `music/panel.rs`); else it moves the main volume.
- **Not every player can jump or gives a length.** `snapshot` in
  `music/session.rs` asks both: without seeking the time bar can't be dragged
 , without a length it says so.
- **Merging two branches that add strings** clashes at the end of every language
  file. Keep both sides, then write `keys.txt` again (see "Languages").
- **Windows answers late in Quick Controls.** It says yes to a radio before it
  has switched it, needs seconds for the Bluetooth list right after, and lets the
  first Wi-Fi list wait until the user answered its question about location. So
  lists are read on threads of their own, a switch is waited for (`until`), and
  the panel skips states from before its last click (`is_old`).

## Calendars by link

`calendar/ics.rs` reads iCalendar files. Repeats are worked out in
`calendar/repeat.rs`, and time zones come from Windows' own ICU
(`calendar/zone.rs`), Outlook's Windows names too. The `rrule` and `chrono-tz`
crates did this until 1.2.10 and made the program 40% bigger; they are now in
`[dev-dependencies]` only, where the tests compare our answers with theirs.
Don't bring them back into the program. Rules with BYWEEKNO or BYHOUR, or more
often than daily, are not worked out: such an event is shown once.
A title is kept whole (an `Arc<str>`) and drawn on up to about four lines (`Row::fit` in `calendar/panel.rs`). `calendar/feeds.rs`
keeps the links sealed with DPAPI in `data\calendars.json`, fetches every 30
minutes on its own thread and holds the events in memory only. The secret link
is never logged or shown. Settings' page is `settings/calendars.rs`.

