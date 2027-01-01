# rustab spec

Light macOS window switcher in Rust. Native AppKit through objc2. Goals: small, fast, zero idle CPU.

## Behavior
- Up to nine shortcut sets; the default is one, ⌘Tab. A set's shortcut opens the list and selects the second entry
  (previous window); repeat moves on, wraps; with Shift also held it moves back, and opening that way selects the
  last entry. A shortcut needs Command, Option or Control. Each set has a release action (switch, stay open, or search)
  and may override `apps`, `spaces` and `screens`.
- Release the modifiers: focus the selected window; unminimize it first when minimized. Return or Space does the
  same; Esc cancels.
- While open, keys are swallowed. With the switch release action, a key other than Esc without the held modifiers
  means the release was missed: cancel; the key passes through. With stay open, keys work without the modifiers
  after release. A chord with an extra Command, Option or Control does not open the switcher.
- Keys while open: arrows (on) and H J K L (off) move by the tile layout, up/down between rows (Titles: by row),
  wrapping. W close, M minimize, F full screen, Q quit app, H hide app (on; with vim on, H moves); these can be
  rebound, see Rebound keys. The switcher
  stays open and an entry leaves only when its window or app is really gone; closes when none is left. Window
  actions need the AX element with that window ID, else a beep (often a window on another Space). Quit is
  `terminate()` only, never Finder; nothing acts on rustab itself. An extra modifier other than Shift (Control-Command-Q) is not an
  action. Releasing right after M, H or Q on the same entry only closes the switcher, so it does not undo them.
  The tile buttons (see Mouse) do the same for their own entry.
- Rebound keys (`sessionKeys`): next, previous, close, minimize, full screen, quit, hide, cancel and search each
  take one key, with or without Shift, or none. Next and previous are extra keys (default none) besides the set's
  own chord, and repeat as Tab does; cancel is a key besides Esc, which always cancels. Esc, Backspace, Return and
  Space cannot be bound. `actionKeys` switches close to hide (and Return, Space) and `searchKey` switches search; a
  switched-off action takes no key. All need the held modifiers as before. A Shift binding needs Shift; a key
  without one works with or without Shift (in a set that holds Shift, the binding without wins). One key has one action: the newly recorded one wins and the other has none.
  - Precedence: the set's own key, Esc, bound actions, Return and Space, vim, arrows. The exception: an action still
    on its default key yields to vim (H moves left rather than hides); moved there by the user, it wins.
  - In search they do nothing: letters are text.
