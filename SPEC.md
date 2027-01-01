# rustab spec

Light macOS window switcher in Rust. Native AppKit through objc2. Goals: small, fast, zero idle CPU.

## Behavior
- Command+Tab: open list, select the second entry (previous window). Repeat moves down, wraps.
- Command+Shift+Tab: move up, wraps. If it opens the list, it selects the last entry.
- Release Command: focus the selected window; unminimize it first when minimized.
- Esc while open: cancel. Esc and Tab are swallowed only while the switcher is active or for the Command+Tab chord.
- Command+Tab with Option or Control also held is not ours: pass it through.
- Lists windows on the current Space (front to back), then minimized windows.
- Empty list: do nothing. One entry: select it.

## Architecture
- `src/hotkey.rs`: active CGEventTap (session tap, head insert, default option) for keyDown, keyUp and flagsChanged on
  its own thread with its own CFRunLoop. The callback only updates an atomic/thread-local "active" flag, swallows keys,
  and posts `Command::{Next, Prev, Commit, Cancel}` in order to the main queue with dispatch2. No AX, AppKit,
  blocking or allocation-heavy work in the callback. On tapDisabledByTimeout/UserInput: re-enable tap, post Cancel
  if active, clear active. Swallow the keyUp of every keyDown we swallowed.
- `src/windows.rs`: `list() -> Vec<Window>` and `focus(&Window)`. Queried on demand only; no observers, no polling.
  CGWindowListCopyWindowInfo (on-screen only, exclude desktop elements), keep layer 0, gives window ID, pid and order.
  For each regular-activation-policy app, AX gives kAXWindows, title, subrole, minimized. One thread per app via
  std::thread::scope; AXUIElement messaging timeout 0.15 s. Match by private `_AXUIElementGetWindow`.
  Keep AXStandardWindow and AXDialog subroles. Minimized windows go last. A window that is neither on
  screen nor minimized is dropped. Empty title: fall back to the app name.
  Focus: AXMinimized=false if needed, AXRaise, AXMain=true, then AXFrontmost=true on the app element.
- `src/panel.rs`: non-activating NSPanel with a grid of window tiles.
- `src/capture.rs`: one-shot ScreenCaptureKit thumbnails, captured only while the switcher is open. Images stay in
  memory, are dropped on close, and are never written to disk. Without Screen Recording, tiles show app icons.
- `src/main.rs`: NSApplication accessory policy, Accessibility prompt, command dispatch, menu bar (milestone 3).

## Rules
- Read binding signatures in ~/.cargo/registry/src/*/objc2-*-0.3.2/src/generated before using them. Do not guess.
- Check every AXError. Respect the CF Copy/Create rule: owned pointers go in CFRetained::from_raw, borrowed in retain.
- Downcast CF values checked, never transmute. Each `unsafe` block gets a one-line SAFETY comment.
- No new dependencies except objc2-screen-capture-kit 0.3.2 and block2. Small code. No speculative options. Never log window titles.
- Do not touch files outside this repository. Do not run the app, commit, or change system settings.
- `cargo clippy --all-targets -- -D warnings` and `cargo test` must pass.
