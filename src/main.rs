mod capture;
mod hotkey;
mod panel;
mod windows;

use std::cell::{Cell, OnceCell};
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dispatch2::DispatchQueue;
use hotkey::Command;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, NSObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSMenu, NSMenuItem, NSStatusBar, NSStatusItem, NSVariableStatusItemLength,
    NSWorkspace,
};
use objc2_application_services::{
    AXError, AXIsProcessTrusted, AXIsProcessTrustedWithOptions, AXUIElement,
    kAXTrustedCheckOptionPrompt,
};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFType};
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_foundation::{NSArray, NSProcessInfo, NSString, NSURL};
use windows::Window;

static LOG: OnceLock<Mutex<File>> = OnceLock::new();

#[derive(Default)]
struct Switcher {
    windows: Vec<Window>,
    selected: Option<usize>,
}

thread_local! {
    // `Some` while open. Moved out while in use, so nothing is borrowed across AppKit or AX calls.
    static SWITCHER: Cell<Option<Switcher>> = const { Cell::new(None) };
    static MENU: OnceCell<Retained<NSMenu>> = const { OnceCell::new() };
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and MenuTarget has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(reportBug:))]
        fn report_bug(&self, _sender: Option<&AnyObject>) {
            report_bug();
        }
    }
);

fn main() {
    init_log();
    log("startup");

    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    // Both must stay alive: the menu item does not retain its target.
    let _menu_bar = menu_bar(mtm);

    // SAFETY: the system-wide element sets the timeout for all AX messaging.
    let error = unsafe { AXUIElement::new_system_wide().set_messaging_timeout(0.15) };
    if error != AXError::Success {
        log(format!("AX timeout error code={}", error.0));
    }

    let trusted = prompt_trust();
    log(format!(
        "trust state: {}",
        if trusted { "trusted" } else { "untrusted" }
    ));
    if trusted {
        start_trusted();
    } else {
        std::thread::spawn(|| {
            loop {
                std::thread::sleep(Duration::from_secs(1));
                // SAFETY: AXIsProcessTrusted has no preconditions.
                if unsafe { AXIsProcessTrusted() } {
                    log("trust state: trusted");
                    start_trusted();
                    break;
                }
            }
        });
    }

    app.run();
}

fn start_trusted() {
    hotkey::start();
    DispatchQueue::main().exec_async(|| {
        autoreleasepool(|_| {
            windows::list();
            panel::warm_up();
        });
    });
    if !CGPreflightScreenCaptureAccess() {
        CGRequestScreenCaptureAccess();
    }
}

fn menu_item(mtm: MainThreadMarker, title: &str, action: Option<Sel>) -> Retained<NSMenuItem> {
    // SAFETY: the selectors used here take one object argument.
    unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            action,
            &NSString::from_str(""),
        )
    }
}

fn menu_bar(mtm: MainThreadMarker) -> (Retained<NSStatusItem>, Retained<MenuTarget>) {
    let this = MenuTarget::alloc(mtm).set_ivars(());
    // SAFETY: NSObject's init is valid for this subclass.
    let target: Retained<MenuTarget> = unsafe { msg_send![super(this), init] };

    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
    if let Some(button) = item.button(mtm)
        && let Some(image) =
            objc2_app_kit::NSImage::imageWithSystemSymbolName_accessibilityDescription(
                &NSString::from_str("rectangle.stack"),
                Some(&NSString::from_str("rustab")),
            )
    {
        image.setTemplate(true);
        button.setImage(Some(&image));
    }

    let menu = NSMenu::new(mtm);
    let report = menu_item(mtm, "Report Bug", Some(sel!(reportBug:)));
    // SAFETY: target implements reportBug: and is kept alive by the caller.
    unsafe { report.setTarget(Some(&target)) };
    menu.addItem(&report);
    // A nil target sends terminate: to NSApp.
    menu.addItem(&menu_item(mtm, "Quit", Some(sel!(terminate:))));
    item.setMenu(Some(&menu));
    MENU.with(|slot| _ = slot.set(menu));
    (item, target)
}

pub(crate) fn hotkey_unavailable() {
    let mtm = MainThreadMarker::new().expect("main thread");
    if let Some(menu) = MENU.with(|slot| slot.get().cloned()) {
        // An item without an action is disabled automatically.
        menu.insertItem_atIndex(&menu_item(mtm, "Hotkey unavailable", None), 0);
    }
}

