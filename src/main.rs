mod capture;
mod demo;
mod gesture;
mod hotkey;
mod keys;
mod listing;
mod panel;
mod preview;
mod settings;
mod windows;

use std::cell::{Cell, OnceCell};
use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use block2::RcBlock;
use dispatch2::{DispatchQueue, DispatchTime};
use hotkey::Command as HotkeyCommand;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject, Sel};
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationPolicy, NSApplicationDelegate, NSBeep, NSButton,
    NSControlStateValueOff, NSControlStateValueOn, NSControlTextEditingDelegate, NSEvent,
    NSEventMask, NSImage, NSMenu, NSMenuDelegate, NSMenuItem, NSOpenSavePanelDelegate,
    NSPopUpButton, NSRunningApplication, NSScreen, NSStatusBar, NSStatusItem, NSTabView,
    NSTabViewDelegate, NSTabViewItem, NSTextDelegate, NSTextView, NSTextViewDelegate,
    NSVariableStatusItemLength, NSView, NSWindow, NSWindowDelegate, NSWorkspace,
    NSWorkspaceActiveSpaceDidChangeNotification, NSWorkspaceApplicationKey,
    NSWorkspaceDidActivateApplicationNotification, NSWorkspaceDidTerminateApplicationNotification,
    NSWorkspaceScreensDidSleepNotification, NSWorkspaceSessionDidResignActiveNotification,
    NSWorkspaceWillSleepNotification,
};
use objc2_application_services::{
    AXError, AXIsProcessTrusted, AXIsProcessTrustedWithOptions, AXUIElement,
    kAXTrustedCheckOptionPrompt,
};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFType, CGPoint};
use objc2_core_graphics::{
    CGAssociateMouseAndMouseCursorPosition, CGError, CGEvent, CGPreflightScreenCaptureAccess,
    CGRequestScreenCaptureAccess, CGWarpMouseCursorPosition,
};
use objc2_foundation::{
    NSArray, NSData, NSDistributedNotificationCenter, NSNotification,
    NSNotificationSuspensionBehavior, NSPoint, NSProcessInfo, NSSize, NSString, NSURL, ns_string,
};
use objc2_service_management::{SMAppService, SMAppServiceStatus};
use panel::Style;
use settings::Options;
use windows::Window;

/// Menu item tags; other items have tag 0. Style items are STYLE_TAG + index in `Style::ALL`.
const STATUS_TAG: isize = 1;
const LOGIN_TAG: isize = 2;
const SETTINGS_TAG: isize = 3;
const STYLE_TAG: isize = 10;

/// The language in use, read by `settings::load_language`.
static ENGLISH: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_thai(thai: bool) {
    ENGLISH.store(!thai, Ordering::Relaxed);
}

/// Every user-visible text goes through here.
pub(crate) fn tr(thai: &'static str, english: &'static str) -> &'static str {
    if ENGLISH.load(Ordering::Relaxed) {
        english
    } else {
        thai
    }
}

static LOG: OnceLock<Mutex<File>> = OnceLock::new();

#[derive(Default)]
struct Switcher {
    windows: Vec<Window>,
    selected: Option<usize>,
    /// The tap's session number.
    session: u32,
    /// Pointer position at open; hovering counts only once it has moved from there.
    opened_at: NSPoint,
    moved: bool,
    hover: bool,
    click: bool,
    /// (window ID, pid) under the last mouse-down, and the button if it was on one.
    pressed: Option<((u32, i32), Option<panel::Button>)>,
    /// The selected entry was just minimized, hidden or told to quit: releasing must not bring it back.
    dismissed: bool,
    /// Watch for clicks outside the panel.
    monitors: Vec<Retained<AnyObject>>,
    /// The panel is visible.
    shown: bool,
    /// Whether to fade the preview in, when there is one.
    preview: Option<bool>,
    searching: bool,
    /// Entries the search has filtered out of `windows`.
    rest: Vec<Window>,
}

