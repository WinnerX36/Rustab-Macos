# rustab spec

Light macOS window switcher in Rust. Native AppKit through objc2. Goals: small, fast, zero idle CPU.

## Behavior
- Command+Tab: open list, select the second entry (previous window). Repeat moves down, wraps.
- Command+Shift+Tab: move up, wraps. If it opens the list, it selects the last entry.
- Release Command: focus the selected window; unminimize it first when minimized.
- Esc while open: cancel. Esc and Tab are swallowed only while the switcher is active or for the Command+Tab chord.
- While open, other keys pressed with Command are swallowed (no Cmd+Q/W/H into the front app). A key other than
  Esc without Command means the release was missed: cancel and clear active; the key passes through (a held,
  already swallowed Tab stays swallowed).
- Command+Tab with Option or Control also held is not ours: pass it through.
- Lists windows on the current Space (front to back), then windows on other Spaces (full-screen ones included),
  then minimized windows. Selecting a window on another Space moves to that Space.
- Other-Space windows are ordered by recent use: the in-memory list (64 IDs) records the frontmost current-Space
  window on open and the chosen window on commit; unknown windows go last. Switches made outside rustab are not seen.
- Opening the app again while it runs (Finder, Spotlight, `open`) shows the menu bar menu at the pointer.
- Menu bar item: status line, style choice, "ตั้งค่า…", "เปิดเองตอน login" (off until clicked), Report Bug, Quit.
  Status is read each time the menu opens: working, missing Accessibility, or ⌘Tab not working; a missing
  Screen Recording grant is appended to the working text.
- Which windows are listed (`src/listing.rs`; same storage and read rules; default first):
  - `apps`: `all`, `active` (frontmost app at open), `others`.
  - `spaces`: `all`, `showing`. `screens`: `all`, `current` (the switcher's screen; a window belongs to the screen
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
  - `exceptions` (string): one rule per line, `bundle.id` or `bundle.id | text in title` (any case). Blank lines
    and rules with no text after `|` are ignored.
- Selection: the previous window is picked from the filtered list in recent-use order, then found again in the
  chosen order. When the front window is filtered out, the first entry is picked; it is still recorded as
  recently used. Opening with Shift selects the last entry shown.
- In normal order, minimized and hidden-app windows sit with the other-Space windows, by recent use.
- Empty list: do nothing. One entry: select it.
- Options are stored in NSUserDefaults and read when the switcher opens, so changes apply from the next open.
  A missing or unknown value means the default (listed first).
  - `style`: `Thumbnails`, `App Icons`, `Titles` (also quick choices in the menu).
  - `size`: `medium`, `small` (x0.8), `large` (x1.25).
  - `theme`: `style` (Thumbnails light, Titles dark, App Icons follows the system), `system`, `light`, `dark`.
  - `titleText`: `window` (app name when empty), `app`, `both` ("app - title", app name when empty).
  - `truncation`: `end`, `middle`, `start`.
  - `statusIcons` (bool, default true): off hides the minimized badge and its space.
- Styles:
  - Thumbnails: grid of window tiles with images.
  - App Icons: grid of large app icons with the selected window's name under it. No window images are captured.
  - Titles: vertical list, one row per window (app icon, title, minimized badge). Width follows the longest
    title within 320-640 pt (scaled by size); longer lists show fixed pages of rows. No window images are captured.
- Settings window: one non-resizable panel, created on first use and reused, closed with its button or Esc.
  Tabs "หน้าตา" (appearance) and "หน้าต่าง" (which windows); it shows the stored values each time it opens and
  follows the menu. The exceptions text is saved on every change; "เพิ่มแอป…" appends the bundle IDs of apps chosen
  from /Applications (system apps included). In the text view Tab leaves the field and Esc closes the window. A main menu with an Edit
  menu (never drawn) provides the editing shortcuts.

## Architecture
- `src/hotkey.rs`: active CGEventTap (session tap, head insert, default option) for keyDown, keyUp and flagsChanged on
  its own thread with its own CFRunLoop. The callback only updates an atomic/thread-local "active" flag, swallows keys,
  and posts `Command::{Next, Prev, Commit, Cancel}` in order to the main queue with dispatch2. No AX, AppKit,
  blocking or allocation-heavy work in the callback. On tapDisabledByTimeout/UserInput: re-enable tap, post Cancel
  if active, clear active. Swallow the keyUp of every Tab and Esc keyDown we
  swallowed. Other swallowed keys keep no state: their stray keyUp reaches the app and is harmless.
- `src/windows.rs`: `list(Needs) -> Vec<Window>` (extra queries only when a setting needs them) and `focus(&Window)`. Queried on demand only; no observers, no polling.
  CGWindowListCopyWindowInfo (on-screen only, exclude desktop elements), keep layer 0, gives window ID, pid and order.
  For each regular-activation-policy app, AX gives kAXWindows, title, subrole, minimized. One thread per app via
  std::thread::scope; AXUIElement messaging timeout 0.15 s. Match by private `_AXUIElementGetWindow`.
  Keep AXStandardWindow and AXDialog subroles. Minimized windows go last.
  Other Spaces: a second CG snapshot (all windows) gives layer 0 windows of regular apps that are off screen, have
  a non-empty kCGWindowName (needs Screen Recording; drops full-screen toolbar strips) and a non-empty private
  `SLSCopySpacesForWindows` mask 6 result. Any other window that is neither on screen nor minimized is dropped.
  Titles are kept as reported (possibly empty); the panel falls back to the app name.
  Focus: AXMinimized=false if needed, AXRaise, AXMain=true, then AXFrontmost=true on the app element.
  Focus on another Space: `NSRunningApplication` activate first (only this moves the screen to the Space), `GetProcessForPID`, private `_SLPSSetFrontProcessWithOptions(psn, id, 0x200)`, then two
  `SLPSPostEventRecordTo` make-key records. SkyLight is linked through `build.rs`.
- `src/listing.rs`: pure filtering, ordering and selection over `windows::Info`.
- `src/panel.rs`: non-activating NSPanel with a grid of tiles or a list of title rows; every number that depends
  on style and size comes from one `Metrics` value.
- `src/capture.rs`: one-shot ScreenCaptureKit thumbnails, captured only while the switcher is open in the
  Thumbnails style. Images stay in memory, are dropped on close, and are never written to disk. Without Screen Recording, tiles show app icons.
- `src/settings.rs`: the stored options and the Settings window.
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
