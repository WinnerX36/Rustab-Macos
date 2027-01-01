use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Instant;

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::AllocAnyThread;
use objc2::rc::autoreleasepool;
use objc2_core_foundation::CFRetained;
use objc2_core_graphics::{CGImage, CGPreflightScreenCaptureAccess};
use objc2_foundation::NSError;
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration, SCWindow,
};

use crate::panel::{self, Request};
use crate::windows;

/// Changes on every open and close; results from an older one are dropped.
static GENERATION: AtomicU64 = AtomicU64::new(0);

pub(crate) struct Image(CFRetained<CGImage>);

// SAFETY: CGImage is immutable and Core Foundation retain/release is thread safe.
unsafe impl Send for Image {}

impl Image {
    pub(crate) fn get(self) -> CFRetained<CGImage> {
        self.0
    }
}

struct Batch {
    generation: u64,
    started: Instant,
    pending: AtomicUsize,
    done: AtomicUsize,
}

impl Batch {
    fn current(&self) -> bool {
        self.generation == GENERATION.load(Ordering::SeqCst)
    }

    /// Hands one result, successful or not, to the main queue.
    fn finish(self: &Arc<Self>, id: u32, image: Option<Image>) {
        let batch = self.clone();
        DispatchQueue::main().exec_async(move || {
            autoreleasepool(|_| {
                if !batch.current() {
                    return;
                }
                if let Some(image) = image {
                    panel::set_thumbnail(id, &image.get());
                    batch.done.fetch_add(1, Ordering::SeqCst);
                }
                if batch.pending.fetch_sub(1, Ordering::SeqCst) == 1 {
                    crate::log(format!(
                        "thumbnails done count={} elapsed_ms={:.2}",
                        batch.done.load(Ordering::SeqCst),
                        batch.started.elapsed().as_secs_f64() * 1000.0
                    ));
                }
            });
        });
    }
}

pub(crate) fn cancel() {
    GENERATION.fetch_add(1, Ordering::SeqCst);
}

pub(crate) fn start(requests: Vec<Request>, started: Instant) {
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    if requests.is_empty() || !CGPreflightScreenCaptureAccess() {
        return;
    }
    let batch = Arc::new(Batch {
        generation,
        started,
        pending: AtomicUsize::new(requests.len()),
        done: AtomicUsize::new(0),
    });
    let handler = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            autoreleasepool(|_| {
                if !batch.current() {
                    return;
                }
                // SAFETY: both pointers are nil or valid for the duration of the handler.
                let (content, error) = unsafe { (content.as_ref(), error.as_ref()) };
                let Some(content) = content else {
                    let code = error.map_or(0, |error| error.code());
                    crate::log(format!("shareable content error code={code}"));
                    for &(id, ..) in &requests {
                        batch.finish(id, None);
                    }
                    return;
                };
                // SAFETY: content is a valid SCShareableContent.
                let windows = unsafe { content.windows() };
                for &(id, width, height) in &requests {
                    // SAFETY: windowID is a plain property of a valid SCWindow.
                    let window = windows
                        .iter()
                        .find(|window| unsafe { window.windowID() } == id);
                    match window {
                        Some(window) => {
                            let batch = batch.clone();
                            shoot(&window, id, width, height, move |image| {
                                batch.finish(id, image);
                            });
                        }
                        None => batch.finish(id, None),
                    }
                }
            });
        },
    );
    // SAFETY: the block matches the completion signature and is copied by the framework.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, false, &handler,
        );
    }
}

/// One window for the preview, apart from the thumbnails' generation. `done` may run on any
/// thread, and is not called for a window that is not there.
pub(crate) fn one(
    (id, width, height): Request,
    current: impl Fn() -> bool + 'static,
    done: impl Fn(Option<Image>) + Clone + 'static,
) {
    let handler = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            autoreleasepool(|_| {
                if !current() {
                    return;
                }
                // SAFETY: both pointers are nil or valid for the duration of the handler.
                let (content, error) = unsafe { (content.as_ref(), error.as_ref()) };
                let Some(content) = content else {
                    let code = error.map_or(0, |error| error.code());
                    crate::log(format!("shareable content error code={code}"));
                    return;
                };
                // SAFETY: content is a valid SCShareableContent.
                let windows = unsafe { content.windows() };
                // SAFETY: windowID is a plain property of a valid SCWindow.
                let window = windows
                    .iter()
                    .find(|window| unsafe { window.windowID() } == id);
                if let Some(window) = window {
                    shoot(&window, id, width, height, done.clone());
                }
            });
        },
    );
    // SAFETY: the block matches the completion signature and is copied by the framework.
    unsafe {
        SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(
            true, false, &handler,
        );
    }
}

/// Captures a window at a pixel size; `done` gets None when neither way worked.
fn shoot(
    window: &SCWindow,
    id: u32,
    width: usize,
    height: usize,
    done: impl Fn(Option<Image>) + 'static,
) {
    // SAFETY: the filter and configuration are fresh objects with valid arguments.
    let (filter, config) = unsafe {
        let filter =
            SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), window);
        let config = SCStreamConfiguration::new();
        config.setWidth(width);
        config.setHeight(height);
        config.setScalesToFit(true);
        config.setShowsCursor(false);
        config.setIgnoreShadowsSingleWindow(true);
        (filter, config)
    };
    let handler = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
        let image = NonNull::new(image).map(|image| {
            // SAFETY: the handler's image is valid here; retaining keeps it past the return.
            Image(unsafe { CFRetained::retain(image) })
        });
        // ScreenCaptureKit fails for a full-screen window whose Space is not showing.
        let image = image.or_else(|| windows::picture(id).map(Image));
        if image.is_none() {
            // SAFETY: error is nil or valid for the duration of the handler.
            let code = unsafe { error.as_ref() }.map_or(0, |error| error.code());
            crate::log(format!("capture error code={code}"));
        }
        done(image);
    });
    // SAFETY: filter and config are valid and the block is copied by the framework.
    unsafe {
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            &filter,
            &config,
            Some(&handler),
        );
    }
}