thread_local! {
    // `Some` while open. Moved out while in use, so nothing is borrowed across AppKit or AX calls.
    static SWITCHER: Cell<Option<Switcher>> = const { Cell::new(None) };
    static MENU: OnceCell<Retained<NSMenu>> = const { OnceCell::new() };
    static STATUS: OnceCell<(Retained<NSStatusItem>, Retained<MenuTarget>)> =
        const { OnceCell::new() };
    // Window IDs, most recent first.
    static RECENT: Cell<Vec<u32>> = const { Cell::new(Vec::new()) };
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements and MenuTarget has no Drop.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    pub(crate) struct MenuTarget;

    impl MenuTarget {
        #[unsafe(method(reportBug:))]
        fn report_bug(&self, _sender: Option<&AnyObject>) {
            report_bug();
        }

        #[unsafe(method(toggleLogin:))]
        fn toggle_login(&self, sender: Option<&AnyObject>) {
            toggle_login();
            // The status menu also sends this; its item is no view.
            if let Some(view) = sender.and_then(|sender| sender.downcast_ref::<NSView>()) {
                settings::preview(view);
            }
            // Also the Settings checkbox, which must show what macOS did.
            settings::login_changed();
        }

        #[unsafe(method(exportSettings:))]
        fn export_settings(&self, _sender: Option<&AnyObject>) {
            settings::export();
        }

        #[unsafe(method(importSettings:))]
        fn import_settings(&self, _sender: Option<&AnyObject>) {
            settings::import();
        }

        #[unsafe(method(resetSettings:))]
        fn reset_settings(&self, _sender: Option<&AnyObject>) {
            settings::reset();
        }

        #[unsafe(method(setStyle:))]
        fn set_style(&self, sender: &NSMenuItem) {
            let index = usize::try_from(sender.tag() - STYLE_TAG).ok();
            if let Some(&style) = index.and_then(|index| Style::ALL.get(index)) {
                settings::set_style(style);
            }
        }

        #[unsafe(method(openSettings:))]
        fn open_settings(&self, _sender: Option<&AnyObject>) {
            settings::open(self);
        }

        #[unsafe(method(recordShortcut:))]
        fn record_shortcut(&self, _sender: Option<&AnyObject>) {
            settings::record_shown();
        }

        #[unsafe(method(addSet:))]
        fn add_set(&self, _sender: Option<&AnyObject>) {
            settings::add_set();
        }

        #[unsafe(method(removeSet:))]
        fn remove_set(&self, _sender: Option<&AnyObject>) {
            settings::remove_set();
        }

        #[unsafe(method(recordKey:))]
        fn record_key(&self, sender: &NSButton) {
            settings::record_key(sender);
        }

        #[unsafe(method(setToggle:))]
        fn set_toggle(&self, sender: &NSButton) {
            settings::set_toggle(sender);
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            autoreleasepool(|_| settings::hover(event));
        }

        #[unsafe(method(frontChanged:))]
        fn front_changed(&self, _notification: &NSNotification) {
            autoreleasepool(|_| refresh_blocked());
        }

        #[unsafe(method(swipeInterrupted:))]
        fn swipe_interrupted(&self, _notification: &NSNotification) {
            autoreleasepool(|_| gesture::cancel());
        }

        #[unsafe(method(appTerminated:))]
        fn app_terminated(&self, notification: &NSNotification) {
            autoreleasepool(|_| {
                // SAFETY: an immutable AppKit constant.
                let key = unsafe { NSWorkspaceApplicationKey };
                let app = notification
                    .userInfo()
                    .and_then(|info| info.objectForKey(key))
                    .and_then(|app| app.downcast::<NSRunningApplication>().ok());
                if let Some(app) = app {
                    let pid = app.processIdentifier();
                    remove(|window| window.pid == pid);
                    refresh_blocked();
                }
            });
        }

        #[unsafe(method(setChoice:))]
        fn set_choice(&self, sender: &NSPopUpButton) {
            settings::set_choice(sender);
        }

        #[unsafe(method(setStatusIcons:))]
        fn set_status_icons(&self, sender: &NSButton) {
            settings::set_status_icons(sender);
        }

        #[unsafe(method(setOnePerApp:))]
        fn set_one_per_app(&self, sender: &NSButton) {
            settings::set_one_per_app(sender);
        }

        #[unsafe(method(setFlag:))]
        fn set_flag(&self, sender: &NSButton) {
            settings::set_flag(sender);
        }

        #[unsafe(method(addApps:))]
        fn add_apps(&self, sender: &NSButton) {
            settings::add_apps(ProtocolObject::from_ref(self), sender.tag() == 1);
        }
    }

    // SAFETY: NSObjectProtocol has no safety requirements.
    unsafe impl NSObjectProtocol for MenuTarget {}

    // SAFETY: the method matches the optional NSTextDelegate signature.
    unsafe impl NSTextDelegate for MenuTarget {
        #[unsafe(method(textDidChange:))]
        fn text_did_change(&self, notification: &NSNotification) {
            settings::save_lists();
            let view = notification.object().and_then(|object| object.downcast().ok());
            if let Some(view) = view {
                let view: Retained<NSView> = view;
                settings::preview(&view);
            }
        }
    }

    // SAFETY: the methods match the optional NSWindowDelegate signatures.
    unsafe impl NSWindowDelegate for MenuTarget {
        // The login item may have been approved in System Settings meanwhile.
        #[unsafe(method(windowDidBecomeKey:))]
        fn window_did_become_key(&self, _notification: &NSNotification) {
            settings::login_changed();
        }

        #[unsafe(method(windowDidUpdate:))]
        fn window_did_update(&self, notification: &NSNotification) {
            autoreleasepool(|_| {
                if let Some(window) = window_of(notification) {
                    settings::focus_changed(&window);
                }
            });
        }

        #[unsafe(method(windowDidChangeOcclusionState:))]
        fn window_did_change_occlusion(&self, notification: &NSNotification) {
            if let Some(window) = window_of(notification) {
                settings::occlusion_changed(&window);
            }
        }

        #[unsafe(method(windowDidResignKey:))]
        fn window_did_resign_key(&self, _notification: &NSNotification) {
            settings::stop_recording();
        }

        #[unsafe(method(windowWillClose:))]
        fn window_will_close(&self, notification: &NSNotification) {
            settings::stop_recording();
            if let Some(window) = window_of(notification) {
                settings::closed(&window);
            }
        }
    }

    // SAFETY: the method matches the optional NSTabViewDelegate signature.
    unsafe impl NSTabViewDelegate for MenuTarget {
        #[unsafe(method(tabView:didSelectTabViewItem:))]
        fn did_select_tab(&self, _tabs: &NSTabView, item: Option<&NSTabViewItem>) {
            settings::stop_recording();
            if let Some(item) = item {
                settings::preview_tab(item);
            }
        }
    }

    // SAFETY: NSControlTextEditingDelegate has no required methods.
    unsafe impl NSControlTextEditingDelegate for MenuTarget {}

    // SAFETY: the method matches the optional NSTextViewDelegate signature.
    unsafe impl NSTextViewDelegate for MenuTarget {
        #[unsafe(method(textView:doCommandBySelector:))]
        fn do_command(&self, view: &NSTextView, command: Sel) -> bool {
            settings::text_command(view, command)
        }
    }

    // SAFETY: the method matches the optional NSOpenSavePanelDelegate signature.
    unsafe impl NSOpenSavePanelDelegate for MenuTarget {
        #[unsafe(method(panel:shouldEnableURL:))]
        fn enable_url(&self, _panel: &AnyObject, url: &NSURL) -> bool {
            url.path()
                .is_some_and(|path| settings::in_applications(&path.to_string()))
        }
    }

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
    settings::load_language();
    // Both must stay alive: the menu item does not retain its target.
    let menu_bar = menu_bar(mtm);
    app.setMainMenu(Some(&edit_menu(mtm)));
    // The delegate is held weakly; `menu_bar` keeps it alive past `app.run()`.
    app.setDelegate(Some(ProtocolObject::from_ref(&*menu_bar.1)));
    // Before the tap starts.
    hotkey::set_config(settings::config());
    observe_apps(&menu_bar.1);
    refresh_blocked();
    capture::configure();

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
            gesture::configure();
            windows::list(windows::Needs::default());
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

/// Never drawn for an accessory app; it makes the usual editing shortcuts work in Settings.
fn edit_menu(mtm: MainThreadMarker) -> Retained<NSMenu> {
    let edit = NSMenu::new(mtm);
    for (title, action, key) in [
        ("Undo", sel!(undo:), "z"),
        ("Redo", sel!(redo:), "Z"),
        ("Cut", sel!(cut:), "x"),
        ("Copy", sel!(copy:), "c"),
        ("Paste", sel!(paste:), "v"),
        ("Select All", sel!(selectAll:), "a"),
    ] {
        let item = menu_item(mtm, title, Some(action));
        item.setKeyEquivalent(&NSString::from_str(key));
        edit.addItem(&item);
    }
    let holder = menu_item(mtm, "Edit", None);
    holder.setSubmenu(Some(&edit));
    let menu = NSMenu::new(mtm);
    menu.addItem(&holder);
    menu
}

fn menu_bar(mtm: MainThreadMarker) -> (Retained<NSStatusItem>, Retained<MenuTarget>) {
    let this = MenuTarget::alloc(mtm).set_ivars(());
    // SAFETY: NSObject's init is valid for this subclass.
    let target: Retained<MenuTarget> = unsafe { msg_send![super(this), init] };

    let item = NSStatusBar::systemStatusBar().statusItemWithLength(NSVariableStatusItemLength);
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
    for (tag, style) in (STYLE_TAG..).zip(Style::ALL) {
        add(style.label(), Some(sel!(setStyle:)), tag);
    }
    separator();
    // Titled in `refresh_menu`, in the language of the moment.
    add("", Some(sel!(openSettings:)), SETTINGS_TAG);
    add("", Some(sel!(toggleLogin:)), LOGIN_TAG);
    separator();
    add("Report Bug", Some(sel!(reportBug:)), 0);
    add("Quit", Some(sel!(terminate:)), 0);
    menu.setDelegate(Some(ProtocolObject::from_ref(&*target)));
    item.setMenu(Some(&menu));
    MENU.with(|slot| _ = slot.set(menu));
    STATUS.with(|slot| _ = slot.set((item.clone(), target.clone())));
    apply_icon();
    (item, target)
}

fn window_of(notification: &NSNotification) -> Option<Retained<NSWindow>> {
    notification.object()?.downcast().ok()
}

pub(crate) fn target() -> Option<Retained<MenuTarget>> {
    STATUS.with(|slot| slot.get().map(|(_, target)| target.clone()))
}

/// Shows the stored menu bar icon, or none.
pub(crate) fn apply_icon() {
    let Some(item) = STATUS.with(|slot| slot.get().map(|(item, _)| item.clone())) else {
        return;
    };
    let mtm = MainThreadMarker::new().expect("main thread");
    let choice = settings::menu_icon();
    item.setVisible(choice != panel::MenuIcon::Hidden);
    let name = NSString::from_str("rustab");
    let symbol = match choice {
        panel::MenuIcon::Default | panel::MenuIcon::Hidden => None,
        _ => NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(choice.name()),
            Some(&name),
        ),
    };
    let image = symbol.or_else(|| {
        let data = NSData::with_bytes(include_bytes!("../assets/menubar.png"));
        let image = NSImage::initWithData(NSImage::alloc(), &data)?;
        image.setSize(NSSize::new(18.0, 18.0));
        Some(image)
    });
    match (item.button(mtm), image) {
        (Some(button), Some(image)) => {
            image.setTemplate(true);
            image.setAccessibilityDescription(Some(&name));
            button.setImage(Some(&image));
        }
        _ => log("status item button or image missing"),
    }
}

