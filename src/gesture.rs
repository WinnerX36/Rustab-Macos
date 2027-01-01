//! Opt-in trackpad swipe: the recognizer and the event tap that feeds it.

use std::cell::Cell;
use std::ffi::c_void;
use std::ptr::{self, NonNull};

use dispatch2::DispatchQueue;
use objc2::rc::autoreleasepool;
use objc2_app_kit::{
    NSEvent, NSHapticFeedbackManager, NSHapticFeedbackPattern, NSHapticFeedbackPerformanceTime,
    NSHapticFeedbackPerformer, NSTouchPhase,
};
use objc2_application_services::AXIsProcessTrusted;
use objc2_core_foundation::{
    CFMachPort, CFRetained, CFRunLoop, CFRunLoopSource, kCFRunLoopCommonModes,
};
use objc2_core_graphics::{
    CGEvent, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement, CGEventTapProxy,
    CGEventType,
};

use crate::panel::Gesture;
use crate::{hotkey, settings};

/// NSEventTypeGesture, which CGEventType does not name.
const GESTURE_EVENT: u32 = 29;
/// Pad width over height: vertical travel is divided by it, so one distance fits both axes.
const ASPECT: f64 = 1.6;
/// Travel, in pad widths, that opens the switcher.
const START: f64 = 0.03;
/// Travel, in pad widths, per further step.
const STEP: f64 = 0.15;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Output {
    Open { forward: bool },
    Step { forward: bool },
    Commit,
}

#[derive(Clone, Copy)]
enum Phase {
    /// Until at most one finger is down.
    Ignore,
    Idle,
    /// Where all the fingers landed, as (along, across).
    Tracking((f64, f64)),
    /// `last` is None while the finger count is off, as the mean jumps then.
    Open {
        travel: f64,
        last: Option<f64>,
    },
}

#[derive(Clone, Copy)]
struct Recognizer {
    fingers: usize,
    vertical: bool,
    phase: Phase,
}

impl Recognizer {
    /// Ignores fingers that are already down.
    const fn new(fingers: usize, vertical: bool) -> Self {
        Self {
            fingers,
            vertical,
            phase: Phase::Ignore,
        }
    }

    fn of(gesture: Gesture) -> Option<Self> {
        match gesture {
            Gesture::Off => None,
            Gesture::ThreeHorizontal => Some(Self::new(3, false)),
            Gesture::ThreeVertical => Some(Self::new(3, true)),
            Gesture::FourHorizontal => Some(Self::new(4, false)),
            Gesture::FourVertical => Some(Self::new(4, true)),
        }
    }

    /// Nothing more until the fingers are lifted.
    fn cancel(&mut self) {
        self.phase = Phase::Ignore;
    }

    /// `count` fingers touch the pad with their mean at `(x, y)`, each 0 to 1 from the bottom left.
    fn feed(&mut self, count: usize, (x, y): (f64, f64)) -> Option<Output> {
        let y = y / ASPECT;
        // Positive is next: right, or down.
        let (along, across) = if self.vertical { (-y, x) } else { (x, y) };
        let all = count == self.fingers;
        match self.phase {
            Phase::Ignore if count <= 1 => self.phase = Phase::Idle,
            Phase::Ignore => {}
            _ if count > self.fingers && !matches!(self.phase, Phase::Open { .. }) => self.cancel(),
            Phase::Idle if all => self.phase = Phase::Tracking((along, across)),
            Phase::Idle => {}
            Phase::Tracking(_) if !all => self.phase = Phase::Idle,
            Phase::Tracking(start) => {
                let (moved, off) = (along - start.0, across - start.1);
                if moved.abs().max(off.abs()) < START {
                } else if moved.abs() > off.abs() {
                    self.phase = Phase::Open {
                        travel: 0.0,
                        last: Some(along),
                    };
                    return Some(Output::Open {
                        forward: moved > 0.0,
                    });
                } else {
                    self.cancel();
                }
            }
            Phase::Open { .. } if count <= 1 => {
                self.phase = Phase::Idle;
                return Some(Output::Commit);
            }
            Phase::Open {
                ref mut travel,
                ref mut last,
            } => {
                if let (true, Some(last)) = (all, *last) {
                    *travel += along - last;
                }
                *last = all.then_some(along);
                // One step per event; the rest carries over.
                if travel.abs() >= STEP {
                    let forward = *travel > 0.0;
                    *travel -= STEP.copysign(*travel);
                    return Some(Output::Step { forward });
                }
            }
        }
        None
    }
}

#[derive(Clone, Copy)]
struct Live {
    recognizer: Recognizer,
    /// The session the last swipe opened.
    session: u32,
}

type Tap = (CFRetained<CFMachPort>, CFRetained<CFRunLoopSource>);

// All on the main thread: the tap's source is on its run loop.
thread_local! {
    static TAP: Cell<Option<Tap>> = const { Cell::new(None) };
    static LIVE: Cell<Option<Live>> = const { Cell::new(None) };
}

