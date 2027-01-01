# rustab handoff (2027-01-01)

## Done
- Command+Tab / Command+Shift+Tab opens a thumbnail grid. Release Command to switch, Esc to cancel.
- The grid shows icon, title and window image; minimized windows and missing captures show the app icon.
- Menu bar item with Report Bug (writes `~/Library/Logs/rustab/report-<time>.md`) and Quit.

## Verified
- The user confirmed that the Option+Tab build switches to the right window. The log shows Command+Tab opening the grid.
- clippy has no warnings and 12 unit tests pass.
- First open 55 ms, later opens 18-30 ms, thumbnails complete in about 80-140 ms with 4 windows.
- Idle after use: about 45 MB RSS, 0.0% CPU.
- Accessibility and Screen Recording grants survive rebuilds signed with the `rustab-dev` certificate.

## Not tested
- Menu bar items, Esc, reverse order, held Tab, minimized windows, a hung app, several displays, full-screen Spaces, VoiceOver.
- An unresponsive app can delay the grid by 150 ms or more (the AX timeout).

## Open
- AltTab also uses Command+Tab and has a login LaunchAgent. Run only one of the two.
- rustab does not start at login.
- Some apps answer AXRaise with error -25205. The user reports that switching still works.
- Do not set `maskImage` on the panel's NSVisualEffectView: as the content view it made AppKit throw and abort the app.

## Commands
- `cargo clippy --all-targets -- -D warnings && cargo test`
- `./bundle.sh && open rustab.app` (quit the running copy first)
- Log: `~/Library/Logs/rustab/rustab.log`