fn refresh_menu(menu: &NSMenu) {
    // SAFETY: AXIsProcessTrusted has no preconditions.
    let trusted = unsafe { AXIsProcessTrusted() };
    let status = status_text(
        &settings::first_label(MainThreadMarker::new().expect("main thread")),
        trusted,
        hotkey::tap_running(),
        CGPreflightScreenCaptureAccess(),
    );
    if let Some(item) = menu.itemWithTag(STATUS_TAG) {
        item.setTitle(&NSString::from_str(&status));
    }
    if let Some(item) = menu.itemWithTag(SETTINGS_TAG) {
        item.setTitle(&NSString::from_str(tr("ตั้งค่า…", "Settings…")));
    }
    if let Some(item) = menu.itemWithTag(LOGIN_TAG) {
        let title = tr("เปิดเองตอน login", "Start at login");
        item.setTitle(&NSString::from_str(title));
        // SAFETY: mainAppService and status have no preconditions.
        let status = unsafe { SMAppService::mainAppService().status() };
        set_checked(&item, status == SMAppServiceStatus::Enabled);
    }
    let current = Options::load().style;
    for (tag, &style) in (STYLE_TAG..).zip(Style::ALL) {
        if let Some(item) = menu.itemWithTag(tag) {
            set_checked(&item, style == current);
        }
    }
}