/// Installs or removes the tap to match the setting. Main thread only.
pub(crate) fn configure() {
    stop();
    // SAFETY: AXIsProcessTrusted has no preconditions.
    if !unsafe { AXIsProcessTrusted() } {
        return;
    }
    let Some(recognizer) = Recognizer::of(settings::gesture()) else {
        return;
    };
    // SAFETY: callback matches CGEventTapCallBack and null user_info is allowed.
    let tap = unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::SessionEventTap,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::ListenOnly,
            1 << GESTURE_EVENT,
            Some(callback),
            ptr::null_mut(),
        )
    };
    let Some(tap) = tap else {
        return crate::log("gesture tap creation: failed");
    };
    let source = CFMachPort::new_run_loop_source(None, Some(&tap), 0);
    let (Some(source), Some(run_loop)) = (source, CFRunLoop::main()) else {
        tap.invalidate();
        return crate::log("gesture tap source: failed");
    };
    // SAFETY: kCFRunLoopCommonModes is a valid constant; common, so menus do not queue swipes.
    run_loop.add_source(Some(&source), unsafe { kCFRunLoopCommonModes });
    CGEvent::tap_enable(&tap, true);
    LIVE.set(Some(Live {
        recognizer,
        session: 0,
    }));
    TAP.set(Some((tap, source)));
    crate::log("gesture tap creation: ok");
}

fn stop() {
    if let Some(live) = LIVE.take() {
        hotkey::gesture_cancel(live.session);
    }
    if let Some((tap, source)) = TAP.take() {
        CGEvent::tap_enable(&tap, false);
        if let Some(run_loop) = CFRunLoop::main() {
            // SAFETY: kCFRunLoopCommonModes is a valid constant run loop mode.
            run_loop.remove_source(Some(&source), unsafe { kCFRunLoopCommonModes });
        }
        tap.invalidate();
    }
}

/// Drops a swipe whose lift may never arrive; a keyboard session is left alone. Main thread only.
pub(crate) fn cancel() {
    if let Some(mut live) = LIVE.get() {
        hotkey::gesture_cancel(live.session);
        live.recognizer.cancel();
        LIVE.set(Some(live));
    }
}

/// A command the swipe caused, with a haptic tap if it changes the selection.
pub(crate) fn post(command: hotkey::Command) {
    DispatchQueue::main().exec_async(move || {
        autoreleasepool(|_| {
            let before = crate::selected_index();
            crate::dispatch(command);
            let after = crate::selected_index();
            if after.is_some() && after != before && settings::haptics() {
                NSHapticFeedbackManager::defaultPerformer().performFeedbackPattern_performanceTime(
                    NSHapticFeedbackPattern::Alignment,
                    NSHapticFeedbackPerformanceTime::Now,
                );
            }
        });
    });
}

/// (fingers touching, their mean position, whether the touch set is empty, which counts as no
/// fingers); None if the event has no NSEvent.
fn touches(event: &CGEvent) -> Option<(usize, (f64, f64), bool)> {
    let all = NSEvent::eventWithCGEvent(event)?.allTouches();
    let (mut count, mut x, mut y) = (0, 0.0, 0.0);
    for touch in all.iter() {
        if !touch.isResting() && touch.phase().intersects(NSTouchPhase::Touching) {
            let at = touch.normalizedPosition();
            (count, x, y) = (count + 1, x + at.x, y + at.y);
        }
    }
    let n = count.max(1) as f64;
    Some((count, (x / n, y / n), all.is_empty()))
}

fn handle(event: &CGEvent) {
    let (Some(mut live), Some((count, mean, empty))) = (LIVE.get(), touches(event)) else {
        return;
    };
    match live.recognizer.feed(count, mean) {
        Some(Output::Open { forward }) => match hotkey::gesture_open(forward) {
            Some(session) => {
                live.session = session;
                crate::log("gesture open");
            }
            None => live.recognizer.cancel(),
        },
        Some(Output::Step { forward }) if !hotkey::gesture_step(live.session, forward) => {
            live.recognizer.cancel();
        }
        Some(Output::Step { .. }) => {}
        Some(Output::Commit) => {
            crate::log(format!("gesture commit fingers={count} empty={empty}"));
            hotkey::gesture_lift(live.session);
        }
        None => {}
    }
    LIVE.set(Some(live));
}

unsafe extern "C-unwind" fn callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: NonNull<CGEvent>,
    _user_info: *mut c_void,
) -> *mut CGEvent {
    autoreleasepool(|_| {
        if event_type == CGEventType::TapDisabledByTimeout
            || event_type == CGEventType::TapDisabledByUserInput
        {
            if let Some(tap) = TAP.take() {
                CGEvent::tap_enable(&tap.0, true);
                TAP.set(Some(tap));
            }
            cancel();
        } else if event_type.0 == GESTURE_EVENT {
            // SAFETY: CoreGraphics supplies a valid event for the callback duration.
            handle(unsafe { event.as_ref() });
        }
    });
    event.as_ptr()
}

