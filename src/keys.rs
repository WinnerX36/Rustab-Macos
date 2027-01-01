use std::ffi::{c_ulong, c_void};
use std::ptr;

use objc2::MainThreadMarker;
use objc2_core_foundation::{CFData, CFRetained, CFString, CFType};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Modifiers {
    pub(crate) command: bool,
    pub(crate) option: bool,
    pub(crate) control: bool,
    pub(crate) shift: bool,
}

impl Modifiers {
    pub(crate) fn contains(self, other: Self) -> bool {
        (self.command || !other.command)
            && (self.option || !other.option)
            && (self.control || !other.control)
            && (self.shift || !other.shift)
    }
}

/// `hold` is empty only in a recording that is refused; `key` is a virtual keycode below 256.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Shortcut {
    pub(crate) hold: Modifiers,
    pub(crate) key: u16,
}

impl Shortcut {
    /// Text kept in NSUserDefaults, such as "command+shift+48".
    pub(crate) fn to_text(self) -> String {
        let hold = self.hold;
        let mut text = String::new();
        for (on, name) in [
            (hold.command, "command+"),
            (hold.option, "option+"),
            (hold.control, "control+"),
            (hold.shift, "shift+"),
        ] {
            if on {
                text.push_str(name);
            }
        }
        text + &self.key.to_string()
    }

    pub(crate) fn from_text(text: &str) -> Option<Self> {
        let (names, key) = text.rsplit_once('+')?;
        let key = key.parse().ok().filter(|&key: &u16| key < 256)?;
        let mut hold = Modifiers::default();
        for name in names.split('+') {
            let flag = match name {
                "command" => &mut hold.command,
                "option" => &mut hold.option,
                "control" => &mut hold.control,
                "shift" => &mut hold.shift,
                _ => return None,
            };
            if std::mem::replace(flag, true) {
                return None;
            }
        }
        Some(Self { hold, key })
    }

    /// Text Input Sources are main thread only, hence the marker.
    pub(crate) fn label(self, _mtm: MainThreadMarker) -> String {
        let key = named(self.key)
            .map(str::to_owned)
            .or_else(|| typed(self.key))
            .unwrap_or_else(|| format!("Key {}", self.key));
        symbols(self.hold) + &key
    }
}

/// (stored name, shown) of the keys of the open switcher, in the order of `Bindings`.
pub(crate) const ACTIONS: [(&str, (&str, &str)); 9] = [
    ("next", ("ถัดไป", "Next")),
    ("previous", ("ก่อนหน้า", "Previous")),
    ("close", ("ปิดหน้าต่าง", "Close window")),
    ("minimize", ("ย่อหน้าต่าง", "Minimize")),
    ("fullscreen", ("เต็มจอ", "Full screen")),
    ("quit", ("ออกจากแอป", "Quit app")),
    ("hide", ("ซ่อนแอป", "Hide app")),
    ("cancel", ("ยกเลิก", "Cancel")),
    ("search", ("ค้นหา", "Search")),
];

/// One optional key per action, Shift being the only modifier.
pub(crate) type Bindings = [Option<Shortcut>; 9];

const fn plain(key: u16) -> Option<Shortcut> {
    let hold = Modifiers {
        command: false,
        option: false,
        control: false,
        shift: false,
    };
    Some(Shortcut { hold, key })
}

/// Next and previous have no extra key, and cancel none besides Esc.
pub(crate) const DEFAULT_KEYS: Bindings = [
    None,
    None,
    plain(13),
    plain(46),
    plain(3),
    plain(12),
    plain(4),
    None,
    plain(1),
];

/// Esc, Backspace, Return and Space keep their own meaning.
pub(crate) fn bindable(key: Shortcut) -> bool {
    let hold = key.hold;
    !(hold.command || hold.option || hold.control || matches!(key.key, 53 | 51 | 36 | 49))
}

/// Sets the key of one action; whichever other action had it is left with none.
pub(crate) fn assign(keys: &mut Bindings, action: usize, key: Option<Shortcut>) {
    for other in keys.iter_mut().filter(|other| **other == key) {
        *other = None;
    }
    keys[action] = key;
}

/// Reads "close=13,quit=shift+12,hide=": empty is no key; a missing or unusable part is the
/// default, unless a stored part has taken that key.
pub(crate) fn bindings_from_text(text: &str) -> Bindings {
    let mut keys: Bindings = [None; 9];
    let mut stored = [false; 9];
    for (name, value) in text.split(',').filter_map(|part| part.split_once('=')) {
        let Some(action) = ACTIONS.iter().position(|&(other, _)| other == name) else {
            continue;
        };
        let key = match value.parse() {
            Ok(key) => plain(key).filter(|key| key.key < 256),
            Err(_) => Shortcut::from_text(value),
        };
        let key = key.filter(|&key| bindable(key));
        if key.is_some() || value.is_empty() {
            assign(&mut keys, action, key);
            stored[action] = true;
        }
    }
    for (action, default) in DEFAULT_KEYS.into_iter().enumerate() {
        if !stored[action] && !keys.contains(&default) {
            keys[action] = default;
        }
    }
    keys
}

pub(crate) fn bindings_text(keys: &Bindings) -> String {
    let part = |(&(name, _), key): (&(&str, (&str, &str)), &Option<Shortcut>)| {
        let value = key.map_or_else(String::new, Shortcut::to_text);
        format!("{name}={value}")
    };
    let parts: Vec<String> = ACTIONS.iter().zip(keys).map(part).collect();
    parts.join(",")
}