fn set_checked(item: &NSMenuItem, on: bool) {
    item.setState(if on {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });
}

fn status_text(shortcut: &str, trusted: bool, tap: bool, screen_recording: bool) -> String {
    if !trusted {
        tr("○ ขาดสิทธิ์ Accessibility", "○ Accessibility not allowed").into()
    } else if !tap {
        format!("○ {shortcut} {}", tr("ใช้ไม่ได้", "not working"))
    } else if !screen_recording {
        format!(
            "● {} ({shortcut}) · {}",
            tr("ใช้งานอยู่", "Active"),
            tr("ไม่มีสิทธิ์ Screen Recording", "no Screen Recording")
        )
    } else {
        format!("● {} ({shortcut})", tr("ใช้งานอยู่", "Active"))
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
        Options::load().style.name(),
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

fn frame(screen: &NSScreen) -> (f64, f64, f64, f64) {
    let f = screen.frame();
    (f.origin.x, f.origin.y, f.size.width, f.size.height)
}

/// Every screen's frame, the primary one first.
fn screen_frames() -> Vec<(f64, f64, f64, f64)> {
    let mtm = MainThreadMarker::new().expect("main thread");
    NSScreen::screens(mtm).iter().map(|s| frame(&s)).collect()
}

fn mark_other_screens(list: &mut [Window], target: &NSScreen) {
    let screens = screen_frames();
    let Some(primary) = screens.first() else {
        return;
    };
    for window in list {
        window.info.other_screen = window.info.center.is_some_and(|center| {
            listing::on_other_screen(center, primary.3, &screens, frame(target))
        });
    }
}

fn observe_apps(target: &MenuTarget) {
    let center = NSWorkspace::sharedWorkspace().notificationCenter();
    // SAFETY: immutable AppKit constants.
    let observed = unsafe {
        [
            (
                sel!(frontChanged:),
                NSWorkspaceDidActivateApplicationNotification,
            ),
            (
                sel!(frontChanged:),
                NSWorkspaceActiveSpaceDidChangeNotification,
            ),
            (
                sel!(appTerminated:),
                NSWorkspaceDidTerminateApplicationNotification,
            ),
            (sel!(swipeInterrupted:), NSWorkspaceWillSleepNotification),
            (
                sel!(swipeInterrupted:),
                NSWorkspaceScreensDidSleepNotification,
            ),
            (
                sel!(swipeInterrupted:),
                NSWorkspaceSessionDidResignActiveNotification,
            ),
        ]
    };
    for (selector, name) in observed {
        // SAFETY: the target implements the selectors and lives as long as the app.
        unsafe { center.addObserver_selector_name_object(target, selector, Some(name), None) };
    }
    // A plain screen lock posts only this. Delivered at once: rustab is normally inactive.
    // SAFETY: the target implements the selector and lives as long as the app.
    unsafe {
        NSDistributedNotificationCenter::defaultCenter()
            .addObserver_selector_name_object_suspensionBehavior(
                target,
                sel!(swipeInterrupted:),
                Some(ns_string!("com.apple.screenIsLocked")),
                None,
                NSNotificationSuspensionBehavior::DeliverImmediately,
            );
    }
}

/// Turns the shortcuts off while a listed app is in front.
pub(crate) fn refresh_blocked() {
    let text = settings::disabled_apps();
    let blocked = !text.is_empty()
        && NSWorkspace::sharedWorkspace()
            .frontmostApplication()
            .is_some_and(|app| {
                let id = app.bundleIdentifier().map(|id| id.to_string());
                let pid = app.processIdentifier();
                id.is_some_and(|id| listing::blocked(&text, &id, || windows::is_full_screen(pid)))
            });
    hotkey::set_blocked(blocked);
}

pub(crate) fn dispatch(command: HotkeyCommand) {
    // Release AppKit objects now; an idle agent app may not drain its pool for a long time.
    autoreleasepool(|_| match command {
        HotkeyCommand::Open {
            set,
            forward,
            session,
        } => open(set, forward, session),
        HotkeyCommand::Next | HotkeyCommand::Right => {
            select(|len, at| windows::next(len, at).unwrap_or(at));
        }
        HotkeyCommand::Prev | HotkeyCommand::Left => {
            select(|len, at| windows::prev(len, at).unwrap_or(at));
        }
        HotkeyCommand::Up => select(|_, at| panel::vertical(at, false)),
        HotkeyCommand::Down => select(|_, at| panel::vertical(at, true)),
        HotkeyCommand::Commit => commit(),
        HotkeyCommand::Cancel => {
            close();
        }
        HotkeyCommand::Close => act_on_selected(windows::Action::Close),
        HotkeyCommand::Minimize => act_on_selected(windows::Action::Minimize),
        HotkeyCommand::FullScreen => act_on_selected(windows::Action::FullScreen),
        HotkeyCommand::Quit => {
            if let Some(entry) = selected_entry() {
                quit(entry);
            }
        }
        HotkeyCommand::Hide => toggle_hidden(),
        HotkeyCommand::Search => start_search(),
        HotkeyCommand::Recorded(shortcut) => settings::recorded(shortcut),
        HotkeyCommand::RecordCancel => settings::stop_recording(),
    });
}

fn remember(id: u32) {
    // An app without a window has no ID.
    if id == 0 {
        return;
    }
    let mut recent = RECENT.take();
    windows::remember(&mut recent, id);
    RECENT.set(recent);
}

/// Runs `action` on the open switcher, which is moved out meanwhile.
fn with_switcher<T>(action: impl FnOnce(&mut Switcher) -> T) -> Option<T> {
    let mut switcher = SWITCHER.take()?;
    let result = action(&mut switcher);
    // Here, so that every change of the selection is followed.
    if let Some(fade) = switcher.preview.filter(|_| switcher.shown) {
        let selected = switcher.selected.and_then(|at| switcher.windows.get(at));
        preview::follow(selected.map(|window| &window.info), fade);
    }
    SWITCHER.set(Some(switcher));
    Some(result)
}

pub(crate) fn switcher_open() -> bool {
    // Moved out only on the main thread, by a caller that puts it back.
    let switcher = SWITCHER.take();
    let open = switcher.is_some();
    SWITCHER.set(switcher);
    open
}

fn close() -> Option<Switcher> {
    let switcher = SWITCHER.take();
    capture::cancel();
    preview::follow(None, false);
    // Not without a switcher: that would cut a fade short.
    if switcher.is_some() {
        panel::close(Options::load().fade_out);
    }
    if let Some(switcher) = &switcher {
        for monitor in &switcher.monitors {
            // SAFETY: each monitor was installed at open and is removed once.
            unsafe { NSEvent::removeMonitor(monitor) };
        }
        // Releasing the modifiers must not commit again.
        hotkey::end_session(switcher.session);
    }
    switcher
}

fn commit() {
    if let Some(switcher) = close()
        && !switcher.dismissed
        // Still pressing a tile button, which never switches.
        && !matches!(switcher.pressed, Some((_, Some(_))))
        && let Some(window) = switcher
            .selected
            .and_then(|selected| switcher.windows.get(selected))
    {
        remember(window.id);
        if let Err((step, code)) = windows::focus(window) {
            log(format!("focus error step={step} code={code}"));
        }
        // Also after an error: some windows refuse AXRaise and still come to the front.
        move_pointer(window);
    }
}

fn move_pointer(window: &Window) {
    let to = settings::move_pointer();
    if to == listing::MovePointer::Never {
        return;
    }
    let Some(center) = windows::center(window) else {
        return;
    };
    let pointer = CGEvent::location(CGEvent::new(None).as_deref());
    let screens = screen_frames();
    let primary = screens.first().map_or(0.0, |screen| screen.3);
    if !listing::moves_pointer(to, center, (pointer.x, pointer.y), primary, &screens) {
        return;
    }
    let error = CGWarpMouseCursorPosition(CGPoint::new(center.0, center.1));
    if error != CGError::Success {
        log(format!("pointer error code={}", error.0));
    }
    // Ends the pause in mouse input that a warp causes.
    CGAssociateMouseAndMouseCursorPosition(true);
}

fn selected_index() -> Option<usize> {
    with_switcher(|switcher| switcher.selected)?
}

fn select(target: impl FnOnce(usize, usize) -> usize) {
    with_switcher(|switcher| {
        let len = switcher.windows.len();
        switcher.selected = switcher.selected.map(|at| target(len, at));
        switcher.dismissed = false;
        panel::update(switcher.selected);
    });
}

/// Cancels on a mouse press anywhere but the panel. The press still reaches its target.
fn watch_outside_clicks() -> Vec<Retained<AnyObject>> {
    let mask =
        NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown;
    // Later, so a monitor is not removed from inside its own handler.
    let cancel = || DispatchQueue::main().exec_async(|| dispatch(HotkeyCommand::Cancel));
    let elsewhere = RcBlock::new(move |_: NonNull<NSEvent>| {
        // It may be on the input method's list of candidates.
        if !panel::composing() {
            cancel();
        }
    });
    let here = RcBlock::new(move |event: NonNull<NSEvent>| {
        let mtm = MainThreadMarker::new().expect("main thread");
        // SAFETY: AppKit passes a valid event.
        let window = unsafe { event.as_ref() }.window(mtm);
        if !window.is_some_and(|window| panel::is_panel(&window)) {
            cancel();
        }
        event.as_ptr()
    });
    let global = NSEvent::addGlobalMonitorForEventsMatchingMask_handler(mask, &elsewhere);
    // SAFETY: the block returns the event it was given.
    let local = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &here) };
    global.into_iter().chain(local).collect()
}