- Search: the search key (default S) while open (`searchKey`, with no extra modifier besides Shift), or releasing the modifiers of a set
  whose release action is search (Return or Space before the release still switches). The switcher stays open and
  gets a text field; the panel takes the keyboard without activating rustab, and the event tap passes keys through
  so input methods work (until the field has the keyboard they are swallowed). The delay ends at once.
  - Every space-separated word must be in the app name or window title, in any case (plain substrings, no Unicode
    normalization). Filtering keeps the list order and thumbnails and selects the first match. With no match the
    field stays with "ไม่พบหน้าต่าง" and Return does nothing.
  - Return switches, Esc cancels (while composing, both are the input method's), Up, Down, Tab, Shift-Tab and the
    set's own shortcut move the selection, Left and Right edit the text. Letters are text, never actions. Releasing
    the modifiers does not switch. Hover buttons and clicks work.
  - An outside click (not while composing: it may be on the input method's candidates) or another window taking the
    keyboard cancels. A Return or Esc still held after the close is swallowed until it is let go. Closing from search never fades.
  - The search text is never logged.
- Preview (`preview`, off): once the panel shows, the selected window's picture is drawn at the window's own place
  and size in a click-through panel just under the switcher. It is captured 60 ms after the selection settles,
  only for that window. None without Screen Recording (checked at open), for minimized or windowless entries, after full screen changed it in this session, or
  when no picture can be obtained; the previous one is removed at once on every change and on close.
  `previewFade` (on) fades it in over 100 ms.
- Mouse: hover selects (off) once the pointer has moved since open; a press selects and its release in the same tile
  switches (on); a click outside the panel cancels and still reaches what is under it. Once the pointer has moved,
  the tile under it shows buttons: quit app, close window, minimize, full screen (top-left; Titles: end of the row).
  They work with both mouse options off, fire on mouse-up on the same button of the same entry, never switch, and
  ignore the second click of a double-click.
- Trackpad swipe (`gesture`, off): exactly that many fingers (resting thumbs not counted) moving along the
  chosen axis past a start threshold open the switcher with set 1's options; right or down is next, left or up is
  previous. Further travel moves one step per fixed distance, both ways. Lifting all fingers, or all but one, does
  what releasing set 1's modifiers does (switch, stay open, search); fewer fingers than the count but two or more
  holds without stepping. Keys work as usual meanwhile, without modifiers; after a cancel, lifting does nothing.
  An extra finger or mostly other-axis movement before opening drops the swipe. Nothing happens in a disabled app,
  while recording a shortcut or while a session is open. Touches already down when it is enabled are ignored.
  `haptics` (false) gives an alignment tap on each selection change the swipe causes. macOS's own swipe with the
  same fingers still reacts.
- Disabled apps: while a listed app is in front (`bundle.id | fullscreen`: only while it is full screen) the
  shortcuts do not open the switcher. Updated on app activation and exit, Space change and list change.
- Lists windows on the current Space (front to back), then windows on other Spaces (full-screen ones included),
  then minimized windows. Selecting a window on another Space moves to that Space.
- Other-Space windows are ordered by recent use: the in-memory list (64 IDs) records the frontmost current-Space
  window on open and the chosen window on commit; unknown windows go last. Switches made outside rustab are not seen.
- Opening the app again while it runs (Finder, Spotlight, `open`) shows the menu bar menu at the pointer.
- Menu bar icon (`menuIcon`): `default` (assets/menubar.png), the SF Symbols `macwindow.on.rectangle` or
  `square.grid.2x2`, or `hidden`; applies at once. Hidden, opening the app again still shows the menu.
- Language (`language`): `system` (Thai if any preferred language is Thai or the
  first one's region is TH, else English), `th`, `en`. Every
  user-visible text goes through `tr(thai, english)`; a change rebuilds an open Settings window. Stored values do
  not depend on it.
- Background capture (`backgroundCapture`, false): every 10 s, while the switcher is closed, Screen Recording is
  granted and the style is Thumbnails or preview is on, listed windows are captured off the main thread. Up to 30
  pictures of at most 800x446 pixels stay in memory, closed windows lose theirs, and the switcher and preview show
  them until fresh ones arrive. Nothing is captured while the screen is locked, the session is switched out
  or the main display sleeps. Off means no timer and no pictures. It uses more power.
- Export, import and reset cover exactly the keys in `KEYS` (not the login item). A property list; import takes only a regular file, is limited
  to 1 MiB, checks every known key's type first, skips unknown keys, sends missing ones back to default, and changes
  nothing for a bad file or one with only unknown keys. Reset asks first; Escape cancels and Return does not reset.
- Menu bar item: status line, style choice, "ตั้งค่า…", "เปิดเองตอน login" (off until clicked), Report Bug, Quit.
  Status is read each time the menu opens: working, missing Accessibility, or the shortcut not working (the first set's label); a missing
  Screen Recording grant is appended to the working text.
- Which windows are listed (`src/listing.rs`; same storage and read rules; default first):
  - `apps`: `all`, `active` (frontmost app at open), `others`.
  - `spaces`: `all`, `showing`, `hidden` (only windows not on a showing Space; minimized, hidden-app and windowless
    entries stay and follow their own settings). `screens`: `all`, `current` (the switcher's screen; a window belongs to the screen
    holding its center; unknown is kept).
  - `minimized`: `end`, `normal`, `hide`.
  - `hiddenApps`: `hide`, `end`, `normal`. `hide` collects nothing extra, so minimized (and other-Space) windows
    of a hidden app still follow their own rules. `end` and `normal` cover every window of a hidden app;
    choosing one unhides the app first.
  - `fullScreen`: `show`, `hide`. Full screen means every Space of the window has the full-screen Space type,
    which, unlike AXFullScreen, works for windows on other Spaces.
  - `windowless`: `hide`, `end`: one entry (ID 0) per regular app that answered AX with no window and has no
    titled window on a Space that is not showing (any such window without Screen Recording). Choosing it opens
    the app through NSWorkspace.
  - `order`: `recent`, `newest` (window ID), `alphabetical` (app, title), `space` (Mission Control order). The
    "at the end" groups (minimized, hidden, windowless, in that order) stay last.
  - `onePerApp` (bool, default false): keeps each app's most recently used window.
  - `exceptions` (string): one rule per line, `bundle.id`, `bundle.id | text in title`, `bundle.id | !text` (hides
    windows whose title does not contain the text, untitled ones included) or `bundle.id | nowindow` (hides only the
    windowless entry). Any case. Blank lines and rules with no text after `|` or `!` are ignored. The text
    `nowindow` alone is always the keyword and a leading `!` always negates; there is no escape.
- Selection: the previous window is picked from the filtered list in recent-use order, then found again in the
  chosen order. When the front window is filtered out, the first entry is picked; it is still recorded as
  recently used. Opening with Shift selects the last entry shown.
- In normal order, minimized and hidden-app windows sit with the other-Space windows, by recent use.
- Empty list: do nothing. One entry: select it.
- Options are stored in NSUserDefaults. Filter, look and mouse options are read when the switcher opens; shortcut
  sets, key groups and disabled apps apply as soon as they change.
  A missing or unknown value means the default (listed first).
  - `style`: `Thumbnails`, `App Icons`, `Titles` (also quick choices in the menu).
  - `size`: `medium`, `small` (x0.8), `large` (x1.25), `auto`: the largest of the three at which every entry is on
    one page with pictures at full size (no shrinking), else small. Chosen at open and kept for the session.
  - `theme`: `style` (Thumbnails light, Titles dark, App Icons follows the system), `system`, `light`, `dark`.
  - `titleText`: `window` (app name when empty), `app`, `both` ("app - title", app name when empty).
  - `truncation`: `end`, `middle`, `start`.
  - `statusIcons` (bool, default true): off hides all status icons and their space. With it on, the minimized
    icon always shows, and these bools (default true) add more: `spaceNumbers`, `fullScreenIcon`, `hiddenIcon`,
    `windowlessIcon`. Order of importance: minimized, hidden, full screen, no window, Space; when room is short the
    last ones are dropped, and titles truncate before the icons. The Space number counts every Space of the
    window's display (full-screen Spaces too) from 1 and shows only when that display has more than one; a window on
    several Spaces of a display gets a star. Space data is queried only when `spaceNumbers` or `fullScreenIcon`
    can show.
  - `appBadges` (bool, default true): the Dock's badge (`AXStatusLabel` of the `AXApplicationDockItem` with the
    app's bundle path) on the app icon. Read off the main thread after the panel shows, dropped if the session
    changed, never logged. Over 3 characters: "99+" for a number, else the first 3.
  - `tileButtons` (bool, default true): off means no hover buttons. While they show, the tile's badge (and in
    Titles its status icons) is hidden.
  - `showOn`: `pointer` (the screen under the pointer, else the active one), `active` (the screen with the
    keyboard focus), `menubar` (the first of NSScreen.screens). `screens: current` uses the same screen.
  - `delay`: `0`, `100`, `200`, `300`, `500` ms before the panel shows. The session, selection and keys work at
    once; a release before then switches and the panel never shows. Outside clicks are watched only once it shows.
  - `fadeOut` (bool, default false): the panel fades over 150 ms on close, ignoring the mouse. Focus does not
    wait for it. A new open ends the fade at once.
  - `sets` (string): one line per set, `shortcut,release,apps,spaces,screens`, e.g. `command+48,switch,,,`
    (48 is the Tab key code; `switch`, `stay` or `search`; an empty filter follows the general setting). Unusable and
    repeated lines are dropped; with none left, ⌘Tab.
  - `preview` (false), `previewFade` (true): bools, see Preview.
  - `movePointer`: `never`, `always`, `otherscreen` (only when the chosen window's center is on another screen than
    the pointer). After a switch, also one that reports an AX error, the pointer is warped to the window's center (AX frame read
    then, else the CoreGraphics one from the list). Skipped for windowless entries and unknown frames.
  - `sessionKeys` (string): `name=value` parts joined by commas, e.g. `close=13,hide=shift+4,search=`; names `next`,
    `previous`, `close`, `minimize`, `fullscreen`, `quit`, `hide`, `cancel`, `search`; a value is a key code,
    `shift+` code, or empty (no key). A missing or unusable part is the default, unless another part took that key;
    of two parts on one key the later wins.
  - `gesture`: `off`, `3h`, `3v`, `4h`, `4v` (fingers, axis). `haptics` (bool, default false). See Trackpad swipe.
  - `arrows` (true), `vim` (false), `actionKeys` (true), `searchKey` (true), `mouseHover` (false), `mouseClick` (true): bools.
  - `disabledApps` (string, empty): one rule per line, `bundle.id` or `bundle.id | fullscreen`.
- Styles:
  - Thumbnails: grid of window tiles with images.
  - App Icons: grid of large app icons with the selected window's name under it. No window images are captured.
  - Titles: vertical list, one row per window (app icon, title, minimized badge). Width follows the longest
    title within 320-640 pt (scaled by size); longer lists show fixed pages of rows. No window images are captured.
- Settings window: one non-resizable panel, created on first use and reused, closed with its button or Esc.
  440x740 pt. Above the tabs, shared by all of them, is one animated preview (`src/demo.rs`) with a one-line
  explanation. It follows the option under the pointer, the one just changed or the one with keyboard focus, shows
  the current value and marks that row; leaving a row keeps it, and opening the window or a tab shows the tab's
  first option. Each Actions key shows what it does to the selected window, the menu icon choices show a menu bar, and
  options without a picture of their own show plain switching with their explanation. Nothing animates while the window is closed or
  fully covered; there are no timers. Reduce Motion shows a still picture.
  Tabs "ทั่วไป" (start at login showing the real SMAppService state, menu bar icon, language, background
  capture, export, import, reset), "หน้าตา" (appearance, status icons, badges, tile buttons), "หน้าต่าง" (which windows), "ปุ่ม" (shortcuts, key groups, mouse, disabled apps), "ปุ่มคำสั่ง" (one button per rebindable action: press it, then a
  key; Esc ends, Backspace clears) and "การแสดง" (screen, delay, pointer, fade, preview, trackpad swipe and haptics); it shows the stored values each time it opens and
  follows the menu. Recording a shortcut ends with Esc, a tab or set change, or the window losing focus. The text lists are saved on every change; "เพิ่มแอป…" appends the bundle IDs of apps chosen
  from /Applications (system apps included). In the text view Tab leaves the field and Esc closes the window. A main menu with an Edit
  menu (never drawn) provides the editing shortcuts.

## Architecture
- `src/hotkey.rs`: active CGEventTap (session tap, head insert, default option) for keyDown, keyUp and flagsChanged on
  its own thread with its own CFRunLoop. The callback only runs the key engine over the applied `Config`, swallows
  keys, and posts `Command`s in order to the main queue with dispatch2. No AX, AppKit, blocking or
  allocation-heavy work in the callback. On tapDisabledByTimeout/UserInput: re-enable tap, cancel an open session.
  Every swallowed keyDown has its keyUp swallowed. Main ends the session on every close it starts.
- `src/gesture.rs`: a pure swipe recognizer and, only while `gesture` is on, a listen-only CGEventTap for gesture
  events on the main run loop (NSTouch is main-thread). It drives the session state in `hotkey.rs`. On
  tapDisabledByTimeout/UserInput: re-enable and cancel a swipe's open session.
- `src/keys.rs`: shortcuts, their stored text and labels.
- `src/windows.rs`: `list(Needs) -> Vec<Window>` (extra queries only when a setting needs them) and `focus(&Window)`. Queried on demand only. Window actions run on their own thread; close polls up to 10 s for the window to go.
  CGWindowListCopyWindowInfo (on-screen only, exclude desktop elements), keep layer 0, gives window ID, pid and order.
  For each regular-activation-policy app, AX gives kAXWindows, title, subrole, minimized. One thread per app via
  std::thread::scope; AXUIElement messaging timeout 0.15 s. Match by private `_AXUIElementGetWindow`.
  Keep AXStandardWindow and AXDialog subroles. Minimized windows go last.
  Other Spaces: a second CG snapshot (all windows) gives layer 0 windows of regular apps that are off screen, have
  a non-empty kCGWindowName (needs Screen Recording; drops full-screen toolbar strips) and a non-empty private
  `SLSCopySpacesForWindows` mask 6 result. Any other window that is neither on screen nor minimized is dropped.
  `SLSCopyWindowsWithOptionsAndTags` option 2 tells open windows from closed ones an app keeps (Keychain Access);
  closed ones are dropped, unless the app is hidden.
  Titles are kept as reported (possibly empty); the panel falls back to the app name.
  Focus: AXMinimized=false if needed, AXRaise, AXMain=true, then AXFrontmost=true on the app element.
  Focus on another Space: `NSRunningApplication` activate first (only this moves the screen to the Space), `GetProcessForPID`, private `_SLPSSetFrontProcessWithOptions(psn, id, 0x200)`, then two
  `SLPSPostEventRecordTo` make-key records. SkyLight is linked through `build.rs`.
- `src/listing.rs`: pure filtering, ordering and selection over `windows::Info`.
- `src/panel.rs`: non-activating NSPanel with a grid of tiles or a list of title rows; every number that depends
  on style and size comes from one `Metrics` value.
- `src/capture.rs`: one-shot ScreenCaptureKit thumbnails, captured while the switcher is open in the
  Thumbnails style (and in the background when set). Images stay in memory, are dropped on close unless background
  capture is on, and are never written to disk. Without Screen Recording, tiles show app icons.
- `src/settings.rs`: the stored options and the Settings window.
- `src/demo.rs`: the scenes, explanations and Core Animation drawing of the Settings preview.
- `src/main.rs`: NSApplication accessory policy, Accessibility prompt, command dispatch, menu bar
  (template image assets/menubar.png, status line, styles, Settings, login item through SMAppService, Report Bug,
  Quit). A login item awaiting approval opens System Settings' Login Items on click.

## Rules
- Read binding signatures in ~/.cargo/registry/src/*/objc2-*-0.3.2/src/generated before using them. Do not guess.
- Check every AXError. Respect the CF Copy/Create rule: owned pointers go in CFRetained::from_raw, borrowed in retain.
- Downcast CF values checked, never transmute. Each `unsafe` block gets a one-line SAFETY comment.
- No new dependencies except objc2-screen-capture-kit 0.3.2, block2 and
  objc2-service-management 0.3.2. Small code. No speculative options. Never log window titles.
- Do not touch files outside this repository. Do not run the app, commit, or change system settings.
- `cargo clippy --all-targets -- -D warnings` and `cargo test` must pass.
