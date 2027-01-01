//! Stored options and the Settings window.

use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject, Sel};
use objc2::{MainThreadMarker, MainThreadOnly, sel};
use objc2_app_kit::{
    NSAccessibility, NSAccessibilityAnnouncementKey,
    NSAccessibilityAnnouncementRequestedNotification, NSAccessibilityPostNotificationWithUserInfo,
    NSApplication, NSBackingStoreType, NSBorderType, NSButton, NSColor, NSControlStateValueOff,
    NSControlStateValueOn, NSFont, NSModalResponseOK, NSOpenPanel, NSOpenSavePanelDelegate,
    NSPanel, NSPopUpButton, NSScrollView, NSTabView, NSTabViewItem, NSTextAlignment, NSTextField,
    NSTextView, NSView, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{
    NSArray, NSBundle, NSDictionary, NSNumber, NSRect, NSSize, NSString, NSURL, NSUserDefaults,
};

use crate::MenuTarget;
use crate::hotkey::{Config, Release, Set};
use crate::keys::{self, ACTIONS, Bindings, Shortcut};
use crate::listing::{
    self, Apps, FullScreen, Hidden, Minimized, MovePointer, Order, Rules, Screens, Spaces,
    Windowless,
};
use crate::panel::{Delay, ShowOn, Size, Style, Theme, TitleText, Truncation, rect};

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
const MAX_SETS: usize = 9;
const KEY_ESCAPE: u16 = 53;
const KEY_BACKSPACE: u16 = 51;
/// (label, key, default) of the checkboxes on the keys tab; the tag is the index.
const TOGGLES: [(&str, &str, bool); 6] = [
    ("ปุ่มลูกศรเลื่อนตัวเลือก", "arrows", true),
    ("ปุ่ม H J K L แบบ vim (H จะไม่ซ่อนแอป)", "vim", false),
    ("ปุ่มคำสั่งหน้าต่าง, Return, Space", "actionKeys", true),
    ("ปุ่มค้นหา", "searchKey", true),
    ("ชี้เมาส์เพื่อเลือก", "mouseHover", false),
    ("คลิกเมาส์เพื่อสลับ", "mouseClick", true),
];
/// More checkboxes: (label, key, default), in the order of `Options::load`. The first is on the
/// display tab, the last two as well, the rest on the look tab.
const FLAGS: [(&str, &str, bool); 9] = [
    ("ค่อย ๆ จางเมื่อปิด", "fadeOut", false),
    ("เลข Space", "spaceNumbers", true),
    ("ไอคอนเต็มจอ", "fullScreenIcon", true),
    ("ไอคอนแอปที่ซ่อน", "hiddenIcon", true),
    ("ไอคอนแอปไม่มีหน้าต่าง", "windowlessIcon", true),
    ("ป้ายแจ้งเตือนจาก Dock", "appBadges", true),
    ("ปุ่มบนรายการเมื่อชี้เมาส์", "tileButtons", true),
    ("ดูตัวอย่างหน้าต่างที่เลือก", "preview", false),
    ("ค่อยๆ แสดงตัวอย่าง", "previewFade", true),
];
/// Where the flags of the display tab start again in `FLAGS`.
const DISPLAY_FLAGS: usize = 7;
/// Popup tags on the keys tab.
const SET_TAG: usize = 100;
const GENERAL: &str = "ตามแท็บหน้าต่าง";
const RECORD_PROMPT: &str = "กดปุ่มที่ต้องการ…";
/// Popups on the first tab, then on the second; the rest of `rows` are on the display tab.
const LOOK_ROWS: usize = 5;
const LIST_ROWS: usize = 8;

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
        Some("ต้องมี ⌘ ⌥ หรือ ⌃ ร่วมด้วย")
    } else if sets
        .iter()
        .enumerate()
        .any(|(other, set)| other != index && set.shortcut == shortcut)
    {
        Some("ปุ่มลัดนี้ซ้ำกับชุดอื่น")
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

fn rows(options: Options, rules: &Rules) -> [Row; 16] {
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
        row!("แสดงที่", SHOW_ON_KEY, ShowOn, options.show_on),
        row!("หน่วงก่อนแสดง", DELAY_KEY, Delay, options.delay),
        row!(
            "ย้ายตัวชี้เมาส์",
            MOVE_POINTER_KEY,
            MovePointer,
            options.move_pointer
        ),
    ]
}

