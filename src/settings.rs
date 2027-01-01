//! Stored options and the Settings window.

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSBackingStoreType, NSBorderType, NSButton,
    NSControlStateValueOff, NSControlStateValueOn, NSFont, NSModalResponseOK, NSOpenPanel,
    NSOpenSavePanelDelegate, NSPanel, NSPopUpButton, NSScrollView, NSTabView, NSTabViewItem,
    NSTextAlignment, NSTextField, NSTextView, NSTextViewDelegate, NSView,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSArray, NSBundle, NSNumber, NSString, NSURL, NSUserDefaults};

use crate::listing::{
    self, Apps, FullScreen, Hidden, Minimized, Order, Rules, Screens, Spaces, Windowless,
};
use crate::panel::{Size, Style, Theme, TitleText, Truncation, rect};

const STYLE_KEY: &str = "style";
const SIZE_KEY: &str = "size";
const THEME_KEY: &str = "theme";
const TITLE_KEY: &str = "titleText";
const TRUNCATION_KEY: &str = "truncation";
const STATUS_KEY: &str = "statusIcons";
const APPS_KEY: &str = "apps";
const SPACES_KEY: &str = "spaces";
const SCREENS_KEY: &str = "screens";
const MINIMIZED_KEY: &str = "minimized";
const HIDDEN_KEY: &str = "hiddenApps";
const FULL_SCREEN_KEY: &str = "fullScreen";
const WINDOWLESS_KEY: &str = "windowless";
const ORDER_KEY: &str = "order";
const ONE_PER_APP_KEY: &str = "onePerApp";
const EXCEPTIONS_KEY: &str = "exceptions";
/// Popups on the first tab; the rest of `rows` are on the second.
const LOOK_ROWS: usize = 5;

fn string(key: &str) -> Option<String> {
    NSUserDefaults::standardUserDefaults()
        .stringForKey(&NSString::from_str(key))
        .map(|value| value.to_string())
}