pub(crate) fn mouse_moved(point: NSPoint) {
    with_switcher(|switcher| {
        switcher.moved |= NSEvent::mouseLocation() != switcher.opened_at;
        if switcher.moved {
            panel::hover(Some(point));
        }
        if switcher.hover
            && switcher.moved
            && let Some(at) = panel::tile_at(point)
            && switcher.selected != Some(at)
        {
            switcher.selected = Some(at);
            switcher.dismissed = false;
            panel::update(switcher.selected);
        }
    });
}

/// (window ID, pid) of the entry at a point in the panel.
fn entry_at(switcher: &Switcher, point: NSPoint) -> Option<(usize, (u32, i32))> {
    let at = panel::tile_at(point)?;
    let window = switcher.windows.get(at)?;
    Some((at, (window.id, window.pid)))
}

pub(crate) fn mouse_down(point: NSPoint, clicks: isize) {
    with_switcher(|switcher| {
        // A double-click's second press is ignored: the list may have shifted under it.
        let found = entry_at(switcher, point).filter(|_| clicks <= 1);
        let button = panel::button_at(point);
        switcher.pressed = found.map(|(_, entry)| (entry, button));
        // Selected already here, so releasing the modifiers before the button goes to this entry.
        if let Some((at, _)) = found.filter(|_| switcher.click && button.is_none()) {
            switcher.selected = Some(at);
            switcher.dismissed = false;
            panel::update(switcher.selected);
        }
    });
}