struct Controls {
    window: Retained<NSPanel>,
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
    }
}

pub(crate) fn set_status_icons(checkbox: &NSButton) {
    NSUserDefaults::standardUserDefaults().setBool_forKey(
        checkbox.state() == NSControlStateValueOn,
        &NSString::from_str(STATUS_KEY),
    );
}

pub(crate) fn set_flag(checkbox: &NSButton) {
    let index = usize::try_from(checkbox.tag()).ok();
    if let Some(&(_, key, _)) = index.and_then(|index| FLAGS.get(index)) {
        NSUserDefaults::standardUserDefaults().setBool_forKey(
            checkbox.state() == NSControlStateValueOn,
            &NSString::from_str(key),
        );
    }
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
        return say("บันทึกไม่ได้: ตรวจสิทธิ์ Accessibility");
    }
    say(match recording {
        Recording::Set(_) => "กด Esc เพื่อยกเลิก",
        Recording::Key(_) => "Esc ยกเลิก · ⌫ ลบปุ่ม",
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
        say("ใช้ปุ่มเดี่ยวหรือร่วมกับ ⇧ เท่านั้น (ยกเว้น Return, Space)");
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
}

fn refresh_sets(controls: &Controls) {
    let mtm = MainThreadMarker::new().expect("main thread");
    let sets = sets();
    let shown = SHOWN.get().min(sets.len() - 1);
    SHOWN.set(shown);
    let selector = &controls.set_popups[0];
    selector.removeAllItems();
    for (number, set) in (1..).zip(&sets) {
        let title = format!("ชุดที่ {number} · {}", set.shortcut.label(mtm));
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
                RECORD_PROMPT.to_string()
            }
            Some(key) => key.label(mtm),
            None => "ไม่มี".to_string(),
        };
        // Esc always cancels.
        if ACTIONS[action].0 == "cancel" && title != RECORD_PROMPT {
            title = key.map_or_else(|| "⎋".to_string(), |_| format!("{title} หรือ ⎋"));
        }
        button.setTitle(&NSString::from_str(&title));
    }
    let title = if matches!(recording, Some(Recording::Set(_))) {
        RECORD_PROMPT.to_string()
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

fn button(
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
    let heading = label(heading, base - 18.0, view, mtm);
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
    view.addSubview(&scroll);
    let lines = hint.lines().count() as f64;
    let below = 16.0 * (lines - 1.0);
    let hint = label(hint, base - 44.0 - height - below, view, mtm);
    hint.setFrameSize(NSSize::new(hint.frame().size.width, 18.0 + below));
    hint.setFont(Some(&NSFont::systemFontOfSize(
        NSFont::smallSystemFontSize(),
    )));
    let add = button(
        "เพิ่มแอป…",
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
    const HEIGHT: f64 = 582.0;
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
    let flag_box = |tag: usize, y: f64, view: &NSView| {
        let (title, ..) = FLAGS[tag];
        let toggle = checkbox(title, sel!(setFlag:), y, view, target, mtm);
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
        "แสดงแอปละหนึ่งหน้าต่าง",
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
        "ไม่แสดงแอปหรือหน้าต่างเหล่านี้",
        "บรรทัดละกฎ: bundle.id หรือ bundle.id | คำในชื่อ\n| !คำ = ชื่อที่ไม่มีคำนี้ · | nowindow = ตอนไม่มีหน้าต่าง",
        0,
        target,
        mtm,
    );

    let keys = add_tab(&tabs, "ปุ่ม", mtm);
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
        std::iter::once(popup_row("ชุดปุ่มลัด", Vec::new())),
        &mut set_popups,
        target,
        mtm,
    );
    y -= 30.0;
    let add_set = button(
        "เพิ่มชุด",
        sel!(addSet:),
        rect(144.0, y, 120.0, 30.0),
        &keys,
        target,
        mtm,
    );
    let remove_set = button(
        "ลบชุด",
        sel!(removeSet:),
        rect(270.0, y, 120.0, 30.0),
        &keys,
        target,
        mtm,
    );
    y -= 32.0;
    let name = NSTextField::labelWithString(&NSString::from_str("ปุ่มลัด"), mtm);
    name.setAlignment(NSTextAlignment::Right);
    name.setFrame(rect(10.0, y + 5.0, 130.0, 20.0));
    keys.addSubview(&name);
    let record = button(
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
        popup_row(label, std::iter::once(GENERAL).chain(shown).collect())
    };
    let set_rows = [
        popup_row("เมื่อปล่อยปุ่ม", vec!["สลับหน้าต่าง", "เปิดค้างไว้", "เริ่มค้นหา"]),
        filter("แอป", Apps::ALL.iter().map(|v| v.label()).collect()),
        filter("Space", Spaces::ALL.iter().map(|v| v.label()).collect()),
        filter("จอ", Screens::ALL.iter().map(|v| v.label()).collect()),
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
    y -= 22.0;
    let message = label("", y, &keys, mtm);
    message.setAlignment(NSTextAlignment::Center);
    message.setTextColor(Some(&NSColor::systemRedColor()));
    let toggles = (0..)
        .zip(TOGGLES)
        .map(|(tag, (title, ..))| {
            y -= 22.0;
            let toggle = checkbox(title, sel!(setToggle:), y, &keys, target, mtm);
            toggle.setFrame(rect(60.0, y, 340.0, 22.0));
            toggle.setTag(tag);
            toggle
        })
        .collect();
    let disabled = text_list(
        &keys,
        y - 4.0,
        48.0,
        "ปิดปุ่มลัดเมื่อใช้แอปเหล่านี้",
        "บรรทัดละแอป: bundle.id หรือ bundle.id | fullscreen",
        1,
        target,
        mtm,
    );

    let in_session = add_tab(&tabs, "ปุ่มในหน้าต่างเลือก", mtm);
    let mut y = top;
    let key_buttons = (0..)
        .zip(ACTIONS)
        .map(|(tag, (_, shown))| {
            y -= 32.0;
            let name = NSTextField::labelWithString(&NSString::from_str(shown), mtm);
            name.setAlignment(NSTextAlignment::Right);
            name.setFrame(rect(10.0, y + 5.0, 130.0, 20.0));
            in_session.addSubview(&name);
            let frame = rect(144.0, y, 248.0, 30.0);
            let key = button("", sel!(recordKey:), frame, &in_session, target, mtm);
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
        "ปุ่มลัดของชุดเลื่อนถัดไปได้เสมอ (⇧ = ย้อนกลับ)",
        "ปุ่มเดียวใช้ได้คำสั่งเดียว · ตอนค้นหาปุ่มเหล่านี้คือตัวอักษร",
    ] {
        y -= 22.0;
        label(text, y, &in_session, mtm).setAlignment(NSTextAlignment::Center);
    }

    let display = add_tab(&tabs, "การแสดง", mtm);
    let y = add_popups(
        &display,
        top,
        LOOK_ROWS + LIST_ROWS,
        rows,
        &mut popups,
        target,
        mtm,
    );
    let mut flags = vec![flag_box(0, y - 28.0, &display)];
    flags.append(&mut look_flags);
    flags.extend((DISPLAY_FLAGS..FLAGS.len()).map(|tag| {
        flag_box(
            tag,
            y - 28.0 - 24.0 * (tag + 1 - DISPLAY_FLAGS) as f64,
            &display,
        )
    }));

    window.setDelegate(Some(ProtocolObject::from_ref(target)));
    tabs.setDelegate(Some(ProtocolObject::from_ref(target)));
    window.setAutorecalculatesKeyViewLoop(true);
    window.recalculateKeyViewLoop();
    tabs.tabViewItemAtIndex(3)
        .setInitialFirstResponder(key_buttons.first().map(|button| -> &NSView { button }));
    for (index, first) in [(0, 0), (1, LOOK_ROWS), (4, LOOK_ROWS + LIST_ROWS)] {
        tabs.tabViewItemAtIndex(index)
            .setInitialFirstResponder(popups.get(first).map(|popup| -> &NSView { popup }));
    }
    tabs.tabViewItemAtIndex(2)
        .setInitialFirstResponder(set_popups.first().map(|popup| -> &NSView { popup }));
    if let Some(first) = popups.first() {
        window.setInitialFirstResponder(Some(first));
    }
    window.center();
    Controls {
        window,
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
