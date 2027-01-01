# AltTab 11.12.0: behavior notes

Craft Anything `--clean-room triage` refused to open the app (`feature_missing`, reason `clean_room`).
These notes come from the linked libraries, imported symbols, and saved preferences.
AltTab is GPL-3.0. No source or decompiled code was read or copied.

| Need | API AltTab imports | rustab choice |
|---|---|---|
| Catch shortcut | `CGEventTapCreate`, `CGEventTapEnable` | Same, public |
| List windows | `CGSCopyWindowsWithOptionsAndTags`, `SLSWindowQueryWindows` | `CGWindowListCopyWindowInfo`, public |
| Title, minimized state | `AXUIElementCopyMultipleAttributeValues` | AX attributes, public |
| Map AX element to window ID | `_AXUIElementGetWindow` | Same, private |
| Limit hung apps | `AXUIElementSetMessagingTimeout` | Same, 150 ms |
| Focus | `_SLPSSetFrontProcessWithOptions`, `SLPSPostEventRecordTo` | AX first, private fallback only if needed |
| Other Spaces | `CGSCopySpacesForWindows`, `_AXUIElementCreateWithRemoteToken` | Not in v1 |
| Thumbnails | `CGSHWCaptureWindowList`, ScreenCaptureKit | Not in v1 |

Baseline, idle: RSS 217,744 KB, CPU 0.0%.
