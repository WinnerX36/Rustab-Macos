//! Stored options and the Settings window.

use std::cell::Cell;
use std::io::Read;

use dispatch2::DispatchQueue;
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{AnyThread, MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityAnnouncementKey,
    NSAccessibilityAnnouncementRequestedNotification, NSAccessibilityPostNotificationWithUserInfo,
    NSAlert, NSAlertSecondButtonReturn, NSApplication, NSBackingStoreType, NSBorderType, NSBox,
    NSBoxType, NSButton, NSColor, NSControlStateValueOff, NSControlStateValueOn, NSEvent, NSFont,
    NSModalResponseOK, NSOpenPanel, NSOpenSavePanelDelegate, NSPanel, NSPopUpButton, NSSavePanel,
    NSScrollView, NSTabView, NSTabViewItem, NSTextAlignment, NSTextField, NSTextView,
    NSTrackingArea, NSTrackingAreaOptions, NSUserInterfaceItemIdentification, NSView, NSWindow,
    NSWindowCollectionBehavior, NSWindowOcclusionState, NSWindowOrderingMode, NSWindowStyleMask,
};
use objc2_core_foundation::CFBoolean;
use objc2_foundation::{
    NSArray, NSBundle, NSData, NSDictionary, NSLocale, NSNumber, NSPoint, NSPropertyListFormat,
    NSPropertyListReadOptions, NSPropertyListSerialization, NSRect, NSSize, NSString, NSURL,
    NSUserDefaults,
};
use objc2_service_management::{SMAppService, SMAppServiceStatus};

use crate::demo::Demo;
use crate::hotkey::{Config, Release, Set};
use crate::keys::{self, ACTIONS, Bindings, Shortcut};
use crate::listing::{
    self, Apps, FullScreen, Hidden, Minimized, MovePointer, Order, Rules, Screens, Spaces,
    Windowless,
};
use crate::panel::{
    Delay, Gesture, Language, MenuIcon, ShowOn, Size, Style, Theme, TitleText, Truncation, rect,
};
use crate::{MenuTarget, tr};

const STYLE_KEY: &str = "style";
const SIZE_KEY: &str = "size";
const THEME_KEY: &str = "theme";
const TITLE_KEY: &str = "titleText";
const TRUNCATION_KEY: &str = "truncation";
const STATUS_KEY: &str = "statusIcons";
const SHOW_ON_KEY: &str = "showOn";
const DELAY_KEY: &str = "delay";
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
/// One line per shortcut set: `shortcut,release,apps,spaces,screens`.
const SETS_KEY: &str = "sets";
const DISABLED_KEY: &str = "disabledApps";
const SESSION_KEYS_KEY: &str = "sessionKeys";
const MOVE_POINTER_KEY: &str = "movePointer";
const GESTURE_KEY: &str = "gesture";
const MAX_SETS: usize = 9;
const KEY_ESCAPE: u16 = 53;
const KEY_BACKSPACE: u16 = 51;
/// (label, key, default) of the checkboxes on the keys tab; the tag is the index.
const TOGGLES: [((&str, &str), &str, bool); 6] = [
    (
        ("ปุ่มลูกศรเลื่อนตัวเลือก", "Arrow keys move the selection"),
        "arrows",
        true,
    ),
    (
        (
            "ปุ่ม H J K L แบบ vim (H จะไม่ซ่อนแอป)",
            "Vim keys H J K L (H won't hide)",
        ),
        "vim",
        false,
    ),
    (
        (
            "ปุ่มคำสั่งหน้าต่าง, Return, Space",
            "Window action keys, Return, Space",
        ),
        "actionKeys",
        true,
    ),
    (("ปุ่มค้นหา", "Search key"), "searchKey", true),
    (("ชี้เมาส์เพื่อเลือก", "Hover to select"), "mouseHover", false),
    (("คลิกเมาส์เพื่อสลับ", "Click to switch"), "mouseClick", true),
];
/// More checkboxes: (label, key, default), in the order of `Options::load`. The first is on the
/// display tab, as are `DISPLAY_FLAGS..=HAPTICS_FLAG`; `BACKGROUND_FLAG` is on the general tab, the
/// rest on the look tab.
const FLAGS: [((&str, &str), &str, bool); 11] = [
    (("ค่อย ๆ จางเมื่อปิด", "Fade out on close"), "fadeOut", false),
    (("เลข Space", "Space number"), "spaceNumbers", true),
    (("ไอคอนเต็มจอ", "Full-screen icon"), "fullScreenIcon", true),
    (("ไอคอนแอปที่ซ่อน", "Hidden app icon"), "hiddenIcon", true),
    (
        ("ไอคอนแอปไม่มีหน้าต่าง", "No-window app icon"),
        "windowlessIcon",
        true,
    ),
    (
        ("ป้ายแจ้งเตือนจาก Dock", "Dock notification badges"),
        "appBadges",
        true,
    ),
    (
        ("ปุ่มบนรายการเมื่อชี้เมาส์", "Buttons on hovered window"),
        "tileButtons",
        true,
    ),
    (
        ("ดูตัวอย่างหน้าต่างที่เลือก", "Preview the selected window"),
        "preview",
        false,
    ),
    (
        ("ค่อยๆ แสดงตัวอย่าง", "Fade in the preview"),
        "previewFade",
        true,
    ),
    (
        ("สั่นตอบสนองเมื่อปัด", "Haptic feedback on swipe"),
        "haptics",
        false,
    ),
    (
        (
            "จับภาพเบื้องหลัง (ใช้พลังงานมากขึ้น)",
            "Capture in background (uses more power)",
        ),
        "backgroundCapture",
        false,
    ),
];
/// The flag of the General tab, last in `FLAGS`.
const BACKGROUND_FLAG: usize = 10;
const HAPTICS_FLAG: usize = 9;
/// Where the flags of the display tab start again in `FLAGS`.
const DISPLAY_FLAGS: usize = 7;
/// Popup tags on the keys tab.
const SET_TAG: usize = 100;
fn general() -> &'static str {
    tr("ตามแท็บหน้าต่าง", "As in Windows tab")
}
fn record_prompt() -> &'static str {
    tr("กดปุ่มที่ต้องการ…", "Press a key…")
}
/// Popups on the first tab, then on the second; the rest of `rows` are on the display tab.
const LOOK_ROWS: usize = 5;
const LIST_ROWS: usize = 8;
const DISPLAY_ROWS: usize = 3;
/// The trackpad popup, also on the display tab.
const GESTURE_ROWS: usize = 1;
const MENU_ICON_KEY: &str = "menuIcon";
const LANGUAGE_KEY: &str = "language";
/// Far above any real settings file.
const MAX_IMPORT: usize = 1 << 20;

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Text,
    Bool,
}

/// Every stored option: what export, import and reset cover.
const KEYS: [(&str, Kind); 42] = {
    use Kind::{Bool, Text};
    [
        (STYLE_KEY, Text),
        (SIZE_KEY, Text),
        (THEME_KEY, Text),
        (TITLE_KEY, Text),
        (TRUNCATION_KEY, Text),
        (STATUS_KEY, Bool),
        (SHOW_ON_KEY, Text),
        (DELAY_KEY, Text),
        (APPS_KEY, Text),
        (SPACES_KEY, Text),
        (SCREENS_KEY, Text),
        (MINIMIZED_KEY, Text),
        (HIDDEN_KEY, Text),
        (FULL_SCREEN_KEY, Text),
        (WINDOWLESS_KEY, Text),
        (ORDER_KEY, Text),
        (ONE_PER_APP_KEY, Bool),
        (EXCEPTIONS_KEY, Text),
        (SETS_KEY, Text),
        (DISABLED_KEY, Text),
        (SESSION_KEYS_KEY, Text),
        (MOVE_POINTER_KEY, Text),
        (GESTURE_KEY, Text),
        (MENU_ICON_KEY, Text),
        (LANGUAGE_KEY, Text),
        (TOGGLES[0].1, Bool),
        (TOGGLES[1].1, Bool),
        (TOGGLES[2].1, Bool),
        (TOGGLES[3].1, Bool),
        (TOGGLES[4].1, Bool),
        (TOGGLES[5].1, Bool),
        (FLAGS[0].1, Bool),
        (FLAGS[1].1, Bool),
        (FLAGS[2].1, Bool),
        (FLAGS[3].1, Bool),
        (FLAGS[4].1, Bool),
        (FLAGS[5].1, Bool),
        (FLAGS[6].1, Bool),
        (FLAGS[7].1, Bool),
        (FLAGS[8].1, Bool),
        (FLAGS[9].1, Bool),
        (FLAGS[10].1, Bool),
    ]
};

#[cfg(test)]
pub(crate) fn keys() -> Vec<&'static str> {
    KEYS.iter().map(|(key, _)| *key).collect()
}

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

