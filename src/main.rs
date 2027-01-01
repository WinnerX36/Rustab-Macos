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
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationDelegate, NSControlStateValueOff, NSControlStateValueOn, NSEvent,
    NSImage, NSMenu, NSMenuDelegate, NSMenuItem, NSStatusBar, NSStatusItem,
    NSVariableStatusItemLength, NSWorkspace,
};
use objc2_application_services::{
    AXError, AXIsProcessTrusted, AXIsProcessTrustedWithOptions, AXUIElement,
    kAXTrustedCheckOptionPrompt,
};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFType};
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
use objc2_foundation::{NSArray, NSData, NSProcessInfo, NSSize, NSString, NSURL, NSUserDefaults};
use objc2_service_management::{SMAppService, SMAppServiceStatus};
use panel::Style;
use windows::Window;

const STYLE_KEY: &str = "style";
/// Menu item tags; other items have tag 0.
const STYLE_TAGS: [(isize, Style); 2] = [(1, Style::Thumbnails), (2, Style::Titles)];
const STATUS_TAG: isize = 3;
const LOGIN_TAG: isize = 4;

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
    // Window IDs, most recent first.
    static RECENT: Cell<Vec<u32>> = const { Cell::new(Vec::new()) };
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

        #[unsafe(method(toggleLogin:))]
        fn toggle_login(&self, _sender: Option<&AnyObject>) {
            toggle_login();
        }

        #[unsafe(method(setStyle:))]
        fn set_style(&self, sender: &NSMenuItem) {
            let tag = sender.tag();
            if let Some(&(_, style)) = STYLE_TAGS.iter().find(|(other, _)| *other == tag) {
                let value = NSString::from_str(style.name());
                // SAFETY: a string is a valid property list value.
                unsafe {
                    NSUserDefaults::standardUserDefaults()
                        .setObject_forKey(Some(&value), &NSString::from_str(STYLE_KEY));
                }
                if let Some(menu) = MENU.with(|slot| slot.get().cloned()) {
                    mark_style(&menu, style);
                }
            }
        }
    }

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for MenuTarget {}

    // SAFETY: the method matches the optional NSMenuDelegate signature.
    unsafe impl NSMenuDelegate for MenuTarget {
        #[unsafe(method(menuNeedsUpdate:))]
        fn menu_needs_update(&self, menu: &NSMenu) {
            refresh_menu(menu);
        }
    }

    // SAFETY: the method matches the optional NSApplicationDelegate signature.
    unsafe impl NSApplicationDelegate for MenuTarget {
        // Opening the running app again shows the menu, for when the icon is not drawn.
        #[unsafe(method(applicationShouldHandleReopen:hasVisibleWindows:))]
        fn should_handle_reopen(&self, _app: &NSApplication, _visible: bool) -> bool {
            if let Some(menu) = MENU.with(|slot| slot.get().cloned()) {
                menu.popUpMenuPositioningItem_atLocation_inView(None, NSEvent::mouseLocation(), None);
            }
            false
        }
    }
);

fn main() {
    init_log();
    log("startup");

    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    // Both must stay alive: the menu item does not retain its target.
    let menu_bar = menu_bar(mtm);
    // The delegate is held weakly; `menu_bar` keeps it alive past `app.run()`.
    app.setDelegate(Some(ProtocolObject::from_ref(&*menu_bar.1)));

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
    let data = NSData::with_bytes(include_bytes!("../assets/menubar.png"));
    let image = NSImage::initWithData(NSImage::alloc(), &data);
    match (item.button(mtm), image) {
        (Some(button), Some(image)) => {
            image.setSize(NSSize::new(18.0, 18.0));
            image.setTemplate(true);
            image.setAccessibilityDescription(Some(&NSString::from_str("rustab")));
            button.setImage(Some(&image));
        }
        _ => log("status item button or image missing"),
    }

    let menu = NSMenu::new(mtm);
    let add = |title: &str, action: Option<Sel>, tag: isize| {
        let entry = menu_item(mtm, title, action);
        entry.setTag(tag);
        // A nil target sends terminate: to NSApp.
        if action.is_some_and(|action| action != sel!(terminate:)) {
            // SAFETY: target implements every other action and is kept alive by the caller.
            unsafe { entry.setTarget(Some(&target)) };
        }
        menu.addItem(&entry);
    };
    let separator = || menu.addItem(&NSMenuItem::separatorItem(mtm));
    // An item without an action is disabled automatically.
    add("", None, STATUS_TAG);
    separator();
    for (tag, style) in STYLE_TAGS {
        add(style.name(), Some(sel!(setStyle:)), tag);
    }
    separator();
    add("เปิดเองตอน login", Some(sel!(toggleLogin:)), LOGIN_TAG);
    separator();
    add("Report Bug", Some(sel!(reportBug:)), 0);
    add("Quit", Some(sel!(terminate:)), 0);
    mark_style(&menu, stored_style());
    refresh_menu(&menu);
    menu.setDelegate(Some(ProtocolObject::from_ref(&*target)));
    item.setMenu(Some(&menu));
    MENU.with(|slot| _ = slot.set(menu));
    (item, target)
}

