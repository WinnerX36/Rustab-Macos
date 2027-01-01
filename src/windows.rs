use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::ptr::NonNull;
use std::thread;

use objc2_app_kit::{
    NSApplicationActivationOptions, NSApplicationActivationPolicy, NSRunningApplication,
    NSWorkspace,
};
use objc2_application_services::{AXError, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGRectMakeWithDictionaryRepresentation, CGWindowID, CGWindowListCopyWindowInfo,
    CGWindowListOption, kCGWindowBounds, kCGWindowLayer, kCGWindowName, kCGWindowNumber,
    kCGWindowOwnerPID,
};

// SAFETY: Private ApplicationServices symbol; signature matches `AXError _AXUIElementGetWindow(AXUIElementRef, CGWindowID *)`.
unsafe extern "C" {
    fn _AXUIElementGetWindow(element: &AXUIElement, window_id: *mut CGWindowID) -> AXError;
}

#[repr(C)]
#[derive(Default)]
struct ProcessSerialNumber {
    high: u32,
    low: u32,
}

// SAFETY: private SkyLight symbols and the deprecated GetProcessForPID, with their C signatures.
#[link(name = "SkyLight", kind = "framework")]
unsafe extern "C" {
    fn SLSMainConnectionID() -> i32;
    fn SLSCopySpacesForWindows(cid: i32, mask: i32, window_ids: &CFArray) -> *mut CFArray;
    fn _SLPSSetFrontProcessWithOptions(
        psn: *const ProcessSerialNumber,
        window_id: CGWindowID,
        mode: u32,
    ) -> i32;
    fn SLPSPostEventRecordTo(psn: *const ProcessSerialNumber, bytes: *const u8) -> i32;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn GetProcessForPID(pid: i32, psn: *mut ProcessSerialNumber) -> i32;
}

/// Space mask for which the result is non-empty only for windows on a Space that is not showing.
const SPACES_NOT_SHOWING: i32 = 6;
const USER_GENERATED: u32 = 0x200;

pub struct Window {
    pub id: u32,
    pub pid: i32,
    /// May be empty.
    pub title: String,
    pub app_name: String,
    pub minimized: bool,
    pub other_space: bool,
    /// Points; zero when unknown.
    pub size: (f64, f64),
    /// None for a window AX does not report (another Space).
    element: Option<CFRetained<AXUIElement>>,
    app: CFRetained<AXUIElement>,
}

struct SendWindows(Vec<Window>);

// SAFETY: AX elements are retained CF objects, only used by one thread at a time and handed off to the main thread after the worker finishes.
unsafe impl Send for SendWindows {}

pub fn list() -> Vec<Window> {
    let on_screen = cg_windows(CGWindowListOption::OptionOnScreenOnly);
    let apps: Vec<(i32, String)> = NSWorkspace::sharedWorkspace()
        .runningApplications()
        .to_vec()
        .into_iter()
        .filter(|app| app.activationPolicy() == NSApplicationActivationPolicy::Regular)
        .map(|app| {
            let pid = app.processIdentifier();
            let name = app
                .localizedName()
                .map(|name| name.to_string())
                .unwrap_or_default();
            (pid, name)
        })
        .collect();

    let names: HashMap<i32, String> = apps.iter().cloned().collect();

    let mut entries = Vec::new();
    thread::scope(|scope| {
        let handles: Vec<_> = apps
            .into_iter()
            .map(|(pid, name)| scope.spawn(move || SendWindows(query_app(pid, &name))))
            .collect();
        for handle in handles {
            if let Ok(SendWindows(windows)) = handle.join() {
                for window in windows {
                    entries.push((window.id, window.pid, window.minimized, window));
                }
            }
        }
    });

    // A second snapshot: OptionAll is not in front-to-back order.
    let all = cg_windows(CGWindowListOption::OptionAll);
    let showing: HashSet<u32> = on_screen.iter().map(|window| window.id).collect();
    // SAFETY: returns this process's window server connection.
    let connection = unsafe { SLSMainConnectionID() };
    let mut sequence: Vec<(u32, i32)> = on_screen.iter().map(|w| (w.id, w.pid)).collect();
    for candidate in &all {
        let app_pid = candidate.pid;
        let Some(app_name) = names.get(&app_pid) else {
            continue;
        };
        if showing.contains(&candidate.id) || candidate.title.is_empty() {
            continue;
        }
        let known = entries.iter().position(|entry| entry.0 == candidate.id);
        if known.is_some_and(|position| entries[position].2)
            || !hidden_space(connection, candidate.id)
        {
            continue;
        }
        sequence.push((candidate.id, app_pid));
        match known {
            Some(position) => entries[position].3.other_space = true,
            None => {
                // SAFETY: pid belongs to a running application.
                let app = unsafe { AXUIElement::new_application(app_pid) };
                let window = Window {
                    id: candidate.id,
                    pid: app_pid,
                    title: candidate.title.clone(),
                    app_name: app_name.clone(),
                    minimized: false,
                    other_space: true,
                    size: (0.0, 0.0),
                    element: None,
                    app,
                };
                entries.push((candidate.id, app_pid, false, window));
            }
        }
    }

    let sizes: HashMap<u32, (f64, f64)> = all.iter().map(|w| (w.id, w.size)).collect();
    order(&sequence, entries)
        .into_iter()
        .map(|(id, _, _, mut window)| {
            if !window.minimized {
                window.size = sizes.get(&id).copied().unwrap_or_default();
            }
            window
        })
        .collect()
}

