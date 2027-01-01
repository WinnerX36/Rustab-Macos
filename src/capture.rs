use std::cell::Cell;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use objc2::AllocAnyThread;
use objc2::rc::autoreleasepool;
use objc2_core_foundation::{CFBoolean, CFNumber, CFRetained, CFString, CFType};
use objc2_core_graphics::{
    CGDisplayIsAsleep, CGImage, CGMainDisplayID, CGPreflightScreenCaptureAccess,
    CGSessionCopyCurrentDictionary,
};
use objc2_foundation::NSError;
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration, SCWindow,
};

use crate::listing::{self, Apps, Screens, Spaces};
use crate::panel::{self, Request, Style};
use crate::settings::{self, Options};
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
                    let image = image.get();
                    panel::set_thumbnail(id, &image);
                    if ON.get() {
                        keep(id, image);
                    }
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

/// Between background passes.
const REFRESH: Duration = Duration::from_secs(10);
/// The largest picture kept, in pixels: a large tile on a Retina screen.
const KEPT: (f64, f64) = (800.0, 446.0);
const MOST_KEPT: usize = 30;

thread_local! {
    /// Window ID to its last picture, for background capture. Main thread.
    static CACHE: Cell<Vec<(u32, CFRetained<CGImage>)>> = const { Cell::new(Vec::new()) };
    /// Changes when background capture is set up again; an older timer stops.
    static CHAIN: Cell<u64> = const { Cell::new(0) };
    /// The stored option, as `configure` last read it.
    static ON: Cell<bool> = const { Cell::new(false) };
}

pub(crate) fn cached(id: u32) -> Option<CFRetained<CGImage>> {
    let cache = CACHE.take();
    let found = cache.iter().find(|(other, _)| *other == id);
    let found = found.map(|(_, image)| image.clone());
    CACHE.set(cache);
    found.filter(|_| CGPreflightScreenCaptureAccess())
}

fn keep(id: u32, image: CFRetained<CGImage>) {
    // `windows::picture`, the fallback, ignores the size asked for.
    if CGImage::width(Some(&image)) as f64 > KEPT.0 || CGImage::height(Some(&image)) as f64 > KEPT.1
    {
        return;
    }
    let mut cache = CACHE.take();
    cache.retain(|(other, _)| *other != id);
    cache.push((id, image));
    // The oldest go first.
    let extra = cache.len().saturating_sub(MOST_KEPT);
    cache.drain(..extra);
    CACHE.set(cache);
}

/// Starts or stops background capture as stored. Off means no timer and no pictures.
pub(crate) fn configure() {
    CHAIN.set(CHAIN.get() + 1);
    ON.set(Options::load().background_capture);
    if ON.get() {
        later(CHAIN.get());
    } else {
        CACHE.take();
    }
}

fn later(chain: u64) {
    if let Ok(when) = DispatchTime::try_from(REFRESH) {
        let _ = DispatchQueue::main().after(when, move || autoreleasepool(|_| tick(chain)));
    }
}

fn tick(chain: u64) {
    if CHAIN.get() != chain {
        return;
    }
    later(chain);
    if crate::switcher_open() || away() {
        return;
    }
    let options = Options::load();
    let used = options.style == Style::Thumbnails || options.preview;
    if !used || !CGPreflightScreenCaptureAccess() {
        CACHE.take();
        return;
    }
    let mut rules = settings::rules();
    // Any shortcut set may show more than the general filters.
    (rules.apps, rules.spaces, rules.screens) = (Apps::All, Spaces::All, Screens::All);
    let generation = GENERATION.load(Ordering::SeqCst);
    // Listing waits for other apps to answer.
    std::thread::spawn(move || {
        autoreleasepool(|_| {
            let list = windows::list(rules.needs());
            let infos: Vec<&windows::Info> = list.iter().map(|window| &window.info).collect();
            let (shown, _) = listing::arrange(&infos, &rules, None, false, &[], true);
            let ids: Vec<u32> = shown.iter().map(|&at| list[at].id).collect();
            let requests: Vec<Request> = shown
                .iter()
                .map(|&at| &list[at])
                .filter(|window| !window.minimized && window.id != 0)
                .filter_map(|window| Some((window.id, fit(window.size)?)))
                .map(|(id, (width, height))| (id, width, height))
                .take(MOST_KEPT)
                .collect();
            DispatchQueue::main().exec_async(move || {
                autoreleasepool(|_| {
                    if CHAIN.get() != chain || GENERATION.load(Ordering::SeqCst) != generation {
                        return;
                    }
                    // Closed windows lose their pictures.
                    let mut cache = CACHE.take();
                    cache.retain(|(id, _)| ids.contains(id));
                    CACHE.set(cache);
                    one(
                        requests,
                        move || GENERATION.load(Ordering::SeqCst) == generation,
                        move |id, image| {
                            let Some(image) = image else {
                                return;
                            };
                            DispatchQueue::main().exec_async(move || {
                                // Not over a newer picture from a switcher opened since.
                                if CHAIN.get() == chain
                                    && GENERATION.load(Ordering::SeqCst) == generation
                                {
                                    keep(id, image.get());
                                }
                            });
                        },
                    );
                });
            });
        });
    });
}

/// Whether nobody can be looking: screen locked, session switched out or main display asleep.
fn away() -> bool {
    let Some(session) = CGSessionCopyCurrentDictionary() else {
        return true;
    };
    // SAFETY: the session dictionary has string keys and Core Foundation values.
    let session = unsafe { session.cast_unchecked::<CFString, CFType>() };
    let flag = |key| {
        let value = session.get(&CFString::from_static_str(key))?;
        match value.downcast::<CFBoolean>() {
            Ok(on) => Some(on.value()),
            Err(value) => Some(value.downcast::<CFNumber>().ok()?.as_i64()? != 0),
        }
    };
    flag("CGSSessionScreenIsLocked") == Some(true)
        || flag("kCGSSessionOnConsoleKey") == Some(false)
        || CGDisplayIsAsleep(CGMainDisplayID())
}

/// Pixel size within `KEPT` with the window's shape.
fn fit((width, height): (f64, f64)) -> Option<(usize, usize)> {
    if width < 1.0 || height < 1.0 {
        return None;
    }
    let scale = (KEPT.0 / width).min(KEPT.1 / height).min(2.0);
    let pixels = |points: f64| (points * scale).floor().max(1.0) as usize;
    Some((pixels(width), pixels(height)))
}

/// Windows for the preview or the background pass, apart from the thumbnails' generation. `done` may run on any
/// thread, and is not called for a window that is not there.
pub(crate) fn one(
    requests: Vec<Request>,
    current: impl Fn() -> bool + 'static,
    done: impl Fn(u32, Option<Image>) + Clone + 'static,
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
                for &(id, width, height) in &requests {
                    if !current() {
                        return;
                    }
                    // SAFETY: windowID is a plain property of a valid SCWindow.
                    let window = windows
                        .iter()
                        .find(|window| unsafe { window.windowID() } == id);
                    if let Some(window) = window {
                        let done = done.clone();
                        shoot(&window, id, width, height, move |image| done(id, image));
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