#[cfg(test)]
mod tests {
    use super::*;
    use Output::Commit;

    const NEXT: Output = Output::Step { forward: true };
    const PREV: Output = Output::Step { forward: false };
    const OPEN: Output = Output::Open { forward: true };

    /// A three-finger horizontal recognizer that has seen an empty pad.
    fn ready() -> Recognizer {
        let mut recognizer = Recognizer::new(3, false);
        recognizer.feed(0, (0.0, 0.0));
        recognizer
    }

    /// Feeds (count, x) events and returns what came out.
    fn run(recognizer: &mut Recognizer, events: &[(usize, f64)]) -> Vec<Output> {
        events
            .iter()
            .filter_map(|&(count, x)| recognizer.feed(count, (x, 0.5)))
            .collect()
    }

    #[test]
    fn short_swipe_opens_once_and_commits() {
        let events = [
            (1, 0.5),
            (2, 0.5),
            (3, 0.5),
            (3, 0.52),
            (3, 0.54),
            (3, 0.57),
            (2, 0.6),
            (0, 0.0),
        ];
        assert_eq!(run(&mut ready(), &events), [OPEN, Commit]);
        let left = [(3, 0.5), (3, 0.46), (1, 0.4)];
        let opened = Output::Open { forward: false };
        assert_eq!(run(&mut ready(), &left), [opened, Commit]);
    }

    #[test]
    fn long_swipe_steps_and_reverses() {
        let mut recognizer = ready();
        let events = [(3, 0.2), (3, 0.24), (3, 0.40), (3, 0.56), (3, 0.72)];
        assert_eq!(run(&mut recognizer, &events), [OPEN, NEXT, NEXT, NEXT]);
        let back = [(3, 0.52), (3, 0.36), (0, 0.0)];
        assert_eq!(run(&mut recognizer, &back), [PREV, PREV, Commit]);
    }

    #[test]
    fn single_flick_opens_without_stepping() {
        // The longest flick seen: 0.27 of the pad's height.
        let mut recognizer = Recognizer::new(3, true);
        recognizer.feed(0, (0.0, 0.0));
        let events = [0.80, 0.75, 0.65, 0.53].map(|y| recognizer.feed(3, (0.5, y)));
        assert_eq!(events, [None, Some(OPEN), None, None]);
        assert_eq!(recognizer.feed(0, (0.0, 0.0)), Some(Commit));
    }

    #[test]
    fn wrong_axis_does_not_open() {
        let mut recognizer = ready();
        assert_eq!(recognizer.feed(3, (0.5, 0.5)), None);
        assert_eq!(recognizer.feed(3, (0.5, 0.6)), None);
        assert_eq!(recognizer.feed(3, (0.9, 0.6)), None);
        // Vertical: down is next, and height counts for less than width.
        let mut vertical = Recognizer::new(3, true);
        vertical.feed(0, (0.0, 0.0));
        vertical.feed(3, (0.5, 0.5));
        assert_eq!(vertical.feed(3, (0.5, 0.46)), None);
        assert_eq!(vertical.feed(3, (0.5, 0.44)), Some(OPEN));
    }

    #[test]
    fn finger_flicker_neither_commits_nor_steps() {
        let mut recognizer = ready();
        // The mean jumps while a finger is off and again when it is back.
        let events = [
            (3, 0.5),
            (3, 0.55),
            (2, 0.8),
            (2, 0.9),
            (3, 0.55),
            (4, 0.2),
            (3, 0.57),
        ];
        assert_eq!(run(&mut recognizer, &events), [OPEN]);
        assert_eq!(run(&mut recognizer, &[(0, 0.0)]), [Commit]);
    }

    #[test]
    fn extra_finger_before_opening_aborts() {
        let mut recognizer = ready();
        let events = [(3, 0.5), (4, 0.5), (3, 0.5), (3, 0.6), (2, 0.6), (3, 0.7)];
        assert_eq!(run(&mut recognizer, &events), []);
        let again = [(0, 0.0), (3, 0.5), (3, 0.6)];
        assert_eq!(run(&mut recognizer, &again), [OPEN]);
    }

    #[test]
    fn nothing_after_cancel() {
        let mut recognizer = ready();
        assert_eq!(run(&mut recognizer, &[(3, 0.5), (3, 0.6)]), [OPEN]);
        recognizer.cancel();
        assert_eq!(run(&mut recognizer, &[(3, 0.8), (0, 0.0)]), []);
    }

    #[test]
    fn fingers_down_before_enabling_are_ignored() {
        let mut recognizer = Recognizer::new(3, false);
        let events = [(3, 0.2), (3, 0.5), (2, 0.5), (3, 0.9)];
        assert_eq!(run(&mut recognizer, &events), []);
        let next = [(0, 0.0), (3, 0.5), (3, 0.6)];
        assert_eq!(run(&mut recognizer, &next), [OPEN]);
    }
}