fn hidden_space(connection: i32, id: u32) -> bool {
    let ids = CFArray::from_retained_objects(&[CFNumber::new_i64(id.into())]);
    // SAFETY: connection is ours and ids is a CFArray of window numbers.
    let spaces =
        unsafe { SLSCopySpacesForWindows(connection, SPACES_NOT_SHOWING, ids.as_opaque()) };
    // SAFETY: Copy rule; a non-null result is a +1 retained array.
    NonNull::new(spaces).is_some_and(|spaces| !unsafe { CFRetained::from_raw(spaces) }.is_empty())
}

/// Brings a window on another Space forward; macOS switches to its Space.
fn focus_other_space(window: &Window) -> Result<(), (&'static str, i32)> {
    // Must precede the SkyLight calls: only app activation moves the screen to the Space.
    let activated = NSRunningApplication::runningApplicationWithProcessIdentifier(window.pid)
        .is_some_and(|app| app.activateWithOptions(NSApplicationActivationOptions::empty()));
    if !activated {
        return Err(("activate", 0));
    }
    let mut psn = ProcessSerialNumber::default();
    // SAFETY: psn is a valid out pointer.
    let error = unsafe { GetProcessForPID(window.pid, &mut psn) };
    if error != 0 {
        return Err(("GetProcessForPID", error));
    }
    // SAFETY: psn was filled by GetProcessForPID.
    let error = unsafe { _SLPSSetFrontProcessWithOptions(&psn, window.id, USER_GENERATED) };
    if error != 0 {
        return Err(("SetFrontProcess", error));
    }
    // Make that window key: a press and release event record addressed to it.
    // Record layout as in yabai (MIT), window_manager_make_key_window.
    for kind in [1u8, 2] {
        let mut record = [0u8; 0xf8];
        record[0x04] = 0xf8;
        record[0x08] = kind;
        record[0x3a] = 0x10;
        for offset in [0x14, 0x1c, 0x24, 0x2c] {
            record[offset..offset + 4].copy_from_slice(&[0x80, 0x84, 0x2e, 0xc1]);
        }
        record[0x3c..0x40].copy_from_slice(&window.id.to_ne_bytes());
        // SAFETY: record is the 0xf8 byte buffer the call reads; psn is valid.
        let error = unsafe { SLPSPostEventRecordTo(&psn, record.as_ptr()) };
        if error != 0 {
            return Err(("PostEventRecord", error));
        }
    }
    Ok(())
}