pub(crate) fn mouse_up(point: NSPoint) {
    let clicked = with_switcher(|switcher| {
        let pressed = switcher.pressed.take();
        let (at, entry) = entry_at(switcher, point)?;
        let button = panel::button_at(point);
        if pressed != Some((entry, button)) {
            return None;
        }
        if button.is_none() {
            if !switcher.click {
                return None;
            }
            switcher.selected = Some(at);
        }
        Some((entry, button))
    });
    let Some((entry, button)) = clicked.flatten() else {
        return;
    };
    autoreleasepool(|_| match button {
        None => commit(),
        Some(panel::Button::Quit) => quit(entry),
        Some(panel::Button::Close) => act(entry, windows::Action::Close),
        Some(panel::Button::Minimize) => act(entry, windows::Action::Minimize),
        Some(panel::Button::FullScreen) => act(entry, windows::Action::FullScreen),
    });
}

impl Switcher {
    /// Only an action on the selected entry counts: a tile button can act on another one.
    fn set_dismissed(&mut self, acted_on: impl Fn(&windows::Info) -> bool, dismissed: bool) {
        let selected = self.selected.and_then(|at| self.windows.get(at));
        if selected.is_some_and(|window| acted_on(&window.info)) {
            self.dismissed = dismissed;
        }
    }
}

/// An action that cannot be done.
fn unavailable() {
    NSBeep();
}

/// (window ID, pid) of the selected entry.
fn selected_entry() -> Option<(u32, i32)> {
    with_switcher(|switcher| {
        let window = switcher.windows.get(switcher.selected?)?;
        Some((window.id, window.pid))
    })?
}

fn act_on_selected(action: windows::Action) {
    if let Some(entry) = selected_entry() {
        act(entry, action);
    }
}

/// Runs `action` on the entry with this (window ID, pid).
fn act(entry: (u32, i32), action: windows::Action) {
    with_switcher(|switcher| {
        let mut windows = switcher.windows.iter();
        let Some(window) = windows.find(|window| (window.id, window.pid) == entry) else {
            return;
        };
        let (id, session) = (window.id, switcher.session);
        let done = move |done| {
            DispatchQueue::main().exec_async(move || autoreleasepool(|_| acted(session, id, done)));
        };
        if window.pid as u32 == std::process::id() || !windows::act(window, action, done) {
            return unavailable();
        }
        if matches!(action, windows::Action::Minimize) {
            let dismissed = !window.minimized;
            switcher.set_dismissed(|window| (window.id, window.pid) == entry, dismissed);
        }
    });
}

fn acted(session: u32, id: u32, done: windows::Done) {
    if with_switcher(|switcher| switcher.session) != Some(session) {
        return;
    }
    match done {
        windows::Done::Failed => {
            with_switcher(|switcher| switcher.set_dismissed(|window| window.id == id, false));
            unavailable();
        }
        windows::Done::Gone => remove(|window| window.id == id),
        windows::Done::Minimized(on) => {
            if !on {
                with_switcher(|switcher| switcher.set_dismissed(|window| window.id == id, false));
            }
            change(|w| w.id == id, |w| w.minimized = on);
        }
        windows::Done::Spaces => {
            if Options::load().wants_spaces() {
                with_switcher(|switcher| {
                    let all = switcher.windows.iter_mut().chain(&mut switcher.rest);
                    windows::refresh_spaces(all.map(|w| &mut w.info));
                });
            }
            change(
                |w| w.id != 0 && !w.minimized && !w.hidden,
                |w| {
                    w.other_space = windows::on_other_space(w.id);
                    // It moved, so the preview has no place to draw it.
                    if w.id == id {
                        w.center = None;
                    }
                },
            );
        }
    }
}