fn flag(key: &str, default: bool) -> bool {
    // boolForKey would read a missing key as off.
    NSUserDefaults::standardUserDefaults()
        .objectForKey(&NSString::from_str(key))
        .and_then(|value| value.downcast::<NSNumber>().ok())
        .map_or(default, |value| value.boolValue())
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct SetPref {
    shortcut: Shortcut,
    release: Release,
    /// None follows the general setting.
    apps: Option<Apps>,
    spaces: Option<Spaces>,
    screens: Option<Screens>,
}

impl SetPref {
    fn new(shortcut: Shortcut) -> SetPref {
        SetPref {
            shortcut,
            release: Release::Switch,
            apps: None,
            spaces: None,
            screens: None,
        }
    }
}

/// Why `shortcut` cannot be set number `index`.
fn refusal(sets: &[SetPref], index: usize, shortcut: Shortcut) -> Option<&'static str> {
    let hold = shortcut.hold;
    if !(hold.command || hold.option || hold.control) || shortcut.key == KEY_ESCAPE {
        Some(tr("ต้องมี ⌘ ⌥ หรือ ⌃ ร่วมด้วย", "Needs ⌘, ⌥ or ⌃"))
    } else if sets
        .iter()
        .enumerate()
        .any(|(other, set)| other != index && set.shortcut == shortcut)
    {
        Some(tr("ปุ่มลัดนี้ซ้ำกับชุดอื่น", "Another set uses this shortcut"))
    } else {
        None
    }
}

/// Unusable and repeated lines are dropped; with none left, ⌘Tab.
fn parse_sets(text: &str) -> Vec<SetPref> {
    let mut sets = Vec::new();
    for line in text.lines() {
        let mut fields = line.split(',');
        let Some(shortcut) = fields.next().and_then(Shortcut::from_text) else {
            continue;
        };
        if sets.len() == MAX_SETS || refusal(&sets, sets.len(), shortcut).is_some() {
            continue;
        }
        let mut set = SetPref::new(shortcut);
        set.release = match fields.next() {
            Some("stay") => Release::Stay,
            Some("search") => Release::Search,
            _ => Release::Switch,
        };
        let mut field = || fields.next();
        let name = field();
        set.apps = Apps::ALL.iter().copied().find(|v| name == Some(v.name()));
        let name = field();
        set.spaces = Spaces::ALL.iter().copied().find(|v| name == Some(v.name()));
        let name = field();
        set.screens = Screens::ALL
            .iter()
            .copied()
            .find(|v| name == Some(v.name()));
        sets.push(set);
    }
    if sets.is_empty() {
        sets.extend(Config::DEFAULT.sets[0].map(|set| SetPref::new(set.shortcut)));
    }
    sets
}

fn sets_text(sets: &[SetPref]) -> String {
    let line = |set: &SetPref| {
        format!(
            "{},{},{},{},{}\n",
            set.shortcut.to_text(),
            match set.release {
                Release::Switch => "switch",
                Release::Stay => "stay",
                Release::Search => "search",
            },
            set.apps.map_or("", Apps::name),
            set.spaces.map_or("", Spaces::name),
            set.screens.map_or("", Screens::name),
        )
    };
    sets.iter().map(line).collect()
}

fn sets() -> Vec<SetPref> {
    parse_sets(&string(SETS_KEY).unwrap_or_default())
}

/// The general rules with the set's own window filters.
pub(crate) fn rules_for(index: usize) -> Rules {
    let mut rules = rules();
    if let Some(set) = sets().get(index) {
        rules.apps = set.apps.unwrap_or(rules.apps);
        rules.spaces = set.spaces.unwrap_or(rules.spaces);
        rules.screens = set.screens.unwrap_or(rules.screens);
    }
    rules
}

/// What the keyboard engine needs.
pub(crate) fn config() -> Config {
    let mut config = Config::DEFAULT;
    config.sets = [None; MAX_SETS];
    for (slot, set) in config.sets.iter_mut().zip(sets()) {
        *slot = Some(Set {
            shortcut: set.shortcut,
            release: set.release,
        });
    }
    let [arrows, vim, actions, search, ..] = TOGGLES.map(|(_, key, default)| flag(key, default));
    (config.arrows, config.vim, config.actions) = (arrows, vim, actions);
    config.search = search;
    config.keys = session_keys();
    config
}

fn session_keys() -> Bindings {
    keys::bindings_from_text(&string(SESSION_KEYS_KEY).unwrap_or_default())
}

pub(crate) fn move_pointer() -> MovePointer {
    MovePointer::from_name(string(MOVE_POINTER_KEY).as_deref())
}

/// (hover selects, click switches)
pub(crate) fn mouse() -> (bool, bool) {
    let [.., hover, click] = TOGGLES.map(|(_, key, default)| flag(key, default));
    (hover, click)
}

pub(crate) fn gesture() -> Gesture {
    Gesture::from_name(string(GESTURE_KEY).as_deref())
}

pub(crate) fn haptics() -> bool {
    let (_, key, default) = FLAGS[HAPTICS_FLAG];
    flag(key, default)
}

pub(crate) fn disabled_apps() -> String {
    string(DISABLED_KEY).unwrap_or_default()
}

/// The first set's shortcut, as shown in the menu.
pub(crate) fn first_label(mtm: MainThreadMarker) -> String {
    sets()[0].shortcut.label(mtm)
}

#[derive(Clone, Copy)]
pub(crate) struct Options {
    pub(crate) style: Style,
    pub(crate) size: Size,
    pub(crate) theme: Theme,
    pub(crate) title_text: TitleText,
    pub(crate) truncation: Truncation,
    pub(crate) status_icons: bool,
    pub(crate) show_on: ShowOn,
    pub(crate) delay: Delay,
    pub(crate) move_pointer: MovePointer,
    pub(crate) fade_out: bool,
    pub(crate) space_numbers: bool,
    pub(crate) full_screen_icon: bool,
    pub(crate) hidden_icon: bool,
    pub(crate) windowless_icon: bool,
    pub(crate) app_badges: bool,
    pub(crate) tile_buttons: bool,
    pub(crate) preview: bool,
    pub(crate) preview_fade: bool,
    pub(crate) background_capture: bool,
}

impl Options {
    /// Whether an icon needs the Space query.
    pub(crate) fn wants_spaces(&self) -> bool {
        self.status_icons && (self.space_numbers || self.full_screen_icon)
    }

