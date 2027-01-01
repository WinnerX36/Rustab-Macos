use std::ffi::c_void;
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use dispatch2::DispatchQueue;
use objc2_core_foundation::{CFMachPort, CFRetained, CFRunLoop, kCFRunLoopDefaultMode};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventMask, CGEventTapLocation, CGEventTapOptions,
    CGEventTapPlacement, CGEventTapProxy, CGEventType,
};

use crate::keys::{Bindings, DEFAULT_KEYS, Modifiers, Shortcut};

const KEY_TAB: u16 = 48;
const KEY_ESCAPE: i64 = 53;
const KEY_RETURN: i64 = 36;
const KEY_SPACE: i64 = 49;

static TAP: AtomicPtr<CFMachPort> = AtomicPtr::new(ptr::null_mut());
static BLOCKED: AtomicBool = AtomicBool::new(false);
/// Number of the newest session; changed only under the `STATE` lock.
static SESSION: AtomicU32 = AtomicU32::new(0);
// Locked in the tap callback: main only holds it for a plain assignment, so it cannot stall input.
static STATE: Mutex<State> = Mutex::new(State::new());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Command {
    /// The chord of `Config::sets[set]` opened a session.
    Open {
        set: usize,
        forward: bool,
        session: u32,
    },
    Next,
    Prev,
    Commit,
    Cancel,
    Left,
    Right,
    Up,
    Down,
    Close,
    Minimize,
    FullScreen,
    Quit,
    Hide,
    /// Starts search in the open switcher.
    Search,
    Recorded(Shortcut),
    RecordCancel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Release {
    Switch,
    /// The switcher stays open until commit or cancel.
    Stay,
    /// Releasing the modifiers keeps the switcher open and starts search.
    Search,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Set {
    pub(crate) shortcut: Shortcut,
    pub(crate) release: Release,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Config {
    pub(crate) sets: [Option<Set>; 9],
    pub(crate) arrows: bool,
    pub(crate) vim: bool,
    /// Rebindable keys, as in `keys::ACTIONS`.
    pub(crate) keys: Bindings,
    /// Close, minimize, full screen, quit, hide, Return and Space. Esc always works, as do Return
    /// and Space with `Release::Stay`.
    pub(crate) actions: bool,
    /// The search key starts search.
    pub(crate) search: bool,
}

impl Config {
    pub(crate) const DEFAULT: Self = {
        let mut sets = [None; 9];
        sets[0] = Some(Set {
            shortcut: Shortcut {
                hold: Modifiers {
                    command: true,
                    option: false,
                    control: false,
                    shift: false,
                },
                key: KEY_TAB,
            },
            release: Release::Switch,
        });
        Self {
            sets,
            arrows: false,
            vim: false,
            actions: false,
            search: false,
            keys: DEFAULT_KEYS,
        }
    };
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EventKind {
    KeyDown,
    KeyUp,
    FlagsChanged,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct State {
    config: Config,
    /// A copy of the set that opened the switcher, so reconfiguring cannot strand it.
    session: Option<Set>,
    /// One bit per keycode whose keyDown was swallowed.
    swallowed: [u128; 2],
    recording: bool,
    /// The open session is in search; means nothing without a session.
    searching: bool,
    /// The search field has the keyboard, so keys may pass. Until then they are swallowed.
    typing: bool,
    /// Fingers opened the session, so no modifiers are held for it; means nothing without one.
    gesture: bool,
}

impl State {
    const fn new() -> Self {
        Self {
            config: Config::DEFAULT,
            session: None,
            swallowed: [0; 2],
            recording: false,
            searching: false,
            typing: false,
            gesture: false,
        }
    }

    /// What letting go of the modifiers, or lifting the fingers, does to the session.
    fn release(&mut self) -> Option<Command> {
        let set = self.session?;
        if self.searching || set.release == Release::Stay {
            None
        } else if set.release == Release::Search {
            (self.searching, self.typing) = (true, false);
            Some(Command::Search)
        } else {
            self.session = None;
            Some(Command::Commit)
        }
    }

    /// Opens set 1's session for a swipe, unless a session or a recording is under way.
    fn gesture_open(&mut self, blocked: bool) -> bool {
        if blocked || self.recording || self.session.is_some() {
            return false;
        }
        self.session = self.config.sets[0];
        (self.searching, self.gesture) = (false, true);
        self.session.is_some()
    }

    fn owns(&self, key: u16) -> bool {
        self.swallowed[usize::from(key / 128)] & (1 << (key % 128)) != 0
    }

    fn set_owned(&mut self, key: u16, owned: bool) {
        let bit = 1 << (key % 128);
        let word = &mut self.swallowed[usize::from(key / 128)];
        *word = if owned { *word | bit } else { *word & !bit };
    }

    fn end(&mut self) {
        // Return, Esc or keypad Enter may still be held: its repeats must not reach the next app.
        if self.session.take().is_some() && self.searching && self.typing {
            for key in [36, 53, 76] {
                self.set_owned(key, true);
            }
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Outcome {
    swallow: bool,
    command: Option<Command>,
}

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Takes effect at once; an open session keeps the shortcut and release action it opened with.
pub(crate) fn set_config(config: Config) {
    state().config = config;
}

/// Disables opening for the front app. An open session is not affected.
pub(crate) fn set_blocked(blocked: bool) {
    BLOCKED.store(blocked, Ordering::SeqCst);
}

/// The next key chord arrives as `Command::Recorded`. An open session is cancelled first.
pub(crate) fn start_recording() {
    let open = {
        let mut state = state();
        state.recording = true;
        state.session.take().is_some()
    };
    if open {
        post(Command::Cancel);
    }
}

pub(crate) fn stop_recording() {
    state().recording = false;
}

/// For a close that main starts, so releasing the modifiers does not commit again.
pub(crate) fn end_session(session: u32) {
    let mut state = state();
    // A newer session may already be waiting in the main queue.
    if SESSION.load(Ordering::SeqCst) == session {
        state.end();
    }
}

/// The search field of `session` has the keyboard.
pub(crate) fn search_ready(session: u32) {
    let mut state = state();
    if SESSION.load(Ordering::SeqCst) == session {
        state.typing = true;
    }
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

/// Returns the session number, or None when a swipe may not open the switcher.
pub(crate) fn gesture_open(forward: bool) -> Option<u32> {
    let blocked = BLOCKED.load(Ordering::SeqCst);
    let mut state = state();
    if !state.gesture_open(blocked) {
        return None;
    }
    let session = SESSION.fetch_add(1, Ordering::SeqCst) + 1;
    crate::gesture::post(Command::Open {
        set: 0,
        forward,
        session,
    });
    Some(session)
}

/// The state, if the session a swipe opened is still the open one.
fn gesture_session(session: u32) -> Option<MutexGuard<'static, State>> {
    let state = state();
    let open = state.gesture && state.session.is_some();
    (open && SESSION.load(Ordering::SeqCst) == session).then_some(state)
}

/// False once the session has ended by other means.
pub(crate) fn gesture_step(session: u32, forward: bool) -> bool {
    let Some(_state) = gesture_session(session) else {
        return false;
    };
    crate::gesture::post(if forward {
        Command::Next
    } else {
        Command::Prev
    });
    true
}

pub(crate) fn gesture_lift(session: u32) {
    if let Some(mut state) = gesture_session(session)
        && let Some(command) = state.release()
    {
        post(command);
    }
}

pub(crate) fn gesture_cancel(session: u32) {
    if let Some(mut state) = gesture_session(session) {
        state.session = None;
        post(Command::Cancel);
    }
}

fn post(command: Command) {
    DispatchQueue::main().exec_async(move || crate::dispatch(command));
}

fn decide(
    state: &mut State,
    blocked: bool,
    kind: EventKind,
    keycode: i64,
    modifiers: Modifiers,
    autorepeat: bool,
) -> Outcome {
    let outcome = |swallow, command| Outcome { swallow, command };
    let Some(key) = u16::try_from(keycode).ok().filter(|&key| key < 256) else {
        return Outcome::default();
    };
    match kind {
        EventKind::KeyDown => {}
        EventKind::KeyUp => {
            let owned = state.owns(key);
            state.set_owned(key, false);
            return outcome(owned, None);
        }
        EventKind::FlagsChanged => {
            let released = !state.gesture
                && state
                    .session
                    .is_some_and(|set| !modifiers.contains(set.shortcut.hold));
            let command = if released { state.release() } else { None };
            return outcome(false, command);
        }
    }
    let searching = state.searching && state.session.is_some();

    // A session without its modifiers means the release was missed (e.g. behind the lock screen).
    let missed = keycode != KEY_ESCAPE
        && !searching
        && !state.gesture
        && state.session.is_some_and(|set| {
            set.release == Release::Switch && !modifiers.contains(set.shortcut.hold)
        });
    if missed {
        state.session = None;
    }
    let cancel = missed.then_some(Command::Cancel);

    if autorepeat {
        // Held since before we took an interest: the app has the keyDown and must get the keyUp.
        if !state.owns(key) {
            // Held Backspace and arrows must repeat in the search field.
            let swallow = !(missed || searching && state.typing)
                && (state.session.is_some() || state.recording);
            return outcome(swallow, cancel);
        }
        // Only navigation repeats: a held W must not close window after window.
        let mut config = state.config;
        // In search only the set's chord and the field's keys act.
        if searching {
            config.keys = [None; 9];
        }
        let command = state.session.and_then(|set| {
            session_command(&config, set, key, modifiers).filter(|command| {
                matches!(
                    command,
                    Command::Next
                        | Command::Prev
                        | Command::Left
                        | Command::Right
                        | Command::Up
                        | Command::Down
                )
            })
        });
        return outcome(true, command.or(cancel));
    }

    state.set_owned(key, false);
    if missed {
        return outcome(false, cancel);
    }
    if state.recording {
        let command = if keycode == KEY_ESCAPE {
            Command::RecordCancel
        } else {
            Command::Recorded(Shortcut {
                hold: modifiers,
                key,
            })
        };
        state.recording = false;
        state.set_owned(key, true);
        return outcome(true, Some(command));
    }
    if searching && let Some(set) = state.session {
        let unshifted = |held| Modifiers {
            shift: false,
            ..held
        };
        // Only the set's own chord moves; a plain Tab belongs to the field.
        let chord = key == set.shortcut.key && unshifted(modifiers) == unshifted(set.shortcut.hold);
        let command = if chord {
            session_command(&state.config, set, key, modifiers)
        } else if state.typing {
            return outcome(false, None);
        } else if keycode == KEY_ESCAPE {
            state.session = None;
            Some(Command::Cancel)
        } else {
            None
        };
        state.set_owned(key, true);
        return outcome(true, command);
    }
    if let Some(set) = state.session {
        // Trigger plus an extra Option or Control is someone else's shortcut.
        let hold = set.shortcut.hold;
        if set.release != Release::Stay
            && key == set.shortcut.key
            && ((modifiers.option && !hold.option) || (modifiers.control && !hold.control))
        {
            return outcome(false, None);
        }
        let command = session_command(&state.config, set, key, modifiers);
        if matches!(command, Some(Command::Commit | Command::Cancel)) {
            state.session = None;
        }
        if command == Some(Command::Search) {
            (state.searching, state.typing) = (true, false);
        }
        state.set_owned(key, true);
        return outcome(true, command);
    }
    if blocked {
        return outcome(false, None);
    }
    // Exact matches first, so one set's Shift shortcut beats another's backward direction.
    let sets = state.config.sets.into_iter().enumerate();
    let sets = sets.filter_map(|(index, set)| Some((index, set?)));
    let opening = sets
        .clone()
        .find(|(_, set)| set.shortcut.key == key && set.shortcut.hold == modifiers)
        .map(|found| (found, true))
        .or_else(|| {
            let unshifted = Modifiers {
                shift: false,
                ..modifiers
            };
            sets.clone()
                .find(|(_, set)| {
                    modifiers.shift && set.shortcut.key == key && set.shortcut.hold == unshifted
                })
                .map(|found| (found, false))
        });
    let Some(((index, set), forward)) = opening else {
        return outcome(false, None);
    };
    state.session = Some(set);
    (state.searching, state.gesture) = (false, false);
    state.set_owned(key, true);
    let open = Command::Open {
        set: index,
        forward,
        session: 0,
    };
    outcome(true, Some(open))
}

/// In the order of `keys::ACTIONS`.
const COMMANDS: [Command; 9] = [
    Command::Next,
    Command::Prev,
    Command::Close,
    Command::Minimize,
    Command::FullScreen,
    Command::Quit,
    Command::Hide,
    Command::Cancel,
    Command::Search,
];

/// What a key means while the switcher is open.
fn session_command(config: &Config, set: Set, key: u16, modifiers: Modifiers) -> Option<Command> {
    if key == set.shortcut.key {
        let backward = modifiers.shift && !set.shortcut.hold.shift;
        return Some(if backward {
            Command::Prev
        } else {
            Command::Next
        });
    }
    let commits = config.actions || set.release != Release::Switch;
    // An extra modifier makes it another shortcut: Control-Command-Q must not quit an app.
    let held = set.shortcut.hold.contains(Modifiers {
        shift: false,
        ..modifiers
    });
    if i64::from(key) == KEY_ESCAPE {
        return Some(Command::Cancel);
    }
    // A key still on its default yields to vim, so H moves rather than hides.
    let vim = config.vim && matches!(key, 4 | 37 | 38 | 40);
    let bound = |shift| {
        let pressed = Some(Shortcut {
            hold: Modifiers {
                shift,
                ..Modifiers::default()
            },
            key,
        });
        COMMANDS.iter().enumerate().find_map(|(at, &command)| {
            let on = match command {
                Command::Next | Command::Prev | Command::Cancel => true,
                Command::Search => config.search,
                _ => config.actions,
            };
            let yields = vim && config.keys[at] == DEFAULT_KEYS[at];
            (on && !yields && config.keys[at] == pressed).then_some(command)
        })
    };
    // Shift beyond the set's own picks the Shift binding. Else the key alone counts, and the other
    // way round for a set that holds Shift, whose Shift is always down.
    let shift = modifiers.shift && !set.shortcut.hold.shift;
    if held && let Some(command) = bound(shift).or_else(|| bound(modifiers.shift != shift)) {
        return Some(command);
    }
    Some(match i64::from(key) {
        KEY_RETURN | KEY_SPACE if commits => Command::Commit,
        4 if config.vim => Command::Left,
        38 if config.vim => Command::Down,
        40 if config.vim => Command::Up,
        37 if config.vim => Command::Right,
        123 if config.arrows => Command::Left,
        124 if config.arrows => Command::Right,
        125 if config.arrows => Command::Down,
        126 if config.arrows => Command::Up,
        _ => return None,
    })
}

fn handle(kind: EventKind, keycode: i64, modifiers: Modifiers, autorepeat: bool) -> bool {
    let blocked = BLOCKED.load(Ordering::SeqCst);
    let mut state = state();
    let mut outcome = decide(&mut state, blocked, kind, keycode, modifiers, autorepeat);
    if let Some(Command::Open { session, .. }) = &mut outcome.command {
        *session = SESSION.fetch_add(1, Ordering::SeqCst) + 1;
    }
    // Under the lock, so a swipe on the main thread cannot queue its command out of order.
    if let Some(command) = outcome.command {
        post(command);
    }
    drop(state);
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
        let open = state().session.take().is_some();
        if open {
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
    use EventKind::{FlagsChanged, KeyDown, KeyUp};

    const TAB: i64 = KEY_TAB as i64;
    const NONE: Modifiers = Modifiers {
        command: false,
        option: false,
        control: false,
        shift: false,
    };
    const CMD: Modifiers = Modifiers {
        command: true,
        ..NONE
    };
    const SHIFT_CMD: Modifiers = Modifiers { shift: true, ..CMD };

    const fn open(set: usize, forward: bool) -> Command {
        Command::Open {
            set,
            forward,
            session: 0,
        }
    }

    fn owning(mut state: State, key: u16) -> State {
        state.set_owned(key, true);
        state
    }

    fn at(active: bool, tab: bool, escape: bool) -> State {
        let mut state = State::new();
        state.session = state.config.sets[0].filter(|_| active);
        state.set_owned(KEY_TAB, tab);
        state.set_owned(53, escape);
        state
    }

    /// Feeds one key event and checks what happened to it.
    #[track_caller]
    fn send(
        state: &mut State,
        kind: EventKind,
        key: i64,
        modifiers: Modifiers,
        swallow: bool,
        command: Option<Command>,
    ) {
        let outcome = decide(state, false, kind, key, modifiers, false);
        assert_eq!(outcome, Outcome { swallow, command });
    }

    fn set(hold: Modifiers, key: u16, release: Release) -> Option<Set> {
        Some(Set {
            shortcut: Shortcut { hold, key },
            release,
        })
    }

    #[test]
    fn actions_need_only_the_held_modifiers() {
        let config = Config {
            actions: true,
            ..Config::DEFAULT
        };
        let set = config.sets[0].unwrap();
        let control = Modifiers {
            control: true,
            ..CMD
        };
        assert_eq!(session_command(&config, set, 12, CMD), Some(Command::Quit));
        assert_eq!(
            session_command(&config, set, 12, SHIFT_CMD),
            Some(Command::Quit)
        );
        assert_eq!(session_command(&config, set, 12, control), None);
    }

    #[test]
    fn rebound_keys() {
        let key = |text| Shortcut::from_text(text);
        let mut config = Config {
            actions: true,
            search: true,
            ..Config::DEFAULT
        };
        // next=N, previous=shift+N, close=H, minimize=J, cancel=X, quit none, search=Tab.
        config.keys = [
            Some(Shortcut {
                hold: NONE,
                key: 45,
            }),
            key("shift+45"),
            Some(Shortcut { hold: NONE, key: 4 }),
            Some(Shortcut {
                hold: NONE,
                key: 38,
            }),
            None,
            None,
            None,
            Some(Shortcut { hold: NONE, key: 7 }),
            Some(Shortcut {
                hold: NONE,
                key: KEY_TAB,
            }),
        ];
        let set = config.sets[0].unwrap();
        let run = |config: &Config, key, modifiers| session_command(config, set, key, modifiers);
        assert_eq!(run(&config, 45, CMD), Some(Command::Next));
        assert_eq!(run(&config, 45, SHIFT_CMD), Some(Command::Prev));
        // Shift falls back to the plain binding.
        assert_eq!(run(&config, 4, SHIFT_CMD), Some(Command::Close));
        assert_eq!(run(&config, 7, CMD), Some(Command::Cancel));
        assert_eq!(run(&config, 53, CMD), Some(Command::Cancel));
        // The set's chord beats a binding on the same key.
        assert_eq!(run(&config, KEY_TAB, CMD), Some(Command::Next));
        let shifted = Set {
            shortcut: Shortcut {
                hold: SHIFT_CMD,
                ..set.shortcut
            },
            ..set
        };
        let held = |config: &Config| session_command(config, shifted, 45, SHIFT_CMD);
        assert_eq!(held(&config), Some(Command::Next));
        let mut only_shifted = config;
        only_shifted.keys[0] = None;
        assert_eq!(held(&only_shifted), Some(Command::Prev));
        // Emptied keys do nothing, the old defaults too.
        for old in [12, 13, 46, 1, 3] {
            assert_eq!(run(&config, old, CMD), None, "{old}");
        }
        // A moved key beats vim.
        config.vim = true;
        assert_eq!(run(&config, 4, CMD), Some(Command::Close));
        assert_eq!(run(&config, 38, CMD), Some(Command::Minimize));
        // A group switched off leaves its keys to vim; next and cancel stay.
        config.actions = false;
        assert_eq!(run(&config, 4, CMD), Some(Command::Left));
        assert_eq!(run(&config, 45, CMD), Some(Command::Next));

        let mut state = State::new();
        state.config = config;
        send(&mut state, KeyDown, TAB, CMD, true, Some(open(0, true)));
        send(&mut state, KeyDown, 45, CMD, true, Some(Command::Next));
        let repeat = decide(&mut state, false, KeyDown, 45, CMD, true);
        assert_eq!(repeat.command, Some(Command::Next));
        send(&mut state, KeyUp, 45, CMD, true, None);
        // In search the rebound keys are the field's.
        send(&mut state, KeyDown, 45, CMD, true, Some(Command::Next));
        (state.searching, state.typing) = (true, true);
        let repeat = decide(&mut state, false, KeyDown, 45, CMD, true);
        assert!(repeat.swallow && repeat.command.is_none());
        send(&mut state, KeyUp, 45, CMD, true, None);
        for key in [45, 7, 4] {
            send(&mut state, KeyDown, key, CMD, false, None);
        }
        state.searching = false;
        send(&mut state, KeyDown, 7, CMD, true, Some(Command::Cancel));
        assert_eq!(state.session, None);
        send(&mut state, KeyUp, 7, CMD, true, None);
    }

    #[test]
    fn several_sets() {
        let option = Modifiers {
            option: true,
            ..NONE
        };
        let mut state = State::new();
        state.config.sets[1] = set(SHIFT_CMD, KEY_TAB, Release::Switch);
        state.config.sets[8] = set(option, 50, Release::Switch);
        send(
            &mut state,
            KeyDown,
            TAB,
            SHIFT_CMD,
            true,
            Some(open(1, true)),
        );
        assert_eq!(state.session, state.config.sets[1]);
        // Shift is part of this set's hold, so releasing it switches.
        send(
            &mut state,
            FlagsChanged,
            0,
            CMD,
            false,
            Some(Command::Commit),
        );
        send(&mut state, KeyUp, TAB, CMD, true, None);
        send(&mut state, KeyDown, 50, option, true, Some(open(8, true)));
        send(&mut state, KeyDown, TAB, option, true, None);
        send(
            &mut state,
            FlagsChanged,
            0,
            NONE,
            false,
            Some(Command::Commit),
        );
        state.config.sets = [None; 9];
        send(&mut state, KeyDown, 48, CMD, false, None);
    }

    #[test]
    fn navigation_and_action_keys() {
        let mut state = at(true, false, false);
        // Every group off: swallowed, no command.
        for key in [123, 4, 13, 36, 49] {
            send(&mut state, KeyDown, key, CMD, true, None);
            send(&mut state, KeyUp, key, CMD, true, None);
        }
        state.config.actions = true;
        send(&mut state, KeyDown, 4, CMD, true, Some(Command::Hide));
        state.config.vim = true;
        state.config.arrows = true;
        for (key, command) in [
            (4, Command::Left),
            (38, Command::Down),
            (40, Command::Up),
            (37, Command::Right),
            (123, Command::Left),
            (124, Command::Right),
            (125, Command::Down),
            (126, Command::Up),
            (13, Command::Close),
            (46, Command::Minimize),
            (3, Command::FullScreen),
            (12, Command::Quit),
        ] {
            send(&mut state, KeyDown, key, CMD, true, Some(command));
            let repeat = decide(&mut state, false, KeyDown, key, CMD, true);
            let navigates = matches!(key, 4 | 37 | 38 | 40 | 123..=126);
            assert!(repeat.swallow);
            assert_eq!(repeat.command, navigates.then_some(command), "{key}");
            send(&mut state, KeyUp, key, CMD, true, None);
        }
        for key in [36, 49] {
            state.session = state.config.sets[0];
            send(&mut state, KeyDown, key, CMD, true, Some(Command::Commit));
            send(&mut state, FlagsChanged, 0, NONE, false, None);
            send(&mut state, KeyUp, key, NONE, true, None);
        }
    }

    #[test]
    fn held_before_open_stays_with_the_app() {
        let mut state = at(true, false, false);
        state.config.actions = true;
        let repeat = decide(&mut state, false, KeyDown, 13, CMD, true);
        assert!(repeat.swallow && repeat.command.is_none());
        send(&mut state, KeyUp, 13, CMD, false, None);
    }

    #[test]
    fn stays_open_after_release() {
        let mut state = State::new();
        state.config.sets[0] = set(CMD, KEY_TAB, Release::Stay);
        state.config.vim = true;
        send(&mut state, KeyDown, TAB, CMD, true, Some(open(0, true)));
        send(&mut state, KeyUp, TAB, CMD, true, None);
        send(&mut state, FlagsChanged, 0, NONE, false, None);
        send(&mut state, KeyDown, TAB, NONE, true, Some(Command::Next));
        send(&mut state, KeyDown, 38, NONE, true, Some(Command::Down));
        send(&mut state, KeyDown, 0, NONE, true, None);
        send(&mut state, KeyDown, 36, NONE, true, Some(Command::Commit));
        assert_eq!(state.session, None);
        send(&mut state, KeyUp, 36, NONE, true, None);
        send(&mut state, KeyDown, 0, NONE, false, None);
    }

    #[test]
    fn s_starts_search_and_keys_reach_the_field() {
        let mut state = State::new();
        state.config.search = true;
        state.config.actions = true;
        send(&mut state, KeyDown, TAB, CMD, true, Some(open(0, true)));
        send(&mut state, KeyDown, 1, CMD, true, Some(Command::Search));
        // Nothing reaches the front app before the field has the keyboard.
        send(&mut state, KeyDown, 12, CMD, true, None);
        send(&mut state, KeyUp, 12, CMD, true, None);
        state.typing = true;
        let repeat = decide(&mut state, false, KeyDown, 1, CMD, true);
        assert!(repeat.swallow && repeat.command.is_none());
        send(&mut state, FlagsChanged, 0, NONE, false, None);
        send(&mut state, KeyUp, 1, NONE, true, None);
        // Letters, including the action keys, plain Tab, Return and Esc pass.
        for key in [13, 46, 12, 1, TAB, 36, 53, 51] {
            send(&mut state, KeyDown, key, NONE, false, None);
            let repeat = decide(&mut state, false, KeyDown, key, NONE, true);
            assert_eq!(repeat, Outcome::default(), "{key}");
            send(&mut state, KeyUp, key, NONE, false, None);
        }
        send(&mut state, KeyDown, 13, CMD, false, None);
        // The set's own chord still moves, and releasing it does not switch.
        send(&mut state, KeyDown, TAB, CMD, true, Some(Command::Next));
        send(
            &mut state,
            KeyDown,
            TAB,
            SHIFT_CMD,
            true,
            Some(Command::Prev),
        );
        send(&mut state, FlagsChanged, 0, NONE, false, None);
        send(&mut state, KeyUp, TAB, NONE, true, None);
        assert!(state.session.is_some());
        // A Return held past the switch stays out of the next app; a new press gets there.
        send(&mut state, KeyDown, 36, NONE, false, None);
        state.end();
        assert!(decide(&mut state, false, KeyDown, 36, NONE, true).swallow);
        send(&mut state, KeyUp, 36, NONE, true, None);
        send(&mut state, KeyDown, 36, NONE, false, None);
        send(&mut state, KeyDown, 53, NONE, false, None);
        send(&mut state, KeyUp, 53, NONE, false, None);
        // The next session starts out of search.
        send(&mut state, KeyDown, TAB, CMD, true, Some(open(0, true)));
        send(
            &mut state,
            FlagsChanged,
            0,
            NONE,
            false,
            Some(Command::Commit),
        );
    }

    #[test]
    fn releasing_can_start_search() {
        let mut state = State::new();
        state.config.sets[0] = set(CMD, KEY_TAB, Release::Search);
        send(&mut state, KeyDown, TAB, CMD, true, Some(open(0, true)));
        send(
            &mut state,
            FlagsChanged,
            0,
            NONE,
            false,
            Some(Command::Search),
        );
        send(&mut state, FlagsChanged, 0, NONE, false, None);
        send(&mut state, KeyUp, TAB, NONE, true, None);
        send(&mut state, KeyDown, 53, NONE, true, Some(Command::Cancel));
        assert_eq!(state.session, None);
        send(&mut state, KeyUp, 53, NONE, true, None);
        // Return switches before the release, as the release would not.
        send(&mut state, KeyDown, TAB, CMD, true, Some(open(0, true)));
        send(&mut state, KeyDown, 36, CMD, true, Some(Command::Commit));
    }

    #[test]
    fn gesture_session() {
        let opened = |release| {
            let mut state = State::new();
            state.config.sets[0] = set(CMD, KEY_TAB, release);
            assert!(state.gesture_open(false));
            state
        };
        // Keys and modifiers without the shortcut's hold neither cancel nor commit.
        let mut state = opened(Release::Switch);
        send(&mut state, FlagsChanged, 0, CMD, false, None);
        send(&mut state, FlagsChanged, 0, NONE, false, None);
        send(&mut state, KeyDown, 0, NONE, true, None);
        send(&mut state, KeyDown, TAB, NONE, true, Some(Command::Next));
        assert!(!state.gesture_open(false), "already open");
        assert_eq!(state.release(), Some(Command::Commit));
        assert_eq!(state.release(), None);
        let mut state = opened(Release::Switch);
        send(&mut state, KeyDown, 53, NONE, true, Some(Command::Cancel));
        assert_eq!(state.release(), None);
        assert_eq!(opened(Release::Stay).release(), None);
        let mut state = opened(Release::Search);
        assert_eq!(state.release(), Some(Command::Search));
        assert_eq!(state.release(), None);
        assert!(state.session.is_some());

        assert!(!State::new().gesture_open(true), "blocked");
        let mut state = State::new();
        state.recording = true;
        assert!(!state.gesture_open(false), "recording");
        // The next keyboard session commits on release again.
        let mut state = opened(Release::Switch);
        state.session = None;
        send(&mut state, KeyDown, TAB, CMD, true, Some(open(0, true)));
        send(
            &mut state,
            FlagsChanged,
            0,
            NONE,
            false,
            Some(Command::Commit),
        );
        // No session of this number is open.
        assert!(super::gesture_session(u32::MAX).is_none());
    }

    #[test]
    fn blocked_only_stops_opening() {
        let mut state = State::new();
        let blocked = decide(&mut state, true, KeyDown, TAB, CMD, false);
        assert_eq!(blocked, Outcome::default());
        send(&mut state, KeyUp, TAB, CMD, false, None);
        send(&mut state, KeyDown, TAB, CMD, true, Some(open(0, true)));
        let next = decide(&mut state, true, KeyDown, TAB, CMD, false);
        assert_eq!(next.command, Some(Command::Next));
        let release = decide(&mut state, true, FlagsChanged, 0, NONE, false);
        assert_eq!(release.command, Some(Command::Commit));
    }

    #[test]
    fn recording() {
        let mut state = State::new();
        state.recording = true;
        send(&mut state, FlagsChanged, 0, CMD, false, None);
        let plain = Shortcut { hold: NONE, key: 0 };
        let recorded = Some(Command::Recorded(plain));
        send(&mut state, KeyDown, 0, NONE, true, recorded);
        state.recording = true;
        let chord = Shortcut { hold: CMD, key: 48 };
        send(
            &mut state,
            KeyDown,
            TAB,
            CMD,
            true,
            Some(Command::Recorded(chord)),
        );
        assert!(!state.recording && state.session.is_none());
        let repeat = decide(&mut state, false, KeyDown, TAB, CMD, true);
        assert!(repeat.swallow && repeat.command.is_none());
        send(&mut state, KeyUp, TAB, CMD, true, None);
        state.recording = true;
        send(
            &mut state,
            KeyDown,
            53,
            NONE,
            true,
            Some(Command::RecordCancel),
        );
        assert!(!state.recording);
        send(&mut state, KeyUp, 53, NONE, true, None);
    }

    #[test]
    fn changes_during_a_session() {
        let mut state = State::new();
        send(&mut state, KeyDown, TAB, CMD, true, Some(open(0, true)));
        state.config.sets = [None; 9];
        send(
            &mut state,
            FlagsChanged,
            0,
            NONE,
            false,
            Some(Command::Commit),
        );
        send(&mut state, KeyUp, TAB, NONE, true, None);
        // What `end_session` does.
        state = at(true, false, false);
        state.session = None;
        send(&mut state, FlagsChanged, 0, NONE, false, None);
    }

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
        let active = at(true, true, false);
        let cases: [(
            &str,
            EventKind,
            i64,
            Modifiers,
            bool,
            State,
            bool,
            Option<Command>,
            State,
        ); 15] = [
            (
                "chord opens forward",
                EventKind::KeyDown,
                TAB,
                command_only,
                false,
                State::new(),
                true,
                Some(open(0, true)),
                at(true, true, false),
            ),
            (
                "shift moves backward",
                EventKind::KeyDown,
                TAB,
                command_shift,
                false,
                State::new(),
                true,
                Some(open(0, false)),
                at(true, true, false),
            ),
            (
                "option passthrough",
                EventKind::KeyDown,
                TAB,
                option_command,
                false,
                at(false, true, false),
                false,
                None,
                State::new(),
            ),
            (
                "control passthrough",
                EventKind::KeyDown,
                TAB,
                command_control,
                false,
                State::new(),
                false,
                None,
                State::new(),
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
                at(false, true, false),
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
                at(false, true, true),
            ),
            (
                "command+tab repeat moves selection",
                EventKind::KeyDown,
                TAB,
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
                TAB,
                none,
                true,
                at(false, true, false),
                true,
                None,
                at(false, true, false),
            ),
            (
                "escape repeat after cancel swallowed",
                EventKind::KeyDown,
                KEY_ESCAPE,
                command_only,
                true,
                at(false, false, true),
                true,
                None,
                at(false, false, true),
            ),
            (
                "fresh non-repeat clears stale swallow flag",
                EventKind::KeyDown,
                TAB,
                none,
                false,
                at(false, true, false),
                false,
                None,
                State::new(),
            ),
            (
                "tab held before command passes through",
                EventKind::KeyDown,
                TAB,
                command_only,
                true,
                State::new(),
                false,
                None,
                State::new(),
            ),
            (
                "tab release after chord swallowed",
                EventKind::KeyUp,
                TAB,
                command_only,
                false,
                active,
                true,
                None,
                at(true, false, false),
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
                owning(active, 12),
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
                at(false, true, false),
            ),
            (
                "fresh tab without command cancels and passes",
                EventKind::KeyDown,
                TAB,
                none,
                false,
                active,
                false,
                Some(Command::Cancel),
                State::new(),
            ),
        ];
        for (name, kind, keycode, modifiers, autorepeat, before, swallow, command, after) in cases {
            let mut state = before;
            let outcome = decide(&mut state, false, kind, keycode, modifiers, autorepeat);
            assert_eq!(outcome, Outcome { swallow, command }, "outcome: {name}");
            assert_eq!(state, after, "state: {name}");
        }
    }
}