fn change(which: impl Fn(&windows::Info) -> bool, edit: impl Fn(&mut windows::Info)) {
    with_switcher(|switcher| {
        for window in switcher.windows.iter_mut().chain(&mut switcher.rest) {
            if which(&window.info) {
                edit(&mut window.info);
            }
        }
        panel::update_list(&switcher.windows, switcher.selected, Options::load());
    });
}

/// Drops entries that are really gone; closes the switcher when none is left.
fn remove(gone: impl Fn(&windows::Info) -> bool) {
    let empty = with_switcher(|switcher| {
        let keep: Vec<bool> = switcher.windows.iter().map(|w| !gone(&w.info)).collect();
        switcher.rest.retain(|w| !gone(&w.info));
        // With no match, what was removed may have been the last of `rest`.
        if !switcher.windows.is_empty() && keep.iter().all(|&keep| keep) {
            return false;
        }
        if switcher.selected.is_some_and(|at| !keep[at]) {
            switcher.dismissed = false;
        }
        switcher.selected = listing::selection_after_removal(&keep, switcher.selected);
        let mut keep = keep.into_iter();
        switcher.windows.retain(|_| keep.next() == Some(true));
        let empty = switcher.windows.is_empty() && switcher.rest.is_empty();
        if !empty {
            panel::update_list(&switcher.windows, switcher.selected, Options::load());
        }
        empty
    });
    if empty == Some(true) {
        close();
    }
}

/// The app with this pid, unless it is rustab itself.
fn other_app(pid: i32) -> Option<Retained<NSRunningApplication>> {
    if pid as u32 == std::process::id() {
        return None;
    }
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
}

/// The entries leave when the app reports that it has terminated.
fn quit((_, pid): (u32, i32)) {
    let quit = other_app(pid).is_some_and(|app| {
        let finder = app
            .bundleIdentifier()
            .is_some_and(|id| id.to_string() == "com.apple.finder");
        !finder && app.terminate()
    });
    if !quit {
        return unavailable();
    }
    with_switcher(|switcher| switcher.set_dismissed(|window| window.pid == pid, true));
}

fn toggle_hidden() {
    let Some((_, pid)) = selected_entry() else {
        return;
    };
    let Some(app) = other_app(pid) else {
        return unavailable();
    };
    let hidden = app.isHidden();
    let sent = if hidden { app.unhide() } else { app.hide() };
    if !sent {
        return unavailable();
    }
    let pid = app.processIdentifier();
    let mark = !hidden && Options::load().hidden_icon;
    change(
        |w| w.pid == pid,
        |w| {
            w.hidden = !hidden;
            w.hidden_mark = mark;
        },
    );
    with_switcher(|switcher| switcher.dismissed = !hidden);
}

fn start_search() {
    let Some((session, shown)) = with_switcher(|switcher| (switcher.session, switcher.shown))
    else {
        return;
    };
    // Without waiting for the delay.
    if !shown {
        reveal(session, Instant::now(), Options::load().app_badges);
    }
    // Until the panel is key, keys stay swallowed rather than reach the front app.
    with_switcher(|switcher| {
        if !std::mem::replace(&mut switcher.searching, true) {
            panel::start_search(session);
        }
    });
}

/// Filters by what is typed and selects the first match.
pub(crate) fn search_changed(query: &str) {
    with_switcher(|switcher| {
        let mut all = std::mem::take(&mut switcher.windows);
        all.append(&mut switcher.rest);
        all.sort_by_key(|window| window.place);
        (switcher.windows, switcher.rest) = all
            .into_iter()
            .partition(|window| listing::matches(query, &window.app_name, &window.title));
        switcher.selected = (!switcher.windows.is_empty()).then_some(0);
        switcher.dismissed = false;
        panel::update_list(&switcher.windows, switcher.selected, Options::load());
    });
}

/// The search field's keys that are not text. Deferred, so the field is not torn down inside
/// its own key handling.
pub(crate) fn search_command(command: Sel) -> bool {
    let action: fn() = if command == sel!(insertNewline:) {
        || {
            // With no match, Return does nothing.
            if selected_entry().is_some() {
                dispatch(HotkeyCommand::Commit);
            }
        }
    } else if command == sel!(cancelOperation:) {
        || dispatch(HotkeyCommand::Cancel)
    } else if command == sel!(moveUp:) {
        || dispatch(HotkeyCommand::Up)
    } else if command == sel!(moveDown:) {
        || dispatch(HotkeyCommand::Down)
    } else if command == sel!(insertTab:) {
        || dispatch(HotkeyCommand::Next)
    } else if command == sel!(insertBacktab:) {
        || dispatch(HotkeyCommand::Prev)
    } else {
        return false;
    };
    DispatchQueue::main().exec_async(action);
    true
}

/// The search panel of `session` lost the keyboard to another window.
pub(crate) fn search_lost(session: u32) {
    DispatchQueue::main().exec_async(move || {
        autoreleasepool(|_| {
            if with_switcher(|switcher| switcher.session) == Some(session) {
                close();
            }
        });
    });
}

