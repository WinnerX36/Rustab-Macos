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

#[derive(Clone, Copy)]
pub(crate) enum Command {
    Next,
    Prev,
    Commit,
    Cancel,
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
            crate::log("event tap creation: failed");
            return;
        };
        crate::log("event tap creation: ok");
        TAP.store(CFRetained::as_ptr(&tap).as_ptr(), Ordering::SeqCst);

        let Some(source) = CFMachPort::new_run_loop_source(None, Some(&tap), 0) else {
            crate::log("event tap source creation: failed");
            TAP.store(ptr::null_mut(), Ordering::SeqCst);
            return;
        };
        CGEvent::tap_enable(&tap, true);
        let Some(run_loop) = CFRunLoop::current() else {
            crate::log("run loop unavailable");
            TAP.store(ptr::null_mut(), Ordering::SeqCst);
            return;
        };
        // SAFETY: kCFRunLoopDefaultMode is a valid constant run loop mode.
        let mode = unsafe { kCFRunLoopDefaultMode };
        run_loop.add_source(Some(&source), mode);
        CFRunLoop::run();
        TAP.store(ptr::null_mut(), Ordering::SeqCst);
    });
}

fn post(command: Command) {
    DispatchQueue::main().exec_async(move || crate::dispatch(command));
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

    match event_type {
        CGEventType::KeyDown => {
            let keycode = CGEvent::integer_value_field(
                Some(event_ref),
                CGEventField::KeyboardEventKeycode,
            );
            let flags = CGEvent::flags(Some(event_ref));
            if keycode == KEY_TAB
                && flags.contains(CGEventFlags::MaskAlternate)
                && !flags.contains(CGEventFlags::MaskCommand)
                && !flags.contains(CGEventFlags::MaskControl)
            {
                ACTIVE.store(true, Ordering::SeqCst);
                SWALLOWED_TAB.store(true, Ordering::SeqCst);
                if flags.contains(CGEventFlags::MaskShift) {
                    post(Command::Prev);
                } else {
                    post(Command::Next);
                }
                return ptr::null_mut();
            }
            if ACTIVE.load(Ordering::SeqCst) && keycode == KEY_ESCAPE {
                ACTIVE.store(false, Ordering::SeqCst);
                SWALLOWED_ESCAPE.store(true, Ordering::SeqCst);
                post(Command::Cancel);
                return ptr::null_mut();
            }
        }
        CGEventType::KeyUp => {
            let keycode = CGEvent::integer_value_field(
                Some(event_ref),
                CGEventField::KeyboardEventKeycode,
            );
            if keycode == KEY_TAB && SWALLOWED_TAB.swap(false, Ordering::SeqCst) {
                return ptr::null_mut();
            }
            if keycode == KEY_ESCAPE && SWALLOWED_ESCAPE.swap(false, Ordering::SeqCst) {
                return ptr::null_mut();
            }
        }
        CGEventType::FlagsChanged
            if ACTIVE.load(Ordering::SeqCst)
                && !CGEvent::flags(Some(event_ref)).contains(CGEventFlags::MaskAlternate) =>
        {
            ACTIVE.store(false, Ordering::SeqCst);
            post(Command::Commit);
        }
        _ => {}
    }
    event.as_ptr()
}