pub fn focus(window: &Window) -> Result<(), (&'static str, i32)> {
    if window.other_space {
        return focus_other_space(window);
    }
    // Only other-Space windows lack an element.
    let Some(element) = &window.element else {
        return Ok(());
    };
    let mut first_error = None;
    let mut record_error = |step, error: AXError| {
        if error != AXError::Success && first_error.is_none() {
            first_error = Some((step, error.0));
        }
    };

    if window.minimized {
        let attribute = CFString::from_static_str("AXMinimized");
        // SAFETY: AXMinimized takes a CFBoolean on a window element.
        let error = unsafe { element.set_attribute_value(&attribute, CFBoolean::new(false)) };
        record_error("AXMinimized", error);
    }
    let raise = CFString::from_static_str("AXRaise");
    // SAFETY: AXRaise is an action on a window element.
    let error = unsafe { element.perform_action(&raise) };
    record_error("AXRaise", error);
    let main_attribute = CFString::from_static_str("AXMain");
    // SAFETY: AXMain takes a CFBoolean on a window element.
    let error = unsafe { element.set_attribute_value(&main_attribute, CFBoolean::new(true)) };
    record_error("AXMain", error);
    let frontmost = CFString::from_static_str("AXFrontmost");
    // SAFETY: AXFrontmost takes a CFBoolean on an application element.
    let error = unsafe {
        window
            .app
            .set_attribute_value(&frontmost, CFBoolean::new(true))
    };
    record_error("AXFrontmost", error);

    match first_error {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

fn query_app(pid: i32, app_name: &str) -> Vec<Window> {
    // SAFETY: pid belongs to a running application.
    let app = unsafe { AXUIElement::new_application(pid) };
    let attribute = CFString::from_static_str("AXWindows");
    let Some(value) = copy_attribute(&app, &attribute) else {
        return Vec::new();
    };
    let Ok(array) = value.downcast::<CFArray>() else {
        return Vec::new();
    };
    // SAFETY: CFArray elements are CFType values; each element is downcast checked below.
    let array = unsafe { CFRetained::cast_unchecked::<CFArray<CFType>>(array) };

    let mut windows = Vec::new();
    for element in array.iter() {
        let Ok(element) = element.downcast::<AXUIElement>() else {
            continue;
        };
        let subrole = attribute_string(&element, "AXSubrole");
        if !matches!(
            subrole.as_deref(),
            Some("AXStandardWindow") | Some("AXDialog")
        ) {
            continue;
        }
        let Some(id) = window_id(&element) else {
            continue;
        };
        let title = attribute_string(&element, "AXTitle").unwrap_or_default();
        let minimized = attribute_bool(&element, "AXMinimized").unwrap_or(false);
        let size = if minimized {
            ax_size(&element).unwrap_or_default()
        } else {
            (0.0, 0.0)
        };
        windows.push(Window {
            id,
            pid,
            title,
            app_name: app_name.to_string(),
            minimized,
            other_space: false,
            size,
            element: Some(element.clone()),
            app: app.clone(),
        });
    }
    windows
}

fn copy_attribute(element: &AXUIElement, attribute: &CFString) -> Option<CFRetained<CFType>> {
    let mut value: *const CFType = std::ptr::null();
    let out = NonNull::from(&mut value);
    // SAFETY: element and attribute are valid, and out points to writable storage.
    let error = unsafe { element.copy_attribute_value(attribute, out) };
    if error != AXError::Success {
        return None;
    }
    let value = NonNull::new(value.cast_mut())?;
    // SAFETY: Copy rule; AXUIElementCopyAttributeValue returns a +1 retained value.
    Some(unsafe { CFRetained::from_raw(value) })
}

fn attribute_string(element: &AXUIElement, name: &'static str) -> Option<String> {
    let attribute = CFString::from_static_str(name);
    let value = copy_attribute(element, &attribute)?;
    let string = value.downcast::<CFString>().ok()?;
    Some(string.to_string())
}

fn attribute_bool(element: &AXUIElement, name: &'static str) -> Option<bool> {
    let attribute = CFString::from_static_str(name);
    let value = copy_attribute(element, &attribute)?;
    let boolean = value.downcast::<CFBoolean>().ok()?;
    Some(boolean.value())
}

fn ax_size(element: &AXUIElement) -> Option<(f64, f64)> {
    let attribute = CFString::from_static_str("AXSize");
    let value = copy_attribute(element, &attribute)?
        .downcast::<AXValue>()
        .ok()?;
    let mut size = CGSize::new(0.0, 0.0);
    let out = NonNull::from(&mut size).cast::<c_void>();
    // SAFETY: out points to a CGSize, matching the requested AXValueType.
    let ok = unsafe { value.value(AXValueType::CGSize, out) };
    ok.then_some((size.width, size.height))
}

fn window_id(element: &AXUIElement) -> Option<u32> {
    let mut id: CGWindowID = 0;
    // SAFETY: element is a valid AX element and id is a valid out pointer.
    let error = unsafe { _AXUIElementGetWindow(element, &mut id) };
    (error == AXError::Success && id != 0).then_some(id)
}

struct CgWindow {
    id: u32,
    pid: i32,
    /// Empty without Screen Recording.
    title: String,
    size: (f64, f64),
}

/// Layer 0 windows in the order CoreGraphics returns them.
fn cg_windows(option: CGWindowListOption) -> Vec<CgWindow> {
    let Some(info) =
        CGWindowListCopyWindowInfo(option | CGWindowListOption::ExcludeDesktopElements, 0)
    else {
        return Default::default();
    };
    // SAFETY: CFArray elements are CFType values; each element is downcast checked below.
    let windows = unsafe { CFRetained::cast_unchecked::<CFArray<CFType>>(info) };

    let mut found = Vec::new();
    // SAFETY: CoreGraphics window key statics are immutable CFStrings.
    let bounds_key = unsafe { kCGWindowBounds };
    // SAFETY: CoreGraphics window key statics are immutable CFStrings.
    let layer_key = unsafe { kCGWindowLayer };
    // SAFETY: CoreGraphics window key statics are immutable CFStrings.
    let number_key = unsafe { kCGWindowNumber };
    // SAFETY: CoreGraphics window key statics are immutable CFStrings.
    let pid_key = unsafe { kCGWindowOwnerPID };
    // SAFETY: CoreGraphics window key statics are immutable CFStrings.
    let name_key = unsafe { kCGWindowName };
    for value in windows.iter() {
        let Ok(dict) = value.downcast::<CFDictionary>() else {
            continue;
        };
        // SAFETY: CGWindowInfo dictionaries have CFString keys and CFType values.
        let dict = unsafe { CFRetained::cast_unchecked::<CFDictionary<CFString, CFType>>(dict) };
        let get_number = |key| {
            dict.get(key)
                .and_then(|value| value.downcast::<CFNumber>().ok())
                .and_then(|number| number.as_i64())
        };
        let Some(layer) = get_number(layer_key) else {
            continue;
        };
        if layer != 0 {
            continue;
        }
        let Some(id) = get_number(number_key) else {
            continue;
        };
        let Some(pid) = get_number(pid_key) else {
            continue;
        };
        let title = dict
            .get(name_key)
            .and_then(|value| value.downcast::<CFString>().ok())
            .map(|title| title.to_string())
            .unwrap_or_default();
        let mut size = (0.0, 0.0);
        if let Some(bounds) = dict
            .get(bounds_key)
            .and_then(|value| value.downcast::<CFDictionary>().ok())
        {
            let mut rect = CGRect::default();
            // SAFETY: bounds is a CFDictionary and rect is a valid out pointer.
            if unsafe { CGRectMakeWithDictionaryRepresentation(Some(&bounds), &mut rect) } {
                size = (rect.size.width, rect.size.height);
            }
        }
        found.push(CgWindow {
            id: id as u32,
            pid: pid as i32,
            title,
            size,
        });
    }
    found
}

fn order<T>(
    on_screen: &[(u32, i32)],
    mut entries: Vec<(u32, i32, bool, T)>,
) -> Vec<(u32, i32, bool, T)> {
    let mut ordered = Vec::with_capacity(entries.len());
    for &(id, pid) in on_screen {
        if let Some(position) = entries
            .iter()
            .position(|(entry_id, entry_pid, minimized, _)| {
                *entry_id == id && *entry_pid == pid && !*minimized
            })
        {
            ordered.push(entries.remove(position));
        }
    }
    for entry in entries {
        if entry.2 {
            ordered.push(entry);
        }
    }
    ordered
}

const RECENT_CAP: usize = 64;

/// Moves `id` to the front of the recent list.
// ponytail: switches made outside rustab are not seen; an activation observer would be needed.
pub fn remember(recent: &mut Vec<u32>, id: u32) {
    recent.retain(|&other| other != id);
    recent.insert(0, id);
    recent.truncate(RECENT_CAP);
}

/// Stable sort, most recent first, unknown IDs last.
pub fn sort_recent<T>(windows: &mut [T], recent: &[u32], id: impl Fn(&T) -> u32) {
    windows.sort_by_key(|window| {
        recent
            .iter()
            .position(|&other| other == id(window))
            .unwrap_or(usize::MAX)
    });
}

pub fn initial_selection(len: usize, forward: bool, first_is_frontmost: bool) -> Option<usize> {
    if len == 0 {
        return None;
    }
    if !forward {
        return Some(len - 1);
    }
    Some(if len > 1 && first_is_frontmost { 1 } else { 0 })
}

pub fn next(len: usize, selected: usize) -> Option<usize> {
    (len != 0).then(|| (selected + 1) % len)
}

pub fn prev(len: usize, selected: usize) -> Option<usize> {
    (len != 0).then(|| (selected + len - 1) % len)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_on_screen_front_to_back() {
        let entries = vec![
            (10, 1, false, "a"),
            (20, 2, false, "b"),
            (30, 3, false, "c"),
        ];
        let ordered = order(&[(30, 3), (10, 1), (20, 2)], entries);
        let ids: Vec<u32> = ordered.iter().map(|(id, _, _, _)| *id).collect();
        assert_eq!(ids, vec![30, 10, 20]);
    }

    #[test]
    fn minimized_last_and_dropped_windows() {
        let entries = vec![
            (10, 1, false, "on"),
            (20, 2, false, "off"),
            (30, 3, false, "on-no-ax"),
            (40, 1, true, "min-a"),
            (50, 2, true, "min-b"),
        ];
        let ordered = order(&[(10, 1), (999, 9)], entries);
        let ids: Vec<u32> = ordered.iter().map(|(id, _, _, _)| *id).collect();
        assert_eq!(ids, vec![10, 40, 50]);
    }

    #[test]
    fn pid_mismatch_is_dropped_but_minimized_is_kept() {
        let entries = vec![(10, 1, false, "wrong-pid"), (11, 2, true, "min")];
        let ordered = order(&[(10, 2)], entries);
        let ids: Vec<u32> = ordered.iter().map(|(id, _, _, _)| *id).collect();
        assert_eq!(ids, vec![11]);
    }

    #[test]
    fn other_space_after_current_before_minimized_once() {
        let entries = vec![
            (40, 1, true, "min"),
            (20, 2, false, "other"),
            (10, 1, false, "current"),
        ];
        // The sequence is on-screen ids, then other-Space ids; a repeat must not list twice.
        let ordered = order(&[(10, 1), (20, 2), (20, 2)], entries);
        let ids: Vec<u32> = ordered.iter().map(|(id, _, _, _)| *id).collect();
        assert_eq!(ids, vec![10, 20, 40]);
    }

    #[test]
    fn recent_order_toggles_and_keeps_unknown_last() {
        let mut recent = Vec::new();
        let mut list = [9, 2, 1];
        remember(&mut recent, 1);
        remember(&mut recent, 2);
        sort_recent(&mut list, &recent, |&id| id);
        assert_eq!(list, [2, 1, 9]);
        remember(&mut recent, 1);
        assert_eq!(recent, [1, 2]);
        sort_recent(&mut list, &recent, |&id| id);
        assert_eq!(list, [1, 2, 9]);
    }

    #[test]
    fn next_and_prev_wrap() {
        assert_eq!(next(3, 0), Some(1));
        assert_eq!(next(3, 2), Some(0));
        assert_eq!(prev(3, 0), Some(2));
        assert_eq!(prev(3, 1), Some(0));
    }

    #[test]
    fn initial_selection_cases() {
        assert_eq!(initial_selection(0, true, true), None);
        assert_eq!(initial_selection(0, false, true), None);
        assert_eq!(initial_selection(1, true, true), Some(0));
        assert_eq!(initial_selection(1, false, true), Some(0));
        assert_eq!(initial_selection(3, true, true), Some(1));
        assert_eq!(initial_selection(3, true, false), Some(0));
        assert_eq!(initial_selection(3, false, true), Some(2));
        assert_eq!(initial_selection(3, false, false), Some(2));
    }

    #[test]
    fn empty_and_single_lists() {
        assert_eq!(next(0, 0), None);
        assert_eq!(prev(0, 0), None);
        assert_eq!(next(1, 0), Some(0));
        assert_eq!(prev(1, 0), Some(0));
    }
}