fn open(set: usize, forward: bool, session: u32) {
    let started = Instant::now();
    close();
    // A panel still fading from the last session goes now, not after the windows are listed.
    panel::hide();

    let rules = settings::rules_for(set);
    let options = Options::load();
    let mut needs = rules.needs();
    needs.spaces |= options.wants_spaces();
    let mut list = windows::list(needs);
    let other = list.iter().filter(|window| window.other_space).count();
    log(format!(
        "list count={} other_space={other} elapsed_ms={:.2}",
        list.len(),
        started.elapsed().as_secs_f64() * 1000.0
    ));
    let front_app = NSWorkspace::sharedWorkspace().frontmostApplication();
    let front = front_app.as_ref().map(|app| app.processIdentifier());
    // An app that is never listed, such as rustab itself, must not decide what "active" means.
    let active = front_app
        .filter(|app| app.activationPolicy() == NSApplicationActivationPolicy::Regular)
        .map(|app| app.processIdentifier());
    // Decided on the whole list: the front window is recorded even when it is filtered out.
    let first_is_frontmost = list.first().is_some_and(|window| {
        !window.minimized && !window.hidden && !window.other_space && Some(window.pid) == front
    });
    if first_is_frontmost {
        remember(list[0].id);
    }
    let mtm = MainThreadMarker::new().expect("main thread");
    let screen = panel::target_screen(mtm, options.show_on);
    if rules.screens == listing::Screens::Current
        && let Some(screen) = &screen
    {
        mark_other_screens(&mut list, screen);
    }
    let infos: Vec<&windows::Info> = list.iter().map(|window| &window.info).collect();
    let recent = RECENT.take();
    let (shown, selected) =
        listing::arrange(&infos, &rules, active, first_is_frontmost, &recent, forward);
    RECENT.set(recent);
    let mut entries: Vec<Option<Window>> = list.into_iter().map(Some).collect();
    let mut list: Vec<Window> = shown
        .into_iter()
        .filter_map(|i| entries[i].take())
        .collect();
    for (place, window) in list.iter_mut().enumerate() {
        window.info.place = place;
    }
    if options.status_icons && options.hidden_icon {
        for window in &mut list {
            window.info.hidden_mark = windows::is_hidden(window.pid);
        }
    }
    // Nothing to show: the tap must not go on swallowing keys.
    let Some(screen) = screen.filter(|_| !list.is_empty()) else {
        return hotkey::end_session(session);
    };
    let requests = panel::prepare(&list, selected, options, &screen);
    // Pictures from the background, if any, until the fresh ones arrive.
    for &(id, ..) in &requests {
        if let Some(image) = capture::cached(id) {
            panel::set_thumbnail(id, &image);
        }
    }
    let (hover, click) = settings::mouse();
    SWITCHER.set(Some(Switcher {
        windows: list,
        selected,
        session,
        opened_at: NSEvent::mouseLocation(),
        moved: false,
        hover,
        click,
        pressed: None,
        dismissed: false,
        monitors: Vec::new(),
        shown: false,
        preview: (options.preview && CGPreflightScreenCaptureAccess())
            .then_some(options.preview_fade),
        searching: false,
        rest: Vec::new(),
    }));
    let delay = options.delay.duration();
    let later = DispatchTime::try_from(delay)
        .ok()
        .filter(|_| !delay.is_zero())
        .is_some_and(|when| {
            let show = move || autoreleasepool(|_| reveal(session, started, options.app_badges));
            DispatchQueue::main().after(when, show).is_ok()
        });
    if !later {
        reveal(session, started, options.app_badges);
    }
    capture::start(requests, started);
}

/// Makes the panel of `session` visible, if that session is still open.
fn reveal(session: u32, started: Instant, badges: bool) {
    let shown = with_switcher(|switcher| {
        // Search may have shown it before the delay ran out.
        if switcher.session != session || switcher.shown {
            return false;
        }
        panel::reveal();
        switcher.shown = true;
        // Movement while nothing was visible is not hovering.
        switcher.opened_at = NSEvent::mouseLocation();
        switcher.monitors = watch_outside_clicks();
        true
    });
    if shown != Some(true) {
        return;
    }
    log(format!(
        "panel shown elapsed_ms={:.2}",
        started.elapsed().as_secs_f64() * 1000.0
    ));
    if badges {
        read_badges(session);
    }
}

/// Reads the Dock's badges off the main thread and adds them if the session is still open.
fn read_badges(session: u32) {
    let dock = NSRunningApplication::runningApplicationsWithBundleIdentifier(&NSString::from_str(
        "com.apple.dock",
    ))
    .firstObject();
    let Some(dock) = dock.map(|dock| dock.processIdentifier()) else {
        return;
    };
    let paths = with_switcher(|switcher| {
        let mut paths: Vec<(i32, PathBuf)> = Vec::new();
        for window in switcher.windows.iter().chain(&switcher.rest) {
            let pid = window.pid;
            if paths.iter().any(|&(other, _)| other == pid) {
                continue;
            }
            let path = NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
                .and_then(|app| app.bundleURL())
                .and_then(|url| url.path());
            paths.extend(path.map(|path| (pid, PathBuf::from(path.to_string()))));
        }
        paths
    });
    let Some(paths) = paths else {
        return;
    };
    std::thread::spawn(move || {
        let badges = autoreleasepool(|_| windows::dock_badges(dock, &paths));
        DispatchQueue::main().exec_async(move || {
            autoreleasepool(|_| {
                with_switcher(|switcher| {
                    if switcher.session == session {
                        panel::set_badges(&badges);
                    }
                });
            });
        });
    });
}