fn log_directory() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Library/Logs/rustab"))
}

fn init_log() {
    let Some(directory) = log_directory() else {
        return;
    };
    if fs::create_dir_all(&directory).is_err() {
        return;
    }
    if let Ok(file) = File::create(directory.join("rustab.log")) {
        let _ = LOG.set(Mutex::new(file));
    }
}

pub(crate) fn log(message: impl AsRef<str>) {
    if let Some(log) = LOG.get()
        && let Ok(mut file) = log.lock()
    {
        let _ = writeln!(file, "{}", message.as_ref());
    }
}

fn report_bug() {
    let Some(directory) = log_directory() else {
        return;
    };
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let log_text = fs::read_to_string(directory.join("rustab.log")).unwrap_or_default();
    let lines: Vec<&str> = log_text.lines().collect();
    let report = format!(
        "# rustab bug report\n\n\
         - version: {}\n\
         - macOS: {}\n\
         - Accessibility trusted: {}\n\
         - event tap running: {}\n\
         - Screen Recording allowed: {}\n\n\
         ## Last log lines\n\n```\n{}\n```\n",
        env!("CARGO_PKG_VERSION"),
        NSProcessInfo::processInfo().operatingSystemVersionString(),
        // SAFETY: AXIsProcessTrusted has no preconditions.
        unsafe { AXIsProcessTrusted() },
        hotkey::tap_running(),
        CGPreflightScreenCaptureAccess(),
        lines[lines.len().saturating_sub(50)..].join("\n"),
    );
    let path = directory.join(format!("report-{seconds}.md"));
    if fs::write(&path, report).is_err() {
        log("report write failed");
        return;
    }
    if let Some(path) = path.to_str() {
        let url = NSURL::fileURLWithPath(&NSString::from_str(path));
        NSWorkspace::sharedWorkspace()
            .activateFileViewerSelectingURLs(&NSArray::from_retained_slice(&[url]));
    }
}

fn prompt_trust() -> bool {
    // SAFETY: kAXTrustedCheckOptionPrompt is an immutable CFString static.
    let prompt_key = unsafe { kAXTrustedCheckOptionPrompt };
    let keys: [&CFType; 1] = [prompt_key];
    let values: [&CFType; 1] = [CFBoolean::new(true)];
    let options = CFDictionary::<CFType, CFType>::from_slices(&keys, &values);
    // SAFETY: options is a valid CFDictionary with the documented prompt key.
    unsafe { AXIsProcessTrustedWithOptions(Some(options.as_opaque())) }
}

pub(crate) fn dispatch(command: Command) {
    // Release AppKit objects now; an idle agent app may not drain its pool for a long time.
    autoreleasepool(|_| match command {
        Command::Next => step(true),
        Command::Prev => step(false),
        Command::Commit => {
            if let Some(switcher) = close()
                && let Some(window) = switcher
                    .selected
                    .and_then(|selected| switcher.windows.get(selected))
                && let Err((step, error)) = windows::focus(window)
            {
                log(format!("focus error step={step} code={}", error.0));
            }
        }
        Command::Cancel => {
            close();
        }
    });
}

fn close() -> Option<Switcher> {
    let switcher = SWITCHER.take();
    capture::cancel();
    panel::hide();
    switcher
}

fn step(forward: bool) {
    let started = Instant::now();
    if let Some(mut switcher) = SWITCHER.take() {
        let len = switcher.windows.len();
        switcher.selected = switcher.selected.and_then(|selected| {
            if forward {
                windows::next(len, selected)
            } else {
                windows::prev(len, selected)
            }
        });
        let selected = switcher.selected;
        SWITCHER.set(Some(switcher));
        panel::update(selected);
        return;
    }

    let list = windows::list();
    log(format!(
        "list count={} elapsed_ms={:.2}",
        list.len(),
        started.elapsed().as_secs_f64() * 1000.0
    ));
    let front = NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|app| app.processIdentifier());
    let first_is_frontmost = list
        .first()
        .is_some_and(|window| !window.minimized && Some(window.pid) == front);
    let selected = windows::initial_selection(list.len(), forward, first_is_frontmost);
    if !list.is_empty() {
        let requests = panel::show(&list, selected);
        log(format!(
            "panel shown elapsed_ms={:.2}",
            started.elapsed().as_secs_f64() * 1000.0
        ));
        capture::start(requests, started);
    }
    SWITCHER.set(Some(Switcher {
        windows: list,
        selected,
    }));
}
