# rustab handoff (2027-01-01)

## Done
- Command+Tab / Command+Shift+Tab opens the switcher. Release Command to switch, Esc to cancel.
- Two styles, chosen in the menu: Thumbnails (grid with window images) and Titles (dark list).
- Windows of all Spaces are listed, full-screen ones included; selecting one moves to its Space.
- Menu bar item: status line, style, start at login (off until clicked), Report Bug, Quit.
  Opening `rustab.app` again while it runs shows the same menu.
- App icon and menu bar icon made from the user's R picture.
- Command+Q/W/H and other keys no longer reach the front app while the switcher is open.

## Verified
- The user switched to a full-screen Brave window on another Space with Command+Tab and could type at once. No focus error in the log.
- The menu bar icon and its menu were seen on screen. clippy has no warnings, 16 unit tests pass.
- Switcher opens in 23-30 ms with 3-4 windows. About 48 MB RSS after use.

## Not tested
- Titles style in the running app, login toggle, Report Bug, Quit, menu by opening the app again, Esc, reverse order,
  Command+Q while open, minimized windows, hidden apps, a hung app, several displays, VoiceOver.
- One app with windows on two Spaces: the exact window may not be chosen.
- An unresponsive app can delay the switcher by 150 ms or more (the AX timeout).

## Learned
- Other Space: call NSRunningApplication activate before `_SLPSSetFrontProcessWithOptions`. The other way round the app
  becomes frontmost but the screen stays. It also failed from a process without NSApplication.
- A missing menu bar icon meant a full menu bar. Hide another icon, then Command-drag the R to the right.
- Do not set `maskImage` on the panel's NSVisualEffectView: as the content view it made AppKit throw and abort the app.

## Open
- Next: a Settings window with AltTab's options, in five sets: appearance; window filters and order; shortcuts, mouse and
  trackpad; display, delays, preview and search; general. Left out: Pro license, auto update, crash reports.
- AltTab also uses Command+Tab and has a login LaunchAgent. Run only one of the two.

## Commands
- `cargo clippy --all-targets -- -D warnings && cargo test`
- `./bundle.sh && open rustab.app` (quit the running copy first)
- Log: `~/Library/Logs/rustab/rustab.log`