fn refresh_menu(menu: &NSMenu) {
    // SAFETY: AXIsProcessTrusted has no preconditions.
    let trusted = unsafe { AXIsProcessTrusted() };
    let status = status_text(
        trusted,
        hotkey::tap_running(),
        CGPreflightScreenCaptureAccess(),
    );
    if let Some(item) = menu.itemWithTag(STATUS_TAG) {
        item.setTitle(&NSString::from_str(&status));
    }
    if let Some(item) = menu.itemWithTag(LOGIN_TAG) {
        // SAFETY: mainAppService and status have no preconditions.
        let status = unsafe { SMAppService::mainAppService().status() };
        item.setState(if status == SMAppServiceStatus::Enabled {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        });
    }
}

fn status_text(trusted: bool, tap: bool, screen_recording: bool) -> String {
    if !trusted {
        "○ ขาดสิทธิ์ Accessibility".into()
    } else if !tap {
        "○ ⌘Tab ใช้ไม่ได้".into()
    } else if !screen_recording {
        "● ใช้งานอยู่ (⌘Tab) · ไม่มีสิทธิ์ Screen Recording".into()
    } else {
        "● ใช้งานอยู่ (⌘Tab)".into()
    }
}

fn toggle_login() {
    // SAFETY: these SMAppService calls have no preconditions; register and unregister report errors.
    let result = unsafe {
        let service = SMAppService::mainAppService();
        if service.status() == SMAppServiceStatus::RequiresApproval {
            SMAppService::openSystemSettingsLoginItems();
            return;
        }
        if service.status() == SMAppServiceStatus::Enabled {
            service.unregisterAndReturnError()
        } else {
            service.registerAndReturnError()
        }
    };
    if let Err(error) = result {
        log(format!("login item error code={}", error.code()));
    }
    // SAFETY: as above.
    let status = unsafe { SMAppService::mainAppService().status() };
    log(format!("login item status={}", status.0));
}

fn stored_style() -> Style {
    let value = NSUserDefaults::standardUserDefaults().stringForKey(&NSString::from_str(STYLE_KEY));
    Style::from_name(value.map(|value| value.to_string()).as_deref())
}

fn mark_style(menu: &NSMenu, current: Style) {
    for (tag, style) in STYLE_TAGS {
        if let Some(item) = menu.itemWithTag(tag) {
            item.setState(if style == current {
                NSControlStateValueOn
            } else {
                NSControlStateValueOff
            });
        }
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
         - Screen Recording allowed: {}\n\
         - style: {}\n\n\
         ## Last log lines\n\n```\n{}\n```\n",
        env!("CARGO_PKG_VERSION"),
        NSProcessInfo::processInfo().operatingSystemVersionString(),
        // SAFETY: AXIsProcessTrusted has no preconditions.
        unsafe { AXIsProcessTrusted() },
        hotkey::tap_running(),
        CGPreflightScreenCaptureAccess(),
        stored_style().name(),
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
            {
                remember(window.id);
                if let Err((step, code)) = windows::focus(window) {
                    log(format!("focus error step={step} code={code}"));
                }
            }
        }
        Command::Cancel => {
            close();
        }
    });
}

fn remember(id: u32) {
    let mut recent = RECENT.take();
    windows::remember(&mut recent, id);
    RECENT.set(recent);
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

    let mut list = windows::list();
    log(format!(
        "list count={} other_space={} elapsed_ms={:.2}",
        list.len(),
        list.iter().filter(|window| window.other_space).count(),
        started.elapsed().as_secs_f64() * 1000.0
    ));
    let front = NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .map(|app| app.processIdentifier());
    let first_is_frontmost = list.first().is_some_and(|window| {
        !window.minimized && !window.other_space && Some(window.pid) == front
    });
    if first_is_frontmost {
        remember(list[0].id);
    }
    // Other-Space windows are one contiguous run.
    if let Some(start) = list.iter().position(|window| window.other_space) {
        let len = list[start..].iter().take_while(|w| w.other_space).count();
        let recent = RECENT.take();
        windows::sort_recent(&mut list[start..start + len], &recent, |window| window.id);
        RECENT.set(recent);
    }
    let selected = windows::initial_selection(list.len(), forward, first_is_frontmost);
    if !list.is_empty() {
        let requests = panel::show(&list, selected, stored_style());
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