fn symbols(hold: Modifiers) -> String {
    [
        (hold.control, '⌃'),
        (hold.option, '⌥'),
        (hold.shift, '⇧'),
        (hold.command, '⌘'),
    ]
    .into_iter()
    .filter_map(|(on, symbol)| on.then_some(symbol))
    .collect()
}

fn named(key: u16) -> Option<&'static str> {
    Some(match key {
        48 => "⇥",
        53 => "⎋",
        36 => "↩",
        49 => "Space",
        51 => "⌫",
        117 => "⌦",
        123 => "←",
        124 => "→",
        125 => "↓",
        126 => "↑",
        122 => "F1",
        120 => "F2",
        99 => "F3",
        118 => "F4",
        96 => "F5",
        97 => "F6",
        98 => "F7",
        100 => "F8",
        101 => "F9",
        109 => "F10",
        103 => "F11",
        111 => "F12",
        105 => "F13",
        107 => "F14",
        113 => "F15",
        106 => "F16",
        64 => "F17",
        79 => "F18",
        80 => "F19",
        90 => "F20",
        _ => return None,
    })
}

#[link(name = "Carbon", kind = "framework")]
unsafe extern "C" {
    static kTISPropertyUnicodeKeyLayoutData: &'static CFString;
    fn TISCopyCurrentASCIICapableKeyboardLayoutInputSource() -> *mut CFType;
    fn TISGetInputSourceProperty(source: &CFType, key: &CFString) -> *const c_void;
    fn LMGetKbdType() -> u8;
    fn UCKeyTranslate(
        layout: *const u8,
        key: u16,
        action: u16,
        modifiers: u32,
        keyboard_type: u32,
        options: u32,
        dead_key_state: *mut u32,
        max_length: c_ulong,
        length: *mut c_ulong,
        text: *mut u16,
    ) -> i32;
}

/// The character on `key` in the ASCII-capable layout, so a Thai layout still shows "W".
fn typed(key: u16) -> Option<String> {
    const ACTION_DISPLAY: u16 = 3;
    const NO_DEAD_KEYS: u32 = 1;

    // SAFETY: a Copy function without arguments, called on the main thread by `label`.
    let source =
        ptr::NonNull::new(unsafe { TISCopyCurrentASCIICapableKeyboardLayoutInputSource() })?;
    // SAFETY: the Copy rule gives us one reference to release.
    let source = unsafe { CFRetained::from_raw(source) };
    // SAFETY: the source is live and the property key is a constant.
    let data = unsafe { TISGetInputSourceProperty(&source, kTISPropertyUnicodeKeyLayoutData) };
    // SAFETY: this property is a CFData borrowed from `source`, or null.
    let data: &CFData = unsafe { data.cast::<CFData>().as_ref() }?;
    let mut dead_keys = 0;
    let mut length = 0;
    let mut text = [0u16; 4];
    // SAFETY: the layout data outlives the call and the out pointers match the given length.
    let status = unsafe {
        UCKeyTranslate(
            data.byte_ptr(),
            key,
            ACTION_DISPLAY,
            0,
            u32::from(LMGetKbdType()),
            NO_DEAD_KEYS,
            &mut dead_keys,
            text.len() as c_ulong,
            &mut length,
            text.as_mut_ptr(),
        )
    };
    let text = String::from_utf16(text.get(..length as usize)?).ok()?;
    let printable = !text.is_empty() && !text.chars().any(|c| c.is_control() || c.is_whitespace());
    (status == 0 && printable).then(|| text.to_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn session_keys_parse_and_store() {
        let key = |text| Shortcut::from_text(text);
        assert_eq!(bindings_from_text(""), DEFAULT_KEYS);
        for bad in [
            "junk",
            "close",
            "close=x",
            "close=256",
            "close=53",
            "close=51",
            "close=36",
            "close=command+13",
            "nothing=13",
        ] {
            assert_eq!(bindings_from_text(bad), DEFAULT_KEYS, "{bad}");
        }
        let keys = bindings_from_text("close=shift+12,search=,next=50");
        assert_eq!(keys[2], key("shift+12"));
        assert_eq!(keys[5], plain(12));
        assert_eq!((keys[8], keys[0]), (None, plain(50)));
        assert_eq!(bindings_from_text(&bindings_text(&keys)), keys);
        assert_eq!(
            bindings_from_text(&bindings_text(&DEFAULT_KEYS)),
            DEFAULT_KEYS
        );
        // One key, one action: a stored part beats a default, and the later of two stored parts.
        let keys = bindings_from_text("minimize=13");
        assert_eq!((keys[2], keys[3]), (None, plain(13)));
        let keys = bindings_from_text("close=0,quit=0");
        assert_eq!((keys[2], keys[5]), (None, plain(0)));
        let mut keys = DEFAULT_KEYS;
        assign(&mut keys, 6, plain(13));
        assert_eq!((keys[2], keys[6]), (None, plain(13)));
    }

    // Must not reach `label`: Text Input Sources abort off the main thread.
    #[test]
    fn text_and_names() {
        let hold = Modifiers {
            command: true,
            shift: true,
            ..Modifiers::default()
        };
        for key in [0, 48, 255] {
            let shortcut = Shortcut { hold, key };
            assert_eq!(Shortcut::from_text(&shortcut.to_text()), Some(shortcut));
        }
        for bad in [
            "",
            "48",
            "+48",
            "command+",
            "command+256",
            "command+-1",
            "meta+48",
            "command+command+48",
        ] {
            assert_eq!(Shortcut::from_text(bad), None, "{bad}");
        }
        assert_eq!(symbols(hold) + named(48).unwrap(), "⇧⌘⇥");
        assert_eq!(named(122), Some("F1"));
        assert_eq!(named(13), None);
    }
}