/// Which entries are listed, and in what order.
pub(crate) fn rules() -> Rules {
    Rules {
        apps: Apps::from_name(string(APPS_KEY).as_deref()),
        spaces: Spaces::from_name(string(SPACES_KEY).as_deref()),
        screens: Screens::from_name(string(SCREENS_KEY).as_deref()),
        minimized: Minimized::from_name(string(MINIMIZED_KEY).as_deref()),
        hidden: Hidden::from_name(string(HIDDEN_KEY).as_deref()),
        full_screen: FullScreen::from_name(string(FULL_SCREEN_KEY).as_deref()),
        windowless: Windowless::from_name(string(WINDOWLESS_KEY).as_deref()),
        order: Order::from_name(string(ORDER_KEY).as_deref()),
        one_per_app: NSUserDefaults::standardUserDefaults()
            .boolForKey(&NSString::from_str(ONE_PER_APP_KEY)),
        exceptions: string(EXCEPTIONS_KEY).unwrap_or_default(),
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Options {
    pub(crate) style: Style,
    pub(crate) size: Size,
    pub(crate) theme: Theme,
    pub(crate) title_text: TitleText,
    pub(crate) truncation: Truncation,
    pub(crate) status_icons: bool,
}

impl Options {
    pub(crate) fn load() -> Options {
        let defaults = NSUserDefaults::standardUserDefaults();
        Options {
            style: Style::from_name(string(STYLE_KEY).as_deref()),
            size: Size::from_name(string(SIZE_KEY).as_deref()),
            theme: Theme::from_name(string(THEME_KEY).as_deref()),
            title_text: TitleText::from_name(string(TITLE_KEY).as_deref()),
            truncation: Truncation::from_name(string(TRUNCATION_KEY).as_deref()),
            // boolForKey would read a missing key as off.
            status_icons: defaults
                .objectForKey(&NSString::from_str(STATUS_KEY))
                .and_then(|value| value.downcast::<NSNumber>().ok())
                .is_none_or(|value| value.boolValue()),
        }
    }
}

/// One popup: text label, defaults key, (stored, shown) choices and the current position.
struct Row {
    label: &'static str,
    key: &'static str,
    choices: Vec<(&'static str, &'static str)>,
    current: usize,
}

fn rows(options: Options, rules: &Rules) -> [Row; 13] {
    macro_rules! row {
        ($label:literal, $key:ident, $kind:ident, $value:expr) => {
            Row {
                label: $label,
                key: $key,
                choices: $kind::ALL.iter().map(|v| (v.name(), v.label())).collect(),
                current: $kind::ALL.iter().position(|v| *v == $value).unwrap_or(0),
            }
        };
    }
    [
        row!("แบบ", STYLE_KEY, Style, options.style),
        row!("ขนาด", SIZE_KEY, Size, options.size),
        row!("ธีม", THEME_KEY, Theme, options.theme),
        row!("ชื่อที่แสดง", TITLE_KEY, TitleText, options.title_text),
        row!("ตัดชื่อยาว", TRUNCATION_KEY, Truncation, options.truncation),
        row!("แอป", APPS_KEY, Apps, rules.apps),
        row!("Space", SPACES_KEY, Spaces, rules.spaces),
        row!("จอ", SCREENS_KEY, Screens, rules.screens),
        row!("หน้าต่างที่ย่อ", MINIMIZED_KEY, Minimized, rules.minimized),
        row!("แอปที่ซ่อน", HIDDEN_KEY, Hidden, rules.hidden),
        row!("เต็มจอ", FULL_SCREEN_KEY, FullScreen, rules.full_screen),
        row!("แอปไม่มีหน้าต่าง", WINDOWLESS_KEY, Windowless, rules.windowless),
        row!("เรียงตาม", ORDER_KEY, Order, rules.order),
    ]
}

struct Controls {
    window: Retained<NSPanel>,
    popups: Vec<Retained<NSPopUpButton>>,
    status_icons: Retained<NSButton>,
    one_per_app: Retained<NSButton>,
    exceptions: Retained<NSTextView>,
}

thread_local! {
    // Moved out while in use, so nothing is borrowed across AppKit calls.
    static CONTROLS: Cell<Option<Controls>> = const { Cell::new(None) };
}

fn store(key: &str, value: &str) {
    let value = NSString::from_str(value);
    // SAFETY: a string is a valid property list value.
    unsafe {
        NSUserDefaults::standardUserDefaults()
            .setObject_forKey(Some(&value), &NSString::from_str(key));
    }
}

/// The menu's quick choice; an existing window follows it.
pub(crate) fn set_style(style: Style) {
    store(STYLE_KEY, style.name());
    if let Some(controls) = CONTROLS.take() {
        refresh(&controls);
        CONTROLS.set(Some(controls));
    }
}

pub(crate) fn set_choice(popup: &NSPopUpButton) {
    let index = |value: isize| usize::try_from(value).ok();
    let rows = rows(Options::load(), &rules());
    let Some(row) = index(popup.tag()).and_then(|row| rows.get(row)) else {
        return;
    };
    let choice = index(popup.indexOfSelectedItem()).and_then(|choice| row.choices.get(choice));
    if let Some((value, _)) = choice {
        store(row.key, value);
    }
}

pub(crate) fn set_status_icons(checkbox: &NSButton) {
    NSUserDefaults::standardUserDefaults().setBool_forKey(
        checkbox.state() == NSControlStateValueOn,
        &NSString::from_str(STATUS_KEY),
    );
}

pub(crate) fn set_one_per_app(checkbox: &NSButton) {
    NSUserDefaults::standardUserDefaults().setBool_forKey(
        checkbox.state() == NSControlStateValueOn,
        &NSString::from_str(ONE_PER_APP_KEY),
    );
}

fn with_controls(action: impl FnOnce(&Controls)) {
    if let Some(controls) = CONTROLS.take() {
        action(&controls);
        CONTROLS.set(Some(controls));
    }
}

/// Stores the text view's content; called on every change.
pub(crate) fn save_exceptions() {
    let mut text = None;
    with_controls(|controls| text = Some(controls.exceptions.string().to_string()));
    if let Some(text) = text {
        store(EXCEPTIONS_KEY, &text);
    }
}

/// Esc closes the window and Tab moves on, instead of completing or typing in the text view.
pub(crate) fn text_command(view: &NSTextView, command: Sel) -> bool {
    let Some(window) = view.window() else {
        return false;
    };
    if command == sel!(cancelOperation:) {
        window.close();
    } else if command == sel!(insertTab:) {
        window.selectNextKeyView(None);
    } else if command == sel!(insertBacktab:) {
        window.selectPreviousKeyView(None);
    } else {
        return false;
    }
    // Without keyboard navigation there may be no other key view; Tab still leaves the text.
    if command != sel!(cancelOperation:)
        && window
            .firstResponder()
            .is_some_and(|responder| std::ptr::addr_eq(&*responder, view))
    {
        window.makeFirstResponder(None);
    }
    true
}

/// Folders on the way to /Applications stay enabled so the panel can be browsed.
pub(crate) fn in_applications(path: &str) -> bool {
    // The system's own apps show in /Applications but live elsewhere, Safari on its own volume.
    path == "/"
        || [
            "/Applications",
            "/System/Applications",
            "/System/Volumes/Preboot/Cryptexes/App/System/Applications",
        ]
        .iter()
        .any(|folder| {
            path.strip_prefix(folder)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
}

/// Asks for apps and appends their bundle IDs to the exceptions.
pub(crate) fn add_apps(delegate: &ProtocolObject<dyn NSOpenSavePanelDelegate>) {
    let mtm = MainThreadMarker::new().expect("main thread");
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(
        "/Applications",
    ))));
    panel.setAllowsMultipleSelection(true);
    // The replacement, allowedContentTypes, needs the UniformTypeIdentifiers crate.
    #[allow(deprecated)]
    panel.setAllowedFileTypes(Some(&NSArray::from_retained_slice(&[NSString::from_str(
        "app",
    )])));
    // SAFETY: the delegate lives as long as the app.
    unsafe { panel.setDelegate(Some(delegate)) };
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    let ids: Vec<String> = panel
        .URLs()
        .iter()
        .filter(|url| {
            url.path()
                .is_some_and(|path| in_applications(&path.to_string()))
        })
        .filter_map(|url| NSBundle::bundleWithURL(&url)?.bundleIdentifier())
        .map(|id| id.to_string())
        .collect();
    with_controls(|controls| {
        let text = controls.exceptions.string().to_string();
        let text = listing::add_apps(&text, &ids);
        controls.exceptions.setString(&NSString::from_str(&text));
    });
    save_exceptions();
}

fn refresh(controls: &Controls) {
    let options = Options::load();
    let rules = rules();
    for (popup, row) in controls.popups.iter().zip(rows(options, &rules)) {
        popup.selectItemAtIndex(row.current as isize);
    }
    let state = |on| {
        if on {
            NSControlStateValueOn
        } else {
            NSControlStateValueOff
        }
    };
    controls.status_icons.setState(state(options.status_icons));
    controls.one_per_app.setState(state(rules.one_per_app));
    // Setting the same text would still move the cursor.
    if controls.exceptions.string().to_string() != rules.exceptions {
        controls
            .exceptions
            .setString(&NSString::from_str(&rules.exceptions));
    }
}

/// Shows the window with the stored values, creating it on first use.
pub(crate) fn open(target: &AnyObject, delegate: &ProtocolObject<dyn NSTextViewDelegate>) {
    let mtm = MainThreadMarker::new().expect("main thread");
    let controls = CONTROLS
        .take()
        .unwrap_or_else(|| create(target, delegate, mtm));
    refresh(&controls);
    // An accessory app is not active, so its window would open behind others.
    #[allow(deprecated)]
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    controls.window.makeKeyAndOrderFront(None);
    CONTROLS.set(Some(controls));
}

/// A label and popup per row, downwards from `y`. Returns the last row's position.
fn add_popups(
    view: &NSView,
    mut y: f64,
    first_tag: usize,
    rows: impl Iterator<Item = Row>,
    popups: &mut Vec<Retained<NSPopUpButton>>,
    target: &AnyObject,
    mtm: MainThreadMarker,
) -> f64 {
    for (tag, row) in (first_tag..).zip(rows) {
        y -= 30.0;
        let label = NSTextField::labelWithString(&NSString::from_str(row.label), mtm);
        label.setAlignment(NSTextAlignment::Right);
        label.setFrame(rect(10.0, y + 3.0, 130.0, 20.0));
        view.addSubview(&label);

        let popup = NSPopUpButton::initWithFrame_pullsDown(
            NSPopUpButton::alloc(mtm),
            rect(148.0, y, 240.0, 26.0),
            false,
        );
        for (_, shown) in row.choices {
            popup.addItemWithTitle(&NSString::from_str(shown));
        }
        popup.setTag(tag as isize);
        // SAFETY: the target implements setChoice: for a popup and lives as long as the app.
        unsafe {
            popup.setTarget(Some(target));
            popup.setAction(Some(sel!(setChoice:)));
        }
        // SAFETY: the title element is a view in the same window.
        unsafe { popup.setAccessibilityTitleUIElement(Some(&label)) };
        view.addSubview(&popup);
        popups.push(popup);
    }
    y
}

fn checkbox(
    title: &str,
    action: Sel,
    y: f64,
    view: &NSView,
    target: &AnyObject,
    mtm: MainThreadMarker,
) -> Retained<NSButton> {
    // SAFETY: the target implements the action for a button and lives as long as the app.
    let button = unsafe {
        NSButton::checkboxWithTitle_target_action(
            &NSString::from_str(title),
            Some(target),
            Some(action),
            mtm,
        )
    };
    button.setFrame(rect(148.0, y, 240.0, 22.0));
    view.addSubview(&button);
    button
}

/// Adds an empty tab and returns its view.
fn add_tab(tabs: &NSTabView, label: &str, mtm: MainThreadMarker) -> Retained<NSView> {
    let size = tabs.contentRect().size;
    let view = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, size.width, size.height));
    let item = NSTabViewItem::new();
    item.setLabel(&NSString::from_str(label));
    item.setView(Some(&view));
    tabs.addTabViewItem(&item);
    view
}

