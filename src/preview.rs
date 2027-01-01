//! The selected window's picture, large, where the window is. Main thread, except the generation.

use std::cell::{Cell, OnceCell};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::rc::{Retained, autoreleasepool};
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSImage, NSImageScaling, NSImageView, NSPanel,
    NSPopUpMenuWindowLevel, NSScreen, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSRect, NSSize};

use crate::capture;
use crate::panel::rect;
use crate::windows::Info;

/// So that holding Tab does not queue captures.
const DEBOUNCE: Duration = Duration::from_millis(60);
const FADE: f64 = 0.1;

/// Changes with the target; results and fades of an older one stop.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// A window and where its picture goes, in AppKit coordinates.
#[derive(Clone, Copy, PartialEq)]
struct Target {
    id: u32,
    frame: (f64, f64, f64, f64),
    fade: bool,
    /// So that hiding or unhiding the app takes the picture again.
    hidden: bool,
}

thread_local! {
    static TARGET: Cell<Option<Target>> = const { Cell::new(None) };
    /// Created on first use, then reused.
    static PANEL: OnceCell<(Retained<NSPanel>, Retained<NSImageView>)> = const { OnceCell::new() };
}

/// (x, y, width, height) with AppKit's bottom-left origin, from a CoreGraphics center and size
/// (top-left origin of the primary screen).
fn flip(center: (f64, f64), size: (f64, f64), primary_height: f64) -> (f64, f64, f64, f64) {
    let x = center.0 - size.0 / 2.0;
    let y = primary_height - (center.1 + size.1 / 2.0);
    (x, y, size.0, size.1)
}

fn current(generation: u64) -> bool {
    GENERATION.load(Ordering::SeqCst) == generation
}

/// None for an entry with no window on screen to stand for.
fn target(window: &Info, fade: bool) -> Option<Target> {
    let center = window.center?;
    if window.id == 0 || window.minimized || window.size.0 < 1.0 || window.size.1 < 1.0 {
        return None;
    }
    let mtm = MainThreadMarker::new().expect("main thread");
    let primary = NSScreen::screens(mtm).firstObject()?.frame();
    Some(Target {
        id: window.id,
        frame: flip(center, window.size, primary.size.height),
        fade,
        hidden: window.hidden,
    })
}

/// Shows `window` after a moment; None hides and frees the picture. The old one goes at once.
pub(crate) fn follow(window: Option<&Info>, fade: bool) {
    let target = window.and_then(|window| target(window, fade));
    if TARGET.replace(target) == target {
        return;
    }
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    PANEL.with(|slot| {
        if let Some((panel, view)) = slot.get() {
            panel.orderOut(None);
            view.setImage(None);
        }
    });
    let Some(target) = target else {
        return;
    };
    let start = move || {
        if current(generation) {
            autoreleasepool(|_| take(target, generation));
        }
    };
    if let Ok(when) = DispatchTime::try_from(DEBOUNCE) {
        let _ = DispatchQueue::main().after(when, start);
    }
}

fn take(mut target: Target, generation: u64) {
    if let Some(image) = capture::cached(target.id) {
        show(target, &image, generation);
        // The fresh one replaces it without fading again.
        target.fade = false;
    }
    let mtm = MainThreadMarker::new().expect("main thread");
    let (x, y, w, h) = target.frame;
    let (cx, cy) = (x + w / 2.0, y + h / 2.0);
    // The backing scale of the screen the window is on.
    let scale = NSScreen::screens(mtm)
        .iter()
        .find(|screen| {
            let f = screen.frame();
            (f.origin.x..f.origin.x + f.size.width).contains(&cx)
                && (f.origin.y..f.origin.y + f.size.height).contains(&cy)
        })
        .map_or(1.0, |screen| screen.backingScaleFactor());
    let pixels = |points: f64| (points * scale).round().max(1.0) as usize;
    capture::one(
        vec![(target.id, pixels(w), pixels(h))],
        move || current(generation),
        move |_, image| {
            let Some(image) = image else {
                return;
            };
            DispatchQueue::main().exec_async(move || {
                if current(generation) {
                    autoreleasepool(|_| show(target, &image.get(), generation));
                }
            });
        },
    );
}

fn create(mtm: MainThreadMarker) -> (Retained<NSPanel>, Retained<NSImageView>) {
    let frame = rect(0.0, 0.0, 1.0, 1.0);
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        frame,
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    // SAFETY: the panel lifetime is managed by the retained reference.
    unsafe { panel.setReleasedWhenClosed(false) };
    // Above normal windows, just under the switcher.
    panel.setLevel(NSPopUpMenuWindowLevel - 1);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setOpaque(false);
    panel.setHidesOnDeactivate(false);
    panel.setIgnoresMouseEvents(true);
    let view = NSImageView::initWithFrame(NSImageView::alloc(mtm), frame);
    view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
    panel.setContentView(Some(&view));
    (panel, view)
}

fn show(target: Target, image: &CGImage, generation: u64) {
    let mtm = MainThreadMarker::new().expect("main thread");
    let (x, y, w, h) = target.frame;
    let frame: NSRect = rect(x, y, w, h);
    PANEL.with(|slot| {
        let (panel, view) = slot.get_or_init(|| create(mtm));
        let image = NSImage::initWithCGImage_size(NSImage::alloc(), image, NSSize::new(w, h));
        panel.setFrame_display(frame, false);
        view.setImage(Some(&image));
        // Visible means a cached picture is up, maybe mid-fade: its alpha stays.
        if target.fade || !panel.isVisible() {
            panel.setAlphaValue(if target.fade { 0.0 } else { 1.0 });
        }
        panel.orderFrontRegardless();
    });
    if target.fade {
        fade_step(generation, Instant::now());
    }
}

/// As the switcher's fade out, in reverse.
fn fade_step(generation: u64, started: Instant) {
    if !current(generation) {
        return;
    }
    let mut done = (started.elapsed().as_secs_f64() / FADE).min(1.0);
    if done < 1.0 {
        let step = move || autoreleasepool(|_| fade_step(generation, started));
        let next = DispatchTime::try_from(Duration::from_millis(16));
        if !next.is_ok_and(|next| DispatchQueue::main().after(next, step).is_ok()) {
            done = 1.0;
        }
    }
    PANEL.with(|slot| {
        if let Some((panel, _)) = slot.get() {
            panel.setAlphaValue(done);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coordinates_flip_about_the_primary_screen() {
        // A 400 x 300 window at (100, 50) from the top-left of a 900 high screen.
        assert_eq!(
            flip((300.0, 200.0), (400.0, 300.0), 900.0),
            (100.0, 550.0, 400.0, 300.0)
        );
        // On screens left of and above the primary one.
        assert_eq!(
            flip((-500.0, -200.0), (200.0, 100.0), 900.0),
            (-600.0, 1050.0, 200.0, 100.0)
        );
        // Below it.
        assert_eq!(flip((50.0, 1000.0), (100.0, 100.0), 900.0).1, -150.0);
    }
}
