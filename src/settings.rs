//! Stored options and the Settings window.

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSAccessibility, NSApplication, NSBackingStoreType, NSButton, NSControlStateValueOff,
    NSControlStateValueOn, NSFont, NSPanel, NSPopUpButton, NSTextAlignment, NSTextField,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSNumber, NSString, NSUserDefaults};

use crate::panel::{Size, Style, Theme, TitleText, Truncation, rect};

const STYLE_KEY: &str = "style";
const SIZE_KEY: &str = "size";
const THEME_KEY: &str = "theme";
const TITLE_KEY: &str = "titleText";
const TRUNCATION_KEY: &str = "truncation";
const STATUS_KEY: &str = "statusIcons";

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
        let string = |key| {
            defaults
                .stringForKey(&NSString::from_str(key))
                .map(|value| value.to_string())
        };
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

fn rows(options: Options) -> [Row; 5] {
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
    ]
}

struct Controls {
    window: Retained<NSPanel>,
    popups: Vec<Retained<NSPopUpButton>>,
    status_icons: Retained<NSButton>,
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
    let rows = rows(Options::load());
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

fn refresh(controls: &Controls) {
    let options = Options::load();
    for (popup, row) in controls.popups.iter().zip(rows(options)) {
        popup.selectItemAtIndex(row.current as isize);
    }
    controls.status_icons.setState(if options.status_icons {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });
}

/// Shows the window with the stored values, creating it on first use.
pub(crate) fn open(target: &AnyObject) {
    let mtm = MainThreadMarker::new().expect("main thread");
    let controls = CONTROLS.take().unwrap_or_else(|| create(target, mtm));
    refresh(&controls);
    // An accessory app is not active, so its window would open behind others.
    #[allow(deprecated)]
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    controls.window.makeKeyAndOrderFront(None);
    CONTROLS.set(Some(controls));
}

fn create(target: &AnyObject, mtm: MainThreadMarker) -> Controls {
    const WIDTH: f64 = 420.0;
    const HEIGHT: f64 = 264.0;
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

    // AppKit has a bottom-left origin, so rows go downwards from the top.
    let mut y = HEIGHT - 34.0;
    let heading = NSTextField::labelWithString(&NSString::from_str("หน้าตา"), mtm);
    heading.setFont(Some(
        &NSFont::boldSystemFontOfSize(NSFont::systemFontSize()),
    ));
    heading.setFrame(rect(20.0, y, WIDTH - 40.0, 20.0));
    content.addSubview(&heading);

    let mut popups = Vec::new();
    for (tag, row) in rows(Options::load()).into_iter().enumerate() {
        y -= 34.0;
        let label = NSTextField::labelWithString(&NSString::from_str(row.label), mtm);
        label.setAlignment(NSTextAlignment::Right);
        label.setFrame(rect(20.0, y + 3.0, 130.0, 20.0));
        content.addSubview(&label);

        let popup = NSPopUpButton::initWithFrame_pullsDown(
            NSPopUpButton::alloc(mtm),
            rect(158.0, y, 240.0, 26.0),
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
        content.addSubview(&popup);
        popups.push(popup);
    }

    // SAFETY: the target implements setStatusIcons: for a button and lives as long as the app.
    let status_icons = unsafe {
        NSButton::checkboxWithTitle_target_action(
            &NSString::from_str("แสดงไอคอนสถานะ"),
            Some(target),
            Some(sel!(setStatusIcons:)),
            mtm,
        )
    };
    status_icons.setFrame(rect(158.0, y - 32.0, 240.0, 22.0));
    content.addSubview(&status_icons);

    window.recalculateKeyViewLoop();
    if let Some(first) = popups.first() {
        window.setInitialFirstResponder(Some(first));
    }
    window.center();
    Controls {
        window,
        popups,
        status_icons,
    }
}