    pub(crate) fn load() -> Options {
        let [
            fade_out,
            space_numbers,
            full_screen_icon,
            hidden_icon,
            windowless_icon,
            app_badges,
            tile_buttons,
            preview,
            preview_fade,
            _,
            background_capture,
        ] = FLAGS.map(|(_, key, default)| flag(key, default));
        Options {
            show_on: ShowOn::from_name(string(SHOW_ON_KEY).as_deref()),
            delay: Delay::from_name(string(DELAY_KEY).as_deref()),
            move_pointer: move_pointer(),
            fade_out,
            space_numbers,
            full_screen_icon,
            hidden_icon,
            windowless_icon,
            app_badges,
            tile_buttons,
            preview,
            preview_fade,
            background_capture,
            style: Style::from_name(string(STYLE_KEY).as_deref()),
            size: Size::from_name(string(SIZE_KEY).as_deref()),
            theme: Theme::from_name(string(THEME_KEY).as_deref()),
            title_text: TitleText::from_name(string(TITLE_KEY).as_deref()),
            truncation: Truncation::from_name(string(TRUNCATION_KEY).as_deref()),
            status_icons: flag(STATUS_KEY, true),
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

fn rows(options: Options, rules: &Rules) -> [Row; 19] {
    macro_rules! row {
        ($label:expr, $key:ident, $kind:ident, $value:expr) => {
            Row {
                label: $label,
                key: $key,
                choices: $kind::ALL.iter().map(|v| (v.name(), v.label())).collect(),
                current: $kind::ALL.iter().position(|v| *v == $value).unwrap_or(0),
            }
        };
    }
    [
        row!(tr("แบบ", "Style"), STYLE_KEY, Style, options.style),
        row!(tr("ขนาด", "Size"), SIZE_KEY, Size, options.size),
        row!(tr("ธีม", "Theme"), THEME_KEY, Theme, options.theme),
        row!(
            tr("ชื่อที่แสดง", "Title shows"),
            TITLE_KEY,
            TitleText,
            options.title_text
        ),
        row!(
            tr("ตัดชื่อยาว", "Truncate"),
            TRUNCATION_KEY,
            Truncation,
            options.truncation
        ),
        row!(tr("แอป", "Apps"), APPS_KEY, Apps, rules.apps),
        row!("Space", SPACES_KEY, Spaces, rules.spaces),
        row!(tr("จอ", "Screens"), SCREENS_KEY, Screens, rules.screens),
        row!(
            tr("หน้าต่างที่ย่อ", "Minimized"),
            MINIMIZED_KEY,
            Minimized,
            rules.minimized
        ),
        row!(
            tr("แอปที่ซ่อน", "Hidden apps"),
            HIDDEN_KEY,
            Hidden,
            rules.hidden
        ),
        row!(
            tr("เต็มจอ", "Full screen"),
            FULL_SCREEN_KEY,
            FullScreen,
            rules.full_screen
        ),
        row!(
            tr("แอปไม่มีหน้าต่าง", "No-window apps"),
            WINDOWLESS_KEY,
            Windowless,
            rules.windowless
        ),
        row!(tr("เรียงตาม", "Sort by"), ORDER_KEY, Order, rules.order),
        row!(tr("แสดงที่", "Show on"), SHOW_ON_KEY, ShowOn, options.show_on),
        row!(
            tr("หน่วงก่อนแสดง", "Show delay"),
            DELAY_KEY,
            Delay,
            options.delay
        ),
        row!(
            tr("ย้ายตัวชี้เมาส์", "Move pointer"),
            MOVE_POINTER_KEY,
            MovePointer,
            options.move_pointer
        ),
        row!(
            tr("ปัดแทร็กแพด", "Trackpad swipe"),
            GESTURE_KEY,
            Gesture,
            gesture()
        ),
        row!(
            tr("ไอคอนแถบเมนู", "Menu bar icon"),
            MENU_ICON_KEY,
            MenuIcon,
            menu_icon()
        ),
        row!(tr("ภาษา", "Language"), LANGUAGE_KEY, Language, language()),
    ]
}

struct Controls {
    window: Retained<NSPanel>,
    tabs: Retained<NSTabView>,
    login: Retained<NSButton>,
    login_hint: Retained<NSTextField>,
    popups: Vec<Retained<NSPopUpButton>>,
    status_icons: Retained<NSButton>,
    /// In the order of `FLAGS`.
    flags: Vec<Retained<NSButton>>,
    one_per_app: Retained<NSButton>,
    exceptions: Retained<NSTextView>,
    /// Set, release action, apps, Spaces, screens.
    set_popups: Vec<Retained<NSPopUpButton>>,
    record: Retained<NSButton>,
    add_set: Retained<NSButton>,
    remove_set: Retained<NSButton>,
    message: Retained<NSTextField>,
    /// In the order of `ACTIONS`, and the message of their tab.
    key_buttons: Vec<Retained<NSButton>>,
    key_message: Retained<NSTextField>,
    toggles: Vec<Retained<NSButton>>,
    disabled: Retained<NSTextView>,
}

thread_local! {
    // Moved out while in use, so nothing is borrowed across AppKit calls.
    static CONTROLS: Cell<Option<Controls>> = const { Cell::new(None) };
    /// The set shown on the keys tab.
    static SHOWN: Cell<usize> = const { Cell::new(0) };
    static RECORDING: Cell<Option<Recording>> = const { Cell::new(None) };
}

#[derive(Clone, Copy)]
enum Recording {
    /// A set's shortcut; one past the last for a new one.
    Set(usize),
    /// An action of the open switcher.
    Key(usize),
}

/// The animated preview above the tabs and the row it follows. Its own cell, so that it stays
/// reachable from delegate calls made while `CONTROLS` is in use.
struct Preview {
    demo: Demo,
    tabs: Retained<NSTabView>,
    /// The highlight behind the row.
    mark: Retained<NSBox>,
    key: String,
    /// Addresses of the row's control and of the first responder last seen.
    row: usize,
    focus: usize,
    /// A tab was just shown: focus that AppKit moves on its own is not the user's.
    settling: bool,
    occluded: bool,
}

thread_local! {
    static PREVIEW: Cell<Option<Preview>> = const { Cell::new(None) };
}

fn with_preview(action: impl FnOnce(&mut Preview)) {
    if let Some(mut preview) = PREVIEW.take() {
        action(&mut preview);
        PREVIEW.set(Some(preview));
    }
}

fn address<T>(object: &T) -> usize {
    std::ptr::from_ref(object) as usize
}

fn first_responder(window: &NSWindow) -> usize {
    window.firstResponder().map_or(0, |view| address(&*view))
}

fn identify(view: &NSView, key: &str) {
    view.setIdentifier(Some(&NSString::from_str(key)));
}

/// The stored value of `key`, or its default; empty or "false" for keys without one.
fn value(key: &str) -> String {
    let row = rows(Options::load(), &rules())
        .into_iter()
        .find(|row| row.key == key);
    if let Some(row) = row {
        return row.choices[row.current].0.to_string();
    }
    let default = TOGGLES
        .iter()
        .chain(&FLAGS)
        .find(|(_, other, _)| *other == key)
        .map_or(key == STATUS_KEY, |&(_, _, default)| default);
    flag(key, default).to_string()
}

impl Preview {
    /// Whether `window` is the Settings window, not a file panel that shares its delegate.
    fn owns(&self, window: &NSWindow) -> bool {
        self.tabs
            .window()
            .is_some_and(|own| address(&*own) == address(window))
    }

    /// Animates only in a window that can be seen.
    fn play(&mut self) {
        let shown = self.tabs.window().is_some_and(|window| window.isVisible());
        if shown && !self.occluded && !self.key.is_empty() {
            self.demo.show(&self.key, &value(&self.key));
        }
    }
}

/// Shows the option of `view`, a control of the selected tab, and marks its row.
pub(crate) fn preview(view: &NSView) {
    // A list's text view stands for the scroll view that sits in the tab.
    let scroll = view.enclosingScrollView();
    let view: &NSView = match &scroll {
        Some(scroll) => scroll,
        None => view,
    };
    let Some(key) = view.identifier() else {
        return;
    };
    // SAFETY: the superview is only used here, while it holds `view`.
    let Some(tab) = (unsafe { view.superview() }) else {
        return;
    };
    with_preview(|preview| {
        let frame = view.frame();
        let width = tab.frame().size.width - 8.0;
        let row = rect(4.0, frame.origin.y, width, frame.size.height);
        preview.mark.setFrame(row);
        tab.addSubview_positioned_relativeTo(&preview.mark, NSWindowOrderingMode::Below, None);
        preview.key = key.to_string();
        preview.row = address(view);
        preview.focus = view.window().map_or(0, |window| first_responder(&window));
        preview.play();
    });
}

/// The same row again: its value may have changed, or the window is back.
fn replay() {
    with_preview(Preview::play);
}

/// The row of the selected tab under the pointer; leaving a row keeps it.
pub(crate) fn hover(event: &NSEvent) {
    let mtm = MainThreadMarker::new().expect("main thread");
    let mut found = None;
    with_preview(|preview| {
        let Some(tab) = preview
            .tabs
            .selectedTabViewItem()
            .and_then(|item| item.view(mtm))
        else {
            return;
        };
        let at = tab.convertPoint_fromView(event.locationInWindow(), None);
        if at.x < 0.0 || at.x > tab.frame().size.width {
            return;
        }
        found = tab.subviews().iter().find(|view| {
            let frame = view.frame();
            view.identifier().is_some()
                && (frame.origin.y..frame.origin.y + frame.size.height).contains(&at.y)
        });
        found = found.take().filter(|view| address(&**view) != preview.row);
    });
    if let Some(view) = found {
        preview(&view);
    }
}

/// Keyboard focus shows its option too.
pub(crate) fn focus_changed(window: &NSWindow) {
    let responder = window.firstResponder();
    let mut changed = false;
    with_preview(|preview| {
        if !preview.owns(window) {
            return;
        }
        let now = first_responder(window);
        changed = !preview.settling && preview.focus != now;
        preview.focus = now;
        // AppKit has placed the focus once the window is key and has updated.
        preview.settling &= !window.isKeyWindow();
    });
    if changed
        && let Some(view) = responder.and_then(|responder| responder.downcast::<NSView>().ok())
    {
        preview(&view);
    }
}

/// A tab shows its first option.
pub(crate) fn preview_tab(item: &NSTabViewItem) {
    let mtm = MainThreadMarker::new().expect("main thread");
    if let Some(view) = item.initialFirstResponder(mtm) {
        preview(&view);
        with_preview(|preview| preview.settling = true);
    }
}

/// Nothing animates while the window is closed or covered.
pub(crate) fn occlusion_changed(window: &NSWindow) {
    let visible = window
        .occlusionState()
        .contains(NSWindowOcclusionState::Visible);
    with_preview(|preview| {
        if !preview.owns(window) {
            return;
        }
        preview.occluded = !visible;
        if visible {
            preview.play();
        } else {
            preview.demo.stop();
        }
    });
}

pub(crate) fn closed(window: &NSWindow) {
    with_preview(|preview| {
        if preview.owns(window) {
            preview.demo.stop();
        }
    });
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
        replay();
    }
}

pub(crate) fn set_choice(popup: &NSPopUpButton) {
    preview(popup);
    let index = |value: isize| usize::try_from(value).ok();
    let tag = usize::try_from(popup.tag()).unwrap_or(0);
    if tag >= SET_TAG {
        let choice = index(popup.indexOfSelectedItem()).unwrap_or(0);
        return choose_for_set(tag - SET_TAG, choice);
    }
    let rows = rows(Options::load(), &rules());
    let Some(row) = index(popup.tag()).and_then(|row| rows.get(row)) else {
        return;
    };
    let choice = index(popup.indexOfSelectedItem()).and_then(|choice| row.choices.get(choice));
    if let Some((value, _)) = choice {
        store(row.key, value);
        replay();
        match row.key {
            MENU_ICON_KEY => crate::apply_icon(),
            LANGUAGE_KEY => apply(),
            GESTURE_KEY => crate::gesture::configure(),
            _ => {}
        }
    }
}

pub(crate) fn set_status_icons(checkbox: &NSButton) {
    NSUserDefaults::standardUserDefaults().setBool_forKey(
        checkbox.state() == NSControlStateValueOn,
        &NSString::from_str(STATUS_KEY),
    );
    preview(checkbox);
}

pub(crate) fn set_flag(checkbox: &NSButton) {
    let index = usize::try_from(checkbox.tag()).ok();
    if let Some(&(_, key, _)) = index.and_then(|index| FLAGS.get(index)) {
        NSUserDefaults::standardUserDefaults().setBool_forKey(
            checkbox.state() == NSControlStateValueOn,
            &NSString::from_str(key),
        );
        if index == Some(BACKGROUND_FLAG) {
            crate::capture::configure();
        }
    }
    preview(checkbox);
}

pub(crate) fn set_one_per_app(checkbox: &NSButton) {
    NSUserDefaults::standardUserDefaults().setBool_forKey(
        checkbox.state() == NSControlStateValueOn,
        &NSString::from_str(ONE_PER_APP_KEY),
    );
    preview(checkbox);
}

fn with_controls(action: impl FnOnce(&Controls)) {
    if let Some(controls) = CONTROLS.take() {
        action(&controls);
        CONTROLS.set(Some(controls));
    }
}

/// Stores the text views' content; called on every change.
pub(crate) fn save_lists() {
    let mut texts = None;
    with_controls(|controls| {
        texts = Some((
            controls.exceptions.string().to_string(),
            controls.disabled.string().to_string(),
        ));
    });
    if let Some((exceptions, disabled)) = texts {
        store(EXCEPTIONS_KEY, &exceptions);
        store(DISABLED_KEY, &disabled);
        crate::refresh_blocked();
    }
}

fn refresh_controls() {
    with_controls(refresh);
}

fn say(text: &str) {
    with_controls(|controls| {
        let text = NSString::from_str(text);
        controls.message.setStringValue(&text);
        controls.key_message.setStringValue(&text);
        if text.is_empty() {
            return;
        }
        // VoiceOver does not read a label that changes by itself.
        // SAFETY: the key takes a string and the window is a valid accessibility element.
        unsafe {
            let info = NSDictionary::<NSString, AnyObject>::from_slices(
                &[NSAccessibilityAnnouncementKey],
                &[&text],
            );
            NSAccessibilityPostNotificationWithUserInfo(
                &controls.window,
                NSAccessibilityAnnouncementRequestedNotification,
                Some(&info),
            );
        }
    });
}

fn store_sets(sets: &[SetPref]) {
    store(SETS_KEY, &sets_text(sets));
    crate::hotkey::set_config(config());
}

/// `popup` is the position in `Controls::set_popups`.
fn choose_for_set(popup: usize, choice: usize) {
    stop_recording();
    say("");
    let mut sets = sets();
    if popup == 0 {
        SHOWN.set(choice);
    } else if let Some(set) = sets.get_mut(SHOWN.get()) {
        // Choice 0 of a filter follows the general setting.
        let filter = choice.checked_sub(1);
        match popup {
            1 => {
                set.release = match choice {
                    1 => Release::Stay,
                    2 => Release::Search,
                    _ => Release::Switch,
                };
            }
            2 => set.apps = filter.and_then(|at| Apps::ALL.get(at).copied()),
            3 => set.spaces = filter.and_then(|at| Spaces::ALL.get(at).copied()),
            _ => set.screens = filter.and_then(|at| Screens::ALL.get(at).copied()),
        }
        store_sets(&sets);
    }
    refresh_controls();
}

fn record(recording: Recording) {
    if !crate::hotkey::tap_running() {
        return say(tr(
            "บันทึกไม่ได้: ตรวจสิทธิ์ Accessibility",
            "Can't record: check Accessibility",
        ));
    }
    say(match recording {
        Recording::Set(_) => tr("กด Esc เพื่อยกเลิก", "Press Esc to cancel"),
        Recording::Key(_) => tr("Esc ยกเลิก · ⌫ ลบปุ่ม", "Esc cancels · ⌫ clears"),
    });
    RECORDING.set(Some(recording));
    crate::hotkey::start_recording();
    refresh_controls();
}

pub(crate) fn record_shown() {
    record(Recording::Set(SHOWN.get()));
}

pub(crate) fn record_key(button: &NSButton) {
    if let Ok(action) = usize::try_from(button.tag()) {
        record(Recording::Key(action));
    }
}

pub(crate) fn add_set() {
    let len = sets().len();
    if len < MAX_SETS {
        record(Recording::Set(len));
    }
}

pub(crate) fn remove_set() {
    stop_recording();
    say("");
    let mut sets = sets();
    if sets.len() > 1 && SHOWN.get() < sets.len() {
        sets.remove(SHOWN.get());
        SHOWN.set(SHOWN.get().min(sets.len() - 1));
        store_sets(&sets);
    }
    refresh_controls();
}

pub(crate) fn recorded(shortcut: Shortcut) {
    let index = match RECORDING.take() {
        Some(Recording::Set(index)) => index,
        Some(Recording::Key(action)) => return recorded_key(action, shortcut),
        None => return,
    };
    let mut sets = sets();
    if let Some(refusal) = refusal(&sets, index, shortcut) {
        say(refusal);
    } else {
        say("");
        match sets.get_mut(index) {
            Some(set) => set.shortcut = shortcut,
            None => sets.push(SetPref::new(shortcut)),
        }
        SHOWN.set(index.min(sets.len() - 1));
        store_sets(&sets);
    }
    refresh_controls();
}

/// Backspace leaves the action without a key.
fn recorded_key(action: usize, key: Shortcut) {
    let hold = key.hold;
    let clear = key.key == KEY_BACKSPACE && !(hold.command || hold.option || hold.control);
    if clear || keys::bindable(key) {
        say("");
        let mut bindings = session_keys();
        keys::assign(&mut bindings, action, (!clear).then_some(key));
        store(SESSION_KEYS_KEY, &keys::bindings_text(&bindings));
        crate::hotkey::set_config(config());
    } else {
        say(tr(
            "ใช้ปุ่มเดี่ยวหรือร่วมกับ ⇧ เท่านั้น (ยกเว้น Return, Space)",
            "A single key or with ⇧ only (not Return, Space)",
        ));
    }
    refresh_controls();
}

/// Also what Esc, closing the window and leaving it do.
pub(crate) fn stop_recording() {
    if RECORDING.take().is_some() {
        crate::hotkey::stop_recording();
        say("");
        refresh_controls();
    }
}

pub(crate) fn set_toggle(checkbox: &NSButton) {
    let index = usize::try_from(checkbox.tag()).ok();
    if let Some(&(_, key, _)) = index.and_then(|index| TOGGLES.get(index)) {
        NSUserDefaults::standardUserDefaults().setBool_forKey(
            checkbox.state() == NSControlStateValueOn,
            &NSString::from_str(key),
        );
        crate::hotkey::set_config(config());
    }
    preview(checkbox);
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
pub(crate) fn add_apps(delegate: &ProtocolObject<dyn NSOpenSavePanelDelegate>, disabled: bool) {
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
        let view = if disabled {
            &controls.disabled
        } else {
            &controls.exceptions
        };
        let text = listing::add_apps(&view.string().to_string(), &ids);
        view.setString(&NSString::from_str(&text));
    });
    save_lists();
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
    for (checkbox, (_, key, default)) in controls.flags.iter().zip(FLAGS) {
        checkbox.setState(state(flag(key, default)));
    }
    controls.one_per_app.setState(state(rules.one_per_app));
    // Setting the same text would still move the cursor.
    for (view, text) in [
        (&controls.exceptions, rules.exceptions),
        (&controls.disabled, disabled_apps()),
    ] {
        if view.string().to_string() != text {
            view.setString(&NSString::from_str(&text));
        }
    }
    for (checkbox, (_, key, default)) in controls.toggles.iter().zip(TOGGLES) {
        checkbox.setState(state(flag(key, default)));
    }
    refresh_sets(controls);
    refresh_login(controls);
}

/// The real state, which may differ from what was clicked.
fn refresh_login(controls: &Controls) {
    // SAFETY: mainAppService and status have no preconditions.
    let status = unsafe { SMAppService::mainAppService().status() };
    let enabled = status == SMAppServiceStatus::Enabled;
    controls.login.setState(if enabled {
        NSControlStateValueOn
    } else {
        NSControlStateValueOff
    });
    let hint = if status == SMAppServiceStatus::RequiresApproval {
        tr(
            "รออนุมัติใน System Settings > Login Items",
            "Needs approval in System Settings > Login Items",
        )
    } else {
        ""
    };
    controls
        .login_hint
        .setStringValue(&NSString::from_str(hint));
}

pub(crate) fn login_changed() {
    with_controls(refresh_login);
}

pub(crate) fn menu_icon() -> MenuIcon {
    MenuIcon::from_name(string(MENU_ICON_KEY).as_deref())
}

fn language() -> Language {
    Language::from_name(string(LANGUAGE_KEY).as_deref())
}

/// `preferred` is the user's preferred languages, such as "en-TH". System is Thai if any of them
/// is Thai or the first one's region is Thailand.
fn is_thai(language: Language, preferred: &[impl AsRef<str>]) -> bool {
    match language {
        Language::Thai => true,
        Language::English => false,
        Language::System => {
            preferred
                .iter()
                .any(|name| name.as_ref().split('-').next() == Some("th"))
                || preferred
                    .first()
                    .is_some_and(|name| name.as_ref().split('-').skip(1).any(|part| part == "TH"))
        }
    }
}

/// Reads the language into what `tr` uses.
pub(crate) fn load_language() {
    let preferred: Vec<String> = NSLocale::preferredLanguages()
        .iter()
        .map(|name| name.to_string())
        .collect();
    crate::set_thai(is_thai(language(), &preferred));
}

/// After many options changed at once: every live consumer reads them again.
fn apply() {
    load_language();
    crate::hotkey::set_config(config());
    crate::refresh_blocked();
    crate::apply_icon();
    crate::capture::configure();
    crate::gesture::configure();
    // Later: the caller is usually an action of the window that goes.
    DispatchQueue::main().exec_async(|| autoreleasepool(|_| rebuild()));
}

/// Builds the window again, in the same place and on the same tab.
fn rebuild() {
    let Some(old) = CONTROLS.take() else {
        return;
    };
    if !old.window.isVisible() {
        return;
    }
    let origin = old.window.frame().origin;
    let mut key = String::new();
    with_preview(|preview| key.clone_from(&preview.key));
    let tab = old
        .tabs
        .selectedTabViewItem()
        .map_or(0, |item| old.tabs.indexOfTabViewItem(&item));
    old.window.close();
    drop(old);
    SHOWN.set(0);
    let Some(target) = crate::target() else {
        return;
    };
    open(&target);
    with_controls(|controls| {
        controls.tabs.selectTabViewItemAtIndex(tab);
        controls.window.setFrameOrigin(origin);
    });
    // The same option as before, where the tab still has it.
    let mtm = MainThreadMarker::new().expect("main thread");
    let mut tab = None;
    with_controls(|controls| tab = controls.tabs.selectedTabViewItem());
    let row = tab.and_then(|item| item.view(mtm)).and_then(|tab| {
        let key = NSString::from_str(&key);
        let same = |view: &Retained<NSView>| view.identifier().is_some_and(|other| other == key);
        tab.subviews().iter().find(same)
    });
    if let Some(view) = row {
        preview(&view);
    }
}

#[derive(Debug, PartialEq)]
enum Value {
    Text(String),
    Bool(bool),
}

/// The known values of a settings file; unknown keys are skipped. An error changes nothing.
fn parse_settings(bytes: &[u8]) -> Result<Vec<(&'static str, Value)>, &'static str> {
    let unreadable = tr("อ่านไฟล์ตั้งค่าไม่ได้", "This is not a settings file");
    if bytes.len() > MAX_IMPORT {
        return Err(tr("ไฟล์ใหญ่เกินไป", "The file is too large"));
    }
    // SAFETY: a null format pointer is allowed.
    let list = unsafe {
        NSPropertyListSerialization::propertyListWithData_options_format_error(
            &NSData::with_bytes(bytes),
            NSPropertyListReadOptions::Immutable,
            std::ptr::null_mut(),
        )
    };
    let list = list
        .ok()
        .and_then(|list| list.downcast::<NSDictionary>().ok())
        .ok_or(unreadable)?;
    let mut values = Vec::new();
    for (key, kind) in KEYS {
        let Some(value) = list.objectForKey(&NSString::from_str(key)) else {
            continue;
        };
        let value = match kind {
            Kind::Text => value
                .downcast::<NSString>()
                .ok()
                .map(|text| Value::Text(text.to_string())),
            Kind::Bool => boolean(&value).map(Value::Bool),
        };
        let wrong = tr("ไฟล์มีค่าผิดชนิด", "The file has a value of the wrong type");
        values.push((key, value.ok_or(wrong)?));
    }
    // Some other program's file would otherwise reset everything.
    if values.is_empty() && list.count() > 0 {
        return Err(unreadable);
    }
    Ok(values)
}

/// A real boolean, not any number.
fn boolean(value: &AnyObject) -> Option<bool> {
    [true, false]
        .into_iter()
        .find(|&on| std::ptr::addr_eq(value, CFBoolean::new(on)))
}

/// A stored value as it goes into a file. A number stored for a boolean counts, as in `flag`.
fn exported(kind: Kind, value: Retained<AnyObject>) -> Option<Retained<AnyObject>> {
    match kind {
        Kind::Text => value.downcast_ref::<NSString>().is_some().then_some(value),
        Kind::Bool => {
            let on = value.downcast_ref::<NSNumber>()?.boolValue();
            Some(NSNumber::new_bool(on).into())
        }
    }
}

/// Stores `values`; every other known key goes back to its default.
fn replace_settings(values: &[(&str, Value)]) {
    let defaults = NSUserDefaults::standardUserDefaults();
    for (key, _) in KEYS {
        match values.iter().find(|(other, _)| *other == key) {
            Some((_, Value::Text(text))) => store(key, text),
            Some((_, Value::Bool(on))) => {
                defaults.setBool_forKey(*on, &NSString::from_str(key));
            }
            None => defaults.removeObjectForKey(&NSString::from_str(key)),
        }
    }
    SHOWN.set(0);
    apply();
}

fn alert(mtm: MainThreadMarker, title: &str, text: &str) -> Retained<NSAlert> {
    let alert = NSAlert::new(mtm);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(text));
    alert
}

// The modal panels below run from button actions, with `CONTROLS` in place.

pub(crate) fn export() {
    let mtm = MainThreadMarker::new().expect("main thread");
    stop_recording();
    let panel = NSSavePanel::savePanel(mtm);
    panel.setNameFieldStringValue(&NSString::from_str("rustab-settings.plist"));
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    let Some(path) = panel.URL().and_then(|url| url.path()) else {
        return;
    };
    let defaults = NSUserDefaults::standardUserDefaults();
    let mut names = Vec::new();
    let mut values: Vec<Retained<AnyObject>> = Vec::new();
    for (key, kind) in KEYS {
        let name = NSString::from_str(key);
        let value = defaults
            .objectForKey(&name)
            .and_then(|value| exported(kind, value));
        if let Some(value) = value {
            names.push(name);
            values.push(value);
        }
    }
    let names: Vec<&NSString> = names.iter().map(|name| &**name).collect();
    let values: Vec<&AnyObject> = values.iter().map(|value| &**value).collect();
    let list = NSDictionary::from_slices(&names, &values);
    // SAFETY: the dictionary holds only strings and booleans.
    let data = unsafe {
        NSPropertyListSerialization::dataWithPropertyList_format_options_error(
            &list,
            NSPropertyListFormat::XMLFormat_v1_0,
            0,
        )
    };
    let written = data.is_ok_and(|data| std::fs::write(path.to_string(), data.to_vec()).is_ok());
    if !written {
        alert(mtm, tr("ส่งออกไม่สำเร็จ", "Export failed"), "").runModal();
    }
}

pub(crate) fn import() {
    let mtm = MainThreadMarker::new().expect("main thread");
    stop_recording();
    let panel = NSOpenPanel::openPanel(mtm);
    if panel.runModal() != NSModalResponseOK {
        return;
    }
    let Some(path) = panel.URL().and_then(|url| url.path()) else {
        return;
    };
    let mut bytes = Vec::new();
    // One byte over the limit is enough to refuse it.
    let path = path.to_string();
    // Opening a FIFO would block the main thread.
    let read = std::fs::metadata(&path)
        .and_then(|data| {
            if data.is_file() {
                std::fs::File::open(&path)
            } else {
                Err(std::io::ErrorKind::InvalidInput.into())
            }
        })
        .and_then(|file| file.take(MAX_IMPORT as u64 + 1).read_to_end(&mut bytes));
    let parsed = match read {
        Ok(_) => parse_settings(&bytes),
        Err(_) => Err(tr("อ่านไฟล์ไม่ได้", "The file can't be read")),
    };
    match parsed {
        Ok(values) => replace_settings(&values),
        Err(why) => {
            alert(mtm, tr("นำเข้าไม่สำเร็จ", "Import failed"), why).runModal();
        }
    }
}

pub(crate) fn reset() {
    let mtm = MainThreadMarker::new().expect("main thread");
    stop_recording();
    let alert = alert(
        mtm,
        tr("รีเซ็ตการตั้งค่าทั้งหมด?", "Reset all settings?"),
        tr(
            "ปุ่มลัด ปุ่มคำสั่ง รายการแอปที่ยกเว้นและที่ปิดปุ่มลัด หน้าตา ภาษา และตัวเลือกอื่นทั้งหมดจะกลับเป็นค่าเริ่มต้น (การเปิดเองตอน login ไม่เปลี่ยน)",
            "Shortcuts, command keys, excluded and disabled app lists, appearance, language and all other options return to their defaults. Start at login is not changed.",
        ),
    );
    // Escape cancels in both languages; no button takes Return.
    let cancel = alert.addButtonWithTitle(&NSString::from_str(tr("ยกเลิก", "Cancel")));
    cancel.setKeyEquivalent(&NSString::from_str("\u{1b}"));
    let reset = alert.addButtonWithTitle(&NSString::from_str(tr("รีเซ็ต", "Reset")));
    reset.setKeyEquivalent(&NSString::from_str(""));
    if alert.runModal() == NSAlertSecondButtonReturn {
        replace_settings(&[]);
    }
}

fn refresh_sets(controls: &Controls) {
    let mtm = MainThreadMarker::new().expect("main thread");
    let sets = sets();
    let shown = SHOWN.get().min(sets.len() - 1);
    SHOWN.set(shown);
    let selector = &controls.set_popups[0];
    selector.removeAllItems();
    for (number, set) in (1..).zip(&sets) {
        let title = format!(
            "{} {number} · {}",
            tr("ชุดที่", "Set"),
            set.shortcut.label(mtm)
        );
        selector.addItemWithTitle(&NSString::from_str(&title));
    }
    let set = sets[shown];
    let position = |at: Option<usize>| at.map_or(0, |at| at + 1);
    let chosen = [
        shown,
        match set.release {
            Release::Switch => 0,
            Release::Stay => 1,
            Release::Search => 2,
        },
        position(Apps::ALL.iter().position(|&v| set.apps == Some(v))),
        position(Spaces::ALL.iter().position(|&v| set.spaces == Some(v))),
        position(Screens::ALL.iter().position(|&v| set.screens == Some(v))),
    ];
    for (popup, choice) in controls.set_popups.iter().zip(chosen) {
        popup.selectItemAtIndex(choice as isize);
    }
    let recording = RECORDING.get();
    for (action, (button, key)) in controls.key_buttons.iter().zip(session_keys()).enumerate() {
        let mut title = match key {
            _ if matches!(recording, Some(Recording::Key(at)) if at == action) => {
                record_prompt().to_string()
            }
            Some(key) => key.label(mtm),
            None => tr("ไม่มี", "None").to_string(),
        };
        // Esc always cancels.
        if ACTIONS[action].0 == "cancel" && title != record_prompt() {
            title = key.map_or_else(
                || "⎋".to_string(),
                |_| format!("{title} {} ⎋", tr("หรือ", "or")),
            );
        }
        button.setTitle(&NSString::from_str(&title));
    }
    let title = if matches!(recording, Some(Recording::Set(_))) {
        record_prompt().to_string()
    } else {
        set.shortcut.label(mtm)
    };
    controls.record.setTitle(&NSString::from_str(&title));
    controls.add_set.setEnabled(sets.len() < MAX_SETS);
    controls.remove_set.setEnabled(sets.len() > 1);
}

/// Shows the window with the stored values, creating it on first use.
pub(crate) fn open(target: &MenuTarget) {
    let mtm = MainThreadMarker::new().expect("main thread");
    let controls = CONTROLS.take().unwrap_or_else(|| create(target, mtm));
    refresh(&controls);
    let opening = !controls.window.isVisible();
    let tab = controls.tabs.selectedTabViewItem();
    // An accessory app is not active, so its window would open behind others.
    #[allow(deprecated)]
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    controls.window.makeKeyAndOrderFront(None);
    CONTROLS.set(Some(controls));
    match tab {
        Some(tab) if opening => {
            with_preview(|preview| preview.occluded = false);
            preview_tab(&tab);
        }
        _ => replay(),
    }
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
        y -= 27.0;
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
        identify(&popup, if row.key.is_empty() { "sets" } else { row.key });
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
    key: &str,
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
    identify(&button, key);
    view.addSubview(&button);
    button
}

fn button(
    key: &str,
    title: &str,
    action: Sel,
    frame: NSRect,
    view: &NSView,
    target: &AnyObject,
    mtm: MainThreadMarker,
) -> Retained<NSButton> {
    // SAFETY: the target implements the action for a button and lives as long as the app.
    let button = unsafe {
        NSButton::buttonWithTitle_target_action(
            &NSString::from_str(title),
            Some(target),
            Some(action),
            mtm,
        )
    };
    button.setFrame(frame);
    identify(&button, key);
    view.addSubview(&button);
    button
}

fn label(text: &str, y: f64, view: &NSView, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let label = NSTextField::labelWithString(&NSString::from_str(text), mtm);
    label.setFrame(rect(10.0, y, view.frame().size.width - 20.0, 18.0));
    view.addSubview(&label);
    label
}

/// A headed list of rules with an "add apps" button, downwards from `base`.
#[allow(clippy::too_many_arguments)]
fn text_list(
    view: &NSView,
    base: f64,
    height: f64,
    heading: &str,
    hint: &str,
    tag: isize,
    target: &MenuTarget,
    mtm: MainThreadMarker,
) -> Retained<NSTextView> {
    let key = if tag == 0 {
        EXCEPTIONS_KEY
    } else {
        DISABLED_KEY
    };
    let heading = label(heading, base - 18.0, view, mtm);
    identify(&heading, key);
    let scroll: Retained<NSScrollView> = NSTextView::scrollableTextView(mtm);
    let width = view.frame().size.width - 20.0;
    scroll.setFrame(rect(10.0, base - 22.0 - height, width, height));
    scroll.setBorderType(NSBorderType::BezelBorder);
    let text = scroll
        .documentView()
        .and_then(|view| view.downcast::<NSTextView>().ok())
        .expect("scrollable text view");
    text.setRichText(false);
    text.setAllowsUndo(true);
    text.setAutomaticQuoteSubstitutionEnabled(false);
    text.setAutomaticDashSubstitutionEnabled(false);
    text.setAutomaticSpellingCorrectionEnabled(false);
    text.setAutomaticTextReplacementEnabled(false);
    text.setContinuousSpellCheckingEnabled(false);
    text.setSmartInsertDeleteEnabled(false);
    text.setFont(NSFont::userFixedPitchFontOfSize(NSFont::smallSystemFontSize()).as_deref());
    text.setDelegate(Some(ProtocolObject::from_ref(target)));
    // SAFETY: the title element is a view in the same window.
    unsafe { text.setAccessibilityTitleUIElement(Some(&heading)) };
    identify(&scroll, key);
    view.addSubview(&scroll);
    let lines = hint.lines().count() as f64;
    let below = 16.0 * (lines - 1.0);
    let hint = label(hint, base - 44.0 - height - below, view, mtm);
    hint.setFrameSize(NSSize::new(hint.frame().size.width, 18.0 + below));
    hint.setFont(Some(&NSFont::systemFontOfSize(
        NSFont::smallSystemFontSize(),
    )));
    identify(&hint, key);
    let add = button(
        key,
        tr("เพิ่มแอป…", "Add app…"),
        sel!(addApps:),
        rect(6.0, base - 80.0 - height - below, 120.0, 30.0),
        view,
        target,
        mtm,
    );
    add.setTag(tag);
    text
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

fn create(target: &MenuTarget, mtm: MainThreadMarker) -> Controls {
    const WIDTH: f64 = 440.0;
    const HEIGHT: f64 = 740.0;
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
    window.setTitle(&NSString::from_str(tr("ตั้งค่า rustab", "rustab Settings")));
    let content = window.contentView().expect("window content view");
    let tabs = NSTabView::initWithFrame(NSTabView::alloc(mtm), rect(8.0, 4.0, WIDTH - 16.0, 528.0));
    content.addSubview(&tabs);
    let demo = Demo::new(mtm);
    demo.view.setFrameOrigin(NSPoint::new(20.0, HEIGHT - 168.0));
    demo.label
        .setFrameOrigin(NSPoint::new(20.0, HEIGHT - 206.0));
    content.addSubview(&demo.view);
    content.addSubview(&demo.label);
    let mark = NSBox::initWithFrame(NSBox::alloc(mtm), rect(0.0, 0.0, 0.0, 0.0));
    mark.setBoxType(NSBoxType::Custom);
    mark.setBorderWidth(0.0);
    mark.setCornerRadius(5.0);
    mark.setFillColor(&NSColor::controlAccentColor().colorWithAlphaComponent(0.18));
    // SAFETY: the owner implements mouseMoved: and lives as long as the app.
    let tracking = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            NSTrackingArea::alloc(),
            rect(0.0, 0.0, 0.0, 0.0),
            NSTrackingAreaOptions::MouseMoved
                | NSTrackingAreaOptions::ActiveAlways
                | NSTrackingAreaOptions::InVisibleRect,
            Some(target),
            None,
        )
    };
    tabs.addTrackingArea(&tracking);
    let first_tab = add_tab(&tabs, tr("ทั่วไป", "General"), mtm);
    let look = add_tab(&tabs, tr("หน้าตา", "Appearance"), mtm);
    let list = add_tab(&tabs, tr("หน้าต่าง", "Windows"), mtm);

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
        STATUS_KEY,
        tr("แสดงไอคอนสถานะ", "Show status icons"),
        sel!(setStatusIcons:),
        y - 28.0,
        &look,
        target,
        mtm,
    );
    let flag_box = |tag: usize, y: f64, view: &NSView| {
        let ((th, en), key, _) = FLAGS[tag];
        let toggle = checkbox(key, tr(th, en), sel!(setFlag:), y, view, target, mtm);
        toggle.setTag(tag as isize);
        toggle
    };
    let mut look_flags: Vec<_> = (1..DISPLAY_FLAGS)
        .map(|tag| flag_box(tag, y - 28.0 - 24.0 * tag as f64, &look))
        .collect();
    let y = add_popups(
        &list,
        top,
        LOOK_ROWS,
        rows.by_ref().take(LIST_ROWS),
        &mut popups,
        target,
        mtm,
    );
    let one_per_app = checkbox(
        ONE_PER_APP_KEY,
        tr("แสดงแอปละหนึ่งหน้าต่าง", "One window per app"),
        sel!(setOnePerApp:),
        y - 28.0,
        &list,
        target,
        mtm,
    );

    let exceptions = text_list(
        &list,
        y - 36.0,
        76.0,
        tr(
            "ไม่แสดงแอปหรือหน้าต่างเหล่านี้",
            "Don't list these apps or windows",
        ),
        tr(
            "บรรทัดละกฎ: bundle.id หรือ bundle.id | คำในชื่อ\n| !คำ = ชื่อที่ไม่มีคำนี้ · | nowindow = ตอนไม่มีหน้าต่าง",
            "One rule per line: bundle.id or bundle.id | title text\n| !text = titles without it · | nowindow = no window",
        ),
        0,
        target,
        mtm,
    );

    let keys = add_tab(&tabs, tr("ปุ่ม", "Keys"), mtm);
    let popup_row = |label, choices: Vec<&'static str>| Row {
        label,
        key: "",
        choices: choices.into_iter().map(|shown| ("", shown)).collect(),
        current: 0,
    };
    let mut set_popups = Vec::new();
    let mut y = add_popups(
        &keys,
        top,
        SET_TAG,
        std::iter::once(popup_row(tr("ชุดปุ่มลัด", "Shortcut set"), Vec::new())),
        &mut set_popups,
        target,
        mtm,
    );
    y -= 28.0;
    let add_set = button(
        "sets",
        tr("เพิ่มชุด", "Add set"),
        sel!(addSet:),
        rect(144.0, y, 120.0, 30.0),
        &keys,
        target,
        mtm,
    );
    let remove_set = button(
        "sets",
        tr("ลบชุด", "Remove set"),
        sel!(removeSet:),
        rect(270.0, y, 120.0, 30.0),
        &keys,
        target,
        mtm,
    );
    y -= 30.0;
    let name = NSTextField::labelWithString(&NSString::from_str(tr("ปุ่มลัด", "Shortcut")), mtm);
    name.setAlignment(NSTextAlignment::Right);
    name.setFrame(rect(10.0, y + 5.0, 130.0, 20.0));
    keys.addSubview(&name);
    let record = button(
        "sets",
        "",
        sel!(recordShortcut:),
        rect(144.0, y, 248.0, 30.0),
        &keys,
        target,
        mtm,
    );
    // SAFETY: the title element is a view in the same window.
    unsafe { record.setAccessibilityTitleUIElement(Some(&name)) };
    let filter = |label, shown: Vec<&'static str>| {
        popup_row(label, std::iter::once(general()).chain(shown).collect())
    };
    let set_rows = [
        popup_row(
            tr("เมื่อปล่อยปุ่ม", "On release"),
            vec![
                tr("สลับหน้าต่าง", "Switch"),
                tr("เปิดค้างไว้", "Stay open"),
                tr("เริ่มค้นหา", "Search"),
            ],
        ),
        filter(
            tr("แอป", "Apps"),
            Apps::ALL.iter().map(|v| v.label()).collect(),
        ),
        filter("Space", Spaces::ALL.iter().map(|v| v.label()).collect()),
        filter(
            tr("จอ", "Screens"),
            Screens::ALL.iter().map(|v| v.label()).collect(),
        ),
    ];
    let mut y = add_popups(
        &keys,
        y,
        SET_TAG + 1,
        set_rows.into_iter(),
        &mut set_popups,
        target,
        mtm,
    );
    y -= 19.0;
    let message = label("", y, &keys, mtm);
    message.setAlignment(NSTextAlignment::Center);
    message.setTextColor(Some(&NSColor::systemRedColor()));
    let toggles = (0..)
        .zip(TOGGLES)
        .map(|(tag, ((th, en), key, _))| {
            y -= 20.0;
            let toggle = checkbox(key, tr(th, en), sel!(setToggle:), y, &keys, target, mtm);
            toggle.setFrame(rect(60.0, y, 340.0, 20.0));
            toggle.setTag(tag);
            toggle
        })
        .collect();
    let disabled = text_list(
        &keys,
        y - 8.0,
        40.0,
        tr("ปิดปุ่มลัดเมื่อใช้แอปเหล่านี้", "Turn shortcuts off in these apps"),
        tr(
            "บรรทัดละแอป: bundle.id หรือ bundle.id | fullscreen",
            "One app per line: bundle.id or bundle.id | fullscreen",
        ),
        1,
        target,
        mtm,
    );

    let in_session = add_tab(&tabs, tr("ปุ่มคำสั่ง", "Actions"), mtm);
    let mut y = top;
    let key_buttons = (0..)
        .zip(ACTIONS)
        .map(|(tag, (action, (th, en)))| {
            y -= 32.0;
            let name = NSTextField::labelWithString(&NSString::from_str(tr(th, en)), mtm);
            name.setAlignment(NSTextAlignment::Right);
            name.setFrame(rect(10.0, y + 5.0, 130.0, 20.0));
            in_session.addSubview(&name);
            let frame = rect(144.0, y, 248.0, 30.0);
            let key = button(
                &format!("sessionKeys:{action}"),
                "",
                sel!(recordKey:),
                frame,
                &in_session,
                target,
                mtm,
            );
            key.setTag(tag);
            // SAFETY: the title element is a view in the same window.
            unsafe { key.setAccessibilityTitleUIElement(Some(&name)) };
            key
        })
        .collect::<Vec<_>>();
    y -= 26.0;
    let key_message = label("", y, &in_session, mtm);
    key_message.setAlignment(NSTextAlignment::Center);
    key_message.setTextColor(Some(&NSColor::systemRedColor()));
    for text in [
        tr(
            "ปุ่มลัดของชุดเลื่อนถัดไปได้เสมอ (⇧ = ย้อนกลับ)",
            "The set's shortcut always moves on (⇧ = back)",
        ),
        tr(
            "ปุ่มเดียวใช้ได้คำสั่งเดียว · ตอนค้นหาปุ่มเหล่านี้คือตัวอักษร",
            "One action per key · in search they type text",
        ),
    ] {
        y -= 22.0;
        label(text, y, &in_session, mtm).setAlignment(NSTextAlignment::Center);
    }

    let display = add_tab(&tabs, tr("การแสดง", "Display"), mtm);
    let y = add_popups(
        &display,
        top,
        LOOK_ROWS + LIST_ROWS,
        rows.by_ref().take(DISPLAY_ROWS),
        &mut popups,
        target,
        mtm,
    );
    let mut flags = vec![flag_box(0, y - 28.0, &display)];
    flags.append(&mut look_flags);
    flags.extend((DISPLAY_FLAGS..HAPTICS_FLAG).map(|tag| {
        flag_box(
            tag,
            y - 28.0 - 24.0 * (tag + 1 - DISPLAY_FLAGS) as f64,
            &display,
        )
    }));
    let y = add_popups(
        &display,
        y - 76.0,
        LOOK_ROWS + LIST_ROWS + DISPLAY_ROWS,
        rows.by_ref().take(GESTURE_ROWS),
        &mut popups,
        target,
        mtm,
    );
    let hint = label(
        tr(
            "macOS ยังตอบสนองการปัดด้วยจำนวนนิ้วเดียวกัน ให้เปลี่ยนที่\nSystem Settings > Trackpad > More Gestures",
            "macOS's swipe with the same fingers also reacts: change it in\nSystem Settings > Trackpad > More Gestures",
        ),
        y - 40.0,
        &display,
        mtm,
    );
    identify(&hint, GESTURE_KEY);
    hint.setFrameSize(NSSize::new(hint.frame().size.width, 34.0));
    hint.setAlignment(NSTextAlignment::Center);
    hint.setFont(Some(&NSFont::systemFontOfSize(
        NSFont::smallSystemFontSize(),
    )));
    flags.push(flag_box(HAPTICS_FLAG, y - 68.0, &display));

    let login = checkbox(
        "startAtLogin",
        tr("เปิดเองตอน login", "Start at login"),
        sel!(toggleLogin:),
        top - 30.0,
        &first_tab,
        target,
        mtm,
    );
    let login_hint = label("", top - 52.0, &first_tab, mtm);
    login_hint.setAlignment(NSTextAlignment::Center);
    login_hint.setFont(Some(&NSFont::systemFontOfSize(
        NSFont::smallSystemFontSize(),
    )));
    let y = add_popups(
        &first_tab,
        top - 56.0,
        LOOK_ROWS + LIST_ROWS + DISPLAY_ROWS + GESTURE_ROWS,
        rows,
        &mut popups,
        target,
        mtm,
    );
    let background = flag_box(BACKGROUND_FLAG, y - 32.0, &first_tab);
    background.setFrame(rect(60.0, y - 32.0, 340.0, 22.0));
    flags.push(background);
    for (at, key, title, action) in [
        (
            0.0,
            "export",
            tr("ส่งออกการตั้งค่า…", "Export settings…"),
            sel!(exportSettings:),
        ),
        (
            1.0,
            "import",
            tr("นำเข้าการตั้งค่า…", "Import settings…"),
            sel!(importSettings:),
        ),
        (
            2.0,
            "reset",
            tr("รีเซ็ตทั้งหมด…", "Reset all…"),
            sel!(resetSettings:),
        ),
    ] {
        let frame = rect(100.0, y - 76.0 - 34.0 * at, 220.0, 30.0);
        button(key, title, action, frame, &first_tab, target, mtm);
    }

    window.setDelegate(Some(ProtocolObject::from_ref(target)));
    tabs.setDelegate(Some(ProtocolObject::from_ref(target)));
    window.setAutorecalculatesKeyViewLoop(true);
    window.recalculateKeyViewLoop();
    tabs.tabViewItemAtIndex(4)
        .setInitialFirstResponder(key_buttons.first().map(|button| -> &NSView { button }));
    for (index, first) in [(1, 0), (2, LOOK_ROWS), (5, LOOK_ROWS + LIST_ROWS)] {
        tabs.tabViewItemAtIndex(index)
            .setInitialFirstResponder(popups.get(first).map(|popup| -> &NSView { popup }));
    }
    tabs.tabViewItemAtIndex(3)
        .setInitialFirstResponder(set_popups.first().map(|popup| -> &NSView { popup }));
    let first: &NSView = &login;
    tabs.tabViewItemAtIndex(0)
        .setInitialFirstResponder(Some(first));
    window.setInitialFirstResponder(Some(first));
    window.center();
    PREVIEW.set(Some(Preview {
        demo,
        tabs: tabs.clone(),
        mark,
        key: String::new(),
        row: 0,
        focus: 0,
        settling: false,
        occluded: false,
    }));
    Controls {
        window,
        tabs,
        login,
        login_hint,
        popups,
        status_icons,
        flags,
        one_per_app,
        exceptions,
        set_popups,
        record,
        add_set,
        remove_set,
        message,
        key_buttons,
        key_message,
        toggles,
        disabled,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sets_parse_and_store() {
        let default = parse_sets("");
        assert_eq!(sets_text(&default), "command+48,switch,,,\n");
        for bad in [
            "junk",
            "shift+48,switch",
            "command+53",
            "+48",
            "command+999",
        ] {
            assert_eq!(parse_sets(bad), default, "{bad}");
        }
        let text = "option+50,stay,active,showing,current\ncommand+48,switch,,,\n";
        assert_eq!(sets_text(&parse_sets(text)), text);
        let text = "command+48,search,,,\noption+50,switch,,,\n";
        assert_eq!(sets_text(&parse_sets(text)), text);
        assert_eq!(parse_sets("command+48,search")[0].release, Release::Search);
        // Repeated and unusable lines are dropped; unknown values follow the defaults.
        let sets = parse_sets("command+48,?,?\ncommand+48,stay\ncontrol+1");
        assert_eq!(
            sets_text(&sets),
            "command+48,switch,,,\ncontrol+1,switch,,,\n"
        );
        let many: String = (0..12).map(|key| format!("command+{key}\n")).collect();
        assert_eq!(parse_sets(&many).len(), MAX_SETS);
    }

    fn plist(body: &str) -> Vec<u8> {
        format!("<plist version=\"1.0\"><dict>{body}</dict></plist>").into_bytes()
    }

    #[test]
    fn import_is_validated_whole() {
        let good = plist(
            "<key>style</key><string>Titles</string><key>vim</key><true/><key>zzz</key><integer>1</integer>",
        );
        assert_eq!(
            parse_settings(&good),
            Ok(vec![
                ("style", Value::Text("Titles".into())),
                ("vim", Value::Bool(true))
            ])
        );
        // Missing keys are left out, so they go back to default.
        assert_eq!(parse_settings(&plist("")), Ok(Vec::new()));
        for bad in [
            plist("<key>style</key><true/>"),
            plist("<key>style</key><string>Titles</string><key>vim</key><integer>1</integer>"),
            plist("<key>zzz</key><true/>"),
            b"<plist version=\"1.0\"><array/></plist>".to_vec(),
            b"junk {".to_vec(),
            vec![b' '; MAX_IMPORT + 1],
        ] {
            assert!(parse_settings(&bad).is_err());
        }
    }

    #[test]
    fn numbers_export_as_booleans() {
        for (stored, on) in [(1, true), (0, false)] {
            let value = exported(Kind::Bool, NSNumber::new_i32(stored).into()).unwrap();
            assert_eq!(boolean(&value), Some(on));
        }
        assert!(exported(Kind::Bool, NSString::from_str("1").into()).is_none());
    }

    #[test]
    fn every_key_is_listed() {
        let listed = |key: &str| KEYS.iter().filter(|(other, _)| *other == key).count() == 1;
        let mut constants = 0;
        for line in include_str!("settings.rs").lines() {
            if let Some((_, key)) = line.split_once("_KEY: &str = \"") {
                assert!(listed(key.trim_end_matches("\";")), "{line}");
                constants += 1;
            }
        }
        assert_eq!(KEYS.len(), constants + TOGGLES.len() + FLAGS.len());
        assert!(TOGGLES.iter().chain(&FLAGS).all(|(_, key, _)| listed(key)));
        assert_eq!(FLAGS[BACKGROUND_FLAG].1, "backgroundCapture");
    }

    #[test]
    fn language_and_icon_choice() {
        for (stored, preferred, thai) in [
            (None, "th-TH", true),
            (None, "en-US", false),
            (Some("system"), "th", true),
            (Some("th"), "en-US", true),
            (Some("en"), "th-TH", false),
            (Some("xx"), "fr", false),
        ] {
            assert_eq!(is_thai(Language::from_name(stored), &[preferred]), thai);
        }
        for (preferred, thai) in [
            (&["en-TH"][..], true),
            (&["en-US", "th-TH"], true),
            (&["en-US"], false),
            (&["th"], true),
            (&["the-XX"], false),
            (&["en-US", "en-TH"], false),
        ] {
            assert_eq!(is_thai(Language::System, preferred), thai);
        }
        assert_eq!(MenuIcon::from_name(None), MenuIcon::Default);
        assert_eq!(MenuIcon::from_name(Some("junk")), MenuIcon::Default);
        assert_eq!(MenuIcon::from_name(Some("hidden")), MenuIcon::Hidden);
        assert_eq!(MenuIcon::from_name(Some("square.grid.2x2")), MenuIcon::Grid);
    }

    #[test]
    fn refused_shortcuts() {
        let sets = parse_sets("command+48\noption+50");
        let check = |index, text| refusal(&sets, index, Shortcut::from_text(text).unwrap());
        assert!(check(2, "command+48").is_some());
        assert!(check(1, "command+48").is_some());
        assert!(check(0, "command+48").is_none());
        assert!(check(2, "command+shift+48").is_none());
        assert!(check(2, "shift+48").is_some());
        assert!(check(2, "control+53").is_some());
    }
}
