use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use dispatch2::DispatchQueue;
use objc2_core_foundation::{CFMachPort, CFRetained, CFRunLoop, kCFRunLoopDefaultMode};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventMask, CGEventTapLocation, CGEventTapOptions,
    CGEventTapPlacement, CGEventTapProxy, CGEventType,
};

const KEY_TAB: i64 = 48;
const KEY_ESCAPE: i64 = 53;

static ACTIVE: AtomicBool = AtomicBool::new(false);
static SWALLOWED_TAB: AtomicBool = AtomicBool::new(false);
static SWALLOWED_ESCAPE: AtomicBool = AtomicBool::new(false);
static TAP: AtomicPtr<CFMachPort> = AtomicPtr::new(ptr::null_mut());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    Next,
    Prev,
    Commit,
    Cancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EventKind {
    KeyDown,
    KeyUp,
    FlagsChanged,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Modifiers {
    option: bool,
    shift: bool,
    command: bool,
    control: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct HotkeyState {
    active: bool,
    swallow_tab: bool,
    swallow_escape: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Outcome {
    swallow: bool,
    command: Option<Command>,
}

pub(crate) fn start() {
    std::thread::spawn(|| {
        let mask: CGEventMask = (1 << CGEventType::KeyDown.0)
            | (1 << CGEventType::KeyUp.0)
            | (1 << CGEventType::FlagsChanged.0);
        // SAFETY: callback matches CGEventTapCallBack and null user_info is allowed.
        let tap = unsafe {
            CGEvent::tap_create(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                mask,
                Some(callback),
                ptr::null_mut(),
            )
        };
        let Some(tap) = tap else {
            return unavailable("event tap creation: failed");
        };
        crate::log("event tap creation: ok");
        TAP.store(CFRetained::as_ptr(&tap).as_ptr(), Ordering::SeqCst);

        let Some(source) = CFMachPort::new_run_loop_source(None, Some(&tap), 0) else {
            return unavailable("event tap source creation: failed");
        };
        CGEvent::tap_enable(&tap, true);
        let Some(run_loop) = CFRunLoop::current() else {
            return unavailable("run loop unavailable");
        };
        // SAFETY: kCFRunLoopDefaultMode is a valid constant run loop mode.
        let mode = unsafe { kCFRunLoopDefaultMode };
        run_loop.add_source(Some(&source), mode);
        CFRunLoop::run();
        TAP.store(ptr::null_mut(), Ordering::SeqCst);
    });
}

fn unavailable(message: &str) {
    crate::log(message);
    TAP.store(ptr::null_mut(), Ordering::SeqCst);
}

pub(crate) fn tap_running() -> bool {
    let tap = TAP.load(Ordering::SeqCst);
    // SAFETY: a non-null TAP points to the live port owned by the hotkey thread.
    !tap.is_null() && CGEvent::tap_is_enabled(unsafe { &*tap })
}

fn post(command: Command) {
    DispatchQueue::main().exec_async(move || crate::dispatch(command));
}

fn decide(
    state: &mut HotkeyState,
    kind: EventKind,
    keycode: i64,
    modifiers: Modifiers,
    autorepeat: bool,
) -> Outcome {
    let outcome = |swallow, command| Outcome { swallow, command };
    // Active without Command means the release was missed (e.g. behind the lock screen).
    let missed =
        kind == EventKind::KeyDown && keycode != KEY_ESCAPE && state.active && !modifiers.command;
    if missed {
        state.active = false;
    }
    let cancel = missed.then_some(Command::Cancel);
    match kind {
        EventKind::KeyDown if keycode == KEY_TAB => {
            let chord = modifiers.command && !modifiers.option && !modifiers.control;
            let command = if modifiers.shift {
                Command::Prev
            } else {
                Command::Next
            };
            if autorepeat && state.swallow_tab {
                return outcome(true, (state.active && chord).then_some(command).or(cancel));
            }
            // A Tab already held before Command belongs to the app, which still needs its keyUp.
            if chord && !autorepeat {
                state.active = true;
                state.swallow_tab = true;
                return outcome(true, Some(command));
            }
            if !autorepeat {
                state.swallow_tab = false;
            }
            outcome(false, cancel)
        }
        EventKind::KeyDown if keycode == KEY_ESCAPE => {
            if autorepeat && state.swallow_escape {
                return outcome(true, None);
            }
            if state.active {
                state.active = false;
                state.swallow_escape = true;
                return outcome(true, Some(Command::Cancel));
            }
            if !autorepeat {
                state.swallow_escape = false;
            }
            outcome(false, None)
        }
        // Still active means Command is held: Cmd+Q/W/H must not reach the front app.
        EventKind::KeyDown => outcome(state.active, cancel),
        EventKind::KeyUp if keycode == KEY_TAB && state.swallow_tab => {
            state.swallow_tab = false;
            outcome(true, None)
        }
        EventKind::KeyUp if keycode == KEY_ESCAPE && state.swallow_escape => {
            state.swallow_escape = false;
            outcome(true, None)
        }
        EventKind::KeyUp => outcome(false, None),
        EventKind::FlagsChanged => {
            if state.active && !modifiers.command {
                state.active = false;
                return outcome(false, Some(Command::Commit));
            }
            outcome(false, None)
        }
    }
}

fn handle(kind: EventKind, keycode: i64, modifiers: Modifiers, autorepeat: bool) -> bool {
    let mut state = HotkeyState {
        active: ACTIVE.load(Ordering::SeqCst),
        swallow_tab: SWALLOWED_TAB.load(Ordering::SeqCst),
        swallow_escape: SWALLOWED_ESCAPE.load(Ordering::SeqCst),
    };
    let outcome = decide(&mut state, kind, keycode, modifiers, autorepeat);
    ACTIVE.store(state.active, Ordering::SeqCst);
    SWALLOWED_TAB.store(state.swallow_tab, Ordering::SeqCst);
    SWALLOWED_ESCAPE.store(state.swallow_escape, Ordering::SeqCst);
    if let Some(command) = outcome.command {
        post(command);
    }
    outcome.swallow
}

unsafe extern "C-unwind" fn callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: NonNull<CGEvent>,
    _user_info: *mut c_void,
) -> *mut CGEvent {
    if event_type == CGEventType::TapDisabledByTimeout
        || event_type == CGEventType::TapDisabledByUserInput
    {
        let tap = TAP.load(Ordering::SeqCst);
        if !tap.is_null() {
            // SAFETY: TAP points to the live port owned by the hotkey thread.
            unsafe { CGEvent::tap_enable(&*tap, true) };
        }
        if ACTIVE.swap(false, Ordering::SeqCst) {
            post(Command::Cancel);
        }
        return event.as_ptr();
    }

    // SAFETY: CoreGraphics supplies a valid event for the callback duration.
    let event_ref = unsafe { event.as_ref() };
    let kind = match event_type {
        CGEventType::KeyDown => EventKind::KeyDown,
        CGEventType::KeyUp => EventKind::KeyUp,
        CGEventType::FlagsChanged => EventKind::FlagsChanged,
        _ => return event.as_ptr(),
    };
    let keycode = if kind == EventKind::FlagsChanged {
        0
    } else {
        CGEvent::integer_value_field(Some(event_ref), CGEventField::KeyboardEventKeycode)
    };
    let autorepeat = kind == EventKind::KeyDown
        && CGEvent::integer_value_field(Some(event_ref), CGEventField::KeyboardEventAutorepeat)
            != 0;
    let flags = CGEvent::flags(Some(event_ref));
    let modifiers = Modifiers {
        option: flags.contains(CGEventFlags::MaskAlternate),
        shift: flags.contains(CGEventFlags::MaskShift),
        command: flags.contains(CGEventFlags::MaskCommand),
        control: flags.contains(CGEventFlags::MaskControl),
    };
    if handle(kind, keycode, modifiers, autorepeat) {
        ptr::null_mut()
    } else {
        event.as_ptr()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(clippy::type_complexity)]
    fn decision_table() {
        let none = Modifiers::default();
        let command_only = Modifiers {
            command: true,
            ..none
        };
        let command_shift = Modifiers {
            command: true,
            shift: true,
            ..none
        };
        let option_command = Modifiers {
            option: true,
            command: true,
            ..none
        };
        let command_control = Modifiers {
            command: true,
            control: true,
            ..none
        };
        let active = HotkeyState {
            active: true,
            swallow_tab: true,
            swallow_escape: false,
        };
        let cases: [(
            &str,
            EventKind,
            i64,
            Modifiers,
            bool,
            HotkeyState,
            bool,
            Option<Command>,
            HotkeyState,
        ); 15] = [
            (
                "chord opens forward",
                EventKind::KeyDown,
                KEY_TAB,
                command_only,
                false,
                HotkeyState::default(),
                true,
                Some(Command::Next),
                HotkeyState {
                    active: true,
                    swallow_tab: true,
                    swallow_escape: false,
                },
            ),
            (
                "shift moves backward",
                EventKind::KeyDown,
                KEY_TAB,
                command_shift,
                false,
                HotkeyState::default(),
                true,
                Some(Command::Prev),
                HotkeyState {
                    active: true,
                    swallow_tab: true,
                    swallow_escape: false,
                },
            ),
            (
                "option passthrough",
                EventKind::KeyDown,
                KEY_TAB,
                option_command,
                false,
                HotkeyState {
                    swallow_tab: true,
                    ..HotkeyState::default()
                },
                false,
                None,
                HotkeyState::default(),
            ),
            (
                "control passthrough",
                EventKind::KeyDown,
                KEY_TAB,
                command_control,
                false,
                HotkeyState::default(),
                false,
                None,
                HotkeyState::default(),
            ),
            (
                "command release commits",
                EventKind::FlagsChanged,
                0,
                none,
                false,
                active,
                false,
                Some(Command::Commit),
                HotkeyState {
                    active: false,
                    swallow_tab: true,
                    swallow_escape: false,
                },
            ),
            (
                "escape cancels",
                EventKind::KeyDown,
                KEY_ESCAPE,
                command_only,
                false,
                active,
                true,
                Some(Command::Cancel),
                HotkeyState {
                    active: false,
                    swallow_tab: true,
                    swallow_escape: true,
                },
            ),
            (
                "command+tab repeat moves selection",
                EventKind::KeyDown,
                KEY_TAB,
                command_only,
                true,
                active,
                true,
                Some(Command::Next),
                active,
            ),
            (
                "tab repeat after command release swallowed",
                EventKind::KeyDown,
                KEY_TAB,
                none,
                true,
                HotkeyState {
                    active: false,
                    swallow_tab: true,
                    swallow_escape: false,
                },
                true,
                None,
                HotkeyState {
                    active: false,
                    swallow_tab: true,
                    swallow_escape: false,
                },
            ),
            (
                "escape repeat after cancel swallowed",
                EventKind::KeyDown,
                KEY_ESCAPE,
                command_only,
                true,
                HotkeyState {
                    active: false,
                    swallow_tab: false,
                    swallow_escape: true,
                },
                true,
                None,
                HotkeyState {
                    active: false,
                    swallow_tab: false,
                    swallow_escape: true,
                },
            ),
            (
                "fresh non-repeat clears stale swallow flag",
                EventKind::KeyDown,
                KEY_TAB,
                none,
                false,
                HotkeyState {
                    active: false,
                    swallow_tab: true,
                    swallow_escape: false,
                },
                false,
                None,
                HotkeyState::default(),
            ),
            (
                "tab held before command passes through",
                EventKind::KeyDown,
                KEY_TAB,
                command_only,
                true,
                HotkeyState::default(),
                false,
                None,
                HotkeyState::default(),
            ),
            (
                "tab release after chord swallowed",
                EventKind::KeyUp,
                KEY_TAB,
                command_only,
                false,
                active,
                true,
                None,
                HotkeyState {
                    active: true,
                    ..HotkeyState::default()
                },
            ),
            (
                "command+q while active swallowed",
                EventKind::KeyDown,
                12,
                command_only,
                false,
                active,
                true,
                None,
                active,
            ),
            (
                "letter without command cancels and passes",
                EventKind::KeyDown,
                0,
                none,
                false,
                active,
                false,
                Some(Command::Cancel),
                HotkeyState {
                    active: false,
                    swallow_tab: true,
                    swallow_escape: false,
                },
            ),
            (
                "fresh tab without command cancels and passes",
                EventKind::KeyDown,
                KEY_TAB,
                none,
                false,
                active,
                false,
                Some(Command::Cancel),
                HotkeyState::default(),
            ),
        ];
        for (name, kind, keycode, modifiers, autorepeat, before, swallow, command, after) in cases {
            let mut state = before;
            let outcome = decide(&mut state, kind, keycode, modifiers, autorepeat);
            assert_eq!(outcome, Outcome { swallow, command }, "outcome: {name}");
            assert_eq!(state, after, "state: {name}");
        }
    }
}