fn create(
    target: &AnyObject,
    delegate: &ProtocolObject<dyn NSTextViewDelegate>,
    mtm: MainThreadMarker,
) -> Controls {
    const WIDTH: f64 = 440.0;
    const HEIGHT: f64 = 500.0;
    // A panel, because it closes on Esc by itself.
    let window = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        rect(0.0, 0.0, WIDTH, HEIGHT),
        NSWindowStyleMask::Titled | NSWindowStyleMask::Closable,
        NSBackingStoreType::Buffered,
        false,
    );
    // SAFETY: the window lifetime is managed by the retained reference.
    unsafe { window.setReleasedWhenClosed(false) };
    window.setHidesOnDeactivate(false);
    window.setCollectionBehavior(NSWindowCollectionBehavior::MoveToActiveSpace);
    window.setTitle(&NSString::from_str("ตั้งค่า rustab"));
    let content = window.contentView().expect("window content view");
    let tabs = NSTabView::initWithFrame(
        NSTabView::alloc(mtm),
        rect(8.0, 8.0, WIDTH - 16.0, HEIGHT - 16.0),
    );
    content.addSubview(&tabs);
    let look = add_tab(&tabs, "หน้าตา", mtm);
    let list = add_tab(&tabs, "หน้าต่าง", mtm);

    // AppKit has a bottom-left origin, so rows go downwards from the top.
    let top = tabs.contentRect().size.height - 6.0;
    let mut rows = rows(Options::load(), &rules()).into_iter();
    let mut popups = Vec::new();
    let y = add_popups(
        &look,
        top,
        0,
        rows.by_ref().take(LOOK_ROWS),
        &mut popups,
        target,
        mtm,
    );
    let status_icons = checkbox(
        "แสดงไอคอนสถานะ",
        sel!(setStatusIcons:),
        y - 28.0,
        &look,
        target,
        mtm,
    );
    let y = add_popups(&list, top, LOOK_ROWS, rows, &mut popups, target, mtm);
    let one_per_app = checkbox(
        "แสดงแอปละหนึ่งหน้าต่าง",
        sel!(setOnePerApp:),
        y - 28.0,
        &list,
        target,
        mtm,
    );

    let width = tabs.contentRect().size.width - 20.0;
    let label = |text: &str, y: f64| {
        let label = NSTextField::labelWithString(&NSString::from_str(text), mtm);
        label.setFrame(rect(10.0, y, width, 18.0));
        list.addSubview(&label);
        label
    };
    let heading = label("ไม่แสดงแอปหรือหน้าต่างเหล่านี้", y - 54.0);
    let scroll: Retained<NSScrollView> = NSTextView::scrollableTextView(mtm);
    scroll.setFrame(rect(10.0, y - 134.0, width, 76.0));
    scroll.setBorderType(NSBorderType::BezelBorder);
    let exceptions = scroll
        .documentView()
        .and_then(|view| view.downcast::<NSTextView>().ok())
        .expect("scrollable text view");
    exceptions.setRichText(false);
    exceptions.setAllowsUndo(true);
    exceptions.setAutomaticQuoteSubstitutionEnabled(false);
    exceptions.setAutomaticDashSubstitutionEnabled(false);
    exceptions.setAutomaticSpellingCorrectionEnabled(false);
    exceptions.setAutomaticTextReplacementEnabled(false);
    exceptions.setContinuousSpellCheckingEnabled(false);
    exceptions.setSmartInsertDeleteEnabled(false);
    exceptions.setFont(NSFont::userFixedPitchFontOfSize(NSFont::smallSystemFontSize()).as_deref());
    exceptions.setDelegate(Some(delegate));
    // SAFETY: the title element is a view in the same window.
    unsafe { exceptions.setAccessibilityTitleUIElement(Some(&heading)) };
    list.addSubview(&scroll);
    let hint = label(
        "บรรทัดละกฎ: bundle.id หรือ bundle.id | คำในชื่อหน้าต่าง",
        y - 156.0,
    );
    hint.setFont(Some(&NSFont::systemFontOfSize(
        NSFont::smallSystemFontSize(),
    )));
    // SAFETY: the target implements addApps: for a button and lives as long as the app.
    let add = unsafe {
        NSButton::buttonWithTitle_target_action(
            &NSString::from_str("เพิ่มแอป…"),
            Some(target),
            Some(sel!(addApps:)),
            mtm,
        )
    };
    add.setFrame(rect(6.0, y - 192.0, 120.0, 30.0));
    list.addSubview(&add);

    window.setAutorecalculatesKeyViewLoop(true);
    window.recalculateKeyViewLoop();
    for (index, first) in [(0, 0), (1, LOOK_ROWS)] {
        tabs.tabViewItemAtIndex(index)
            .setInitialFirstResponder(popups.get(first).map(|popup| -> &NSView { popup }));
    }
    if let Some(first) = popups.first() {
        window.setInitialFirstResponder(Some(first));
    }
    window.center();
    Controls {
        window,
        popups,
        status_icons,
        one_per_app,
        exceptions,
    }
}
