# rustab handoff (2027-01-01, version 0.2.0)

## Done
- Settings like AltTab's, in six tabs: general, appearance, windows, shortcuts, keys while open, display.
- Animated preview of each option at the top of the Settings window (`src/demo.rs`).
- Opt-in trackpad swipe (`src/gesture.rs`), off by default.
- SPEC.md describes the behaviour.

## Verified
- The user tried every set and the animated previews in the running app. 80 tests pass.
- 18 recorded swipes, replayed as straight lines, each open the switcher, move one window and switch on lift.
- Importing a file restores all 42 settings in a test of the storage code.

## Not tested
- The swipe with real fingers in the final version, several displays, Intel, macOS 14 to 26, VoiceOver.
- Start at login from the installed app, and hiding the menu bar icon and reopening.

## Learned
- Other Space: call NSRunningApplication activate before `_SLPSSetFrontProcessWithOptions`. The other way round the app
  becomes frontmost but the screen stays. It also failed from a process without NSApplication.
- A missing menu bar icon meant a full menu bar. Hide another icon, then Command-drag the R to the right.
- Do not set `maskImage` on the panel's NSVisualEffectView: as the content view it made AppKit throw and abort the app.

## Open
- Memory is about 66 MB after launch and 114 MB with the Settings window open. Settings is not freed when closed.
- Code cleanup after a review of everything since 0.1.0.
- Left out: Pro license, auto update, crash reports, notarization. Native tabs get no separate entries.

## Commands
- `cargo clippy --all-targets -- -D warnings && cargo test`
- `./bundle.sh && open rustab.app` (quit the running copy first); `./bundle.sh dmg` makes the installer
- Log: `~/Library/Logs/rustab/rustab.log`
