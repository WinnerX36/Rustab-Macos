use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::NonNull;
use std::thread;

use objc2_app_kit::{NSApplicationActivationPolicy, NSWorkspace};
use objc2_application_services::{AXError, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect, CGSize,
};
use objc2_core_graphics::{
    CGRectMakeWithDictionaryRepresentation, CGWindowID, CGWindowListCopyWindowInfo,
    CGWindowListOption, kCGWindowBounds, kCGWindowLayer, kCGWindowNumber, kCGWindowOwnerPID,
};

// SAFETY: Private ApplicationServices symbol; signature matches `AXError _AXUIElementGetWindow(AXUIElementRef, CGWindowID *)`.
unsafe extern "C" {
    fn _AXUIElementGetWindow(element: &AXUIElement, window_id: *mut CGWindowID) -> AXError;
}

pub struct Window {
    pub id: u32,
    pub pid: i32,
    pub title: String,
    pub minimized: bool,
    /// Points; zero when unknown.
    pub size: (f64, f64),
    element: CFRetained<AXUIElement>,
    app: CFRetained<AXUIElement>,
}

struct SendWindows(Vec<Window>);

// SAFETY: AX elements are retained CF objects, only used by one thread at a time and handed off to the main thread after the worker finishes.
unsafe impl Send for SendWindows {}

pub fn list() -> Vec<Window> {
    let (on_screen, sizes) = on_screen_windows();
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

    order(&on_screen, entries)
        .into_iter()
        .map(|(id, _, _, mut window)| {
            if !window.minimized {
                window.size = sizes.get(&id).copied().unwrap_or_default();
            }
            window
        })
        .collect()
}

pub fn focus(window: &Window) -> Result<(), (&'static str, AXError)> {
    let mut first_error = None;
    let mut record_error = |step, error| {
        if error != AXError::Success && first_error.is_none() {
            first_error = Some((step, error));
        }
    };

    if window.minimized {
        let attribute = CFString::from_static_str("AXMinimized");
        // SAFETY: AXMinimized takes a CFBoolean on a window element.
        let error = unsafe {
            window
                .element
                .set_attribute_value(&attribute, CFBoolean::new(false))
        };
        record_error("AXMinimized", error);
    }
    let raise = CFString::from_static_str("AXRaise");
    // SAFETY: AXRaise is an action on a window element.
    let error = unsafe { window.element.perform_action(&raise) };
    record_error("AXRaise", error);
    let main_attribute = CFString::from_static_str("AXMain");
    // SAFETY: AXMain takes a CFBoolean on a window element.
    let error = unsafe {
        window
            .element
            .set_attribute_value(&main_attribute, CFBoolean::new(true))
    };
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
        let title = attribute_string(&element, "AXTitle")
            .filter(|title| !title.is_empty())
            .unwrap_or_else(|| app_name.to_string());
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
            minimized,
            size,
            element: element.clone(),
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

type OnScreen = (Vec<(u32, i32)>, HashMap<u32, (f64, f64)>);

fn on_screen_windows() -> OnScreen {
    let Some(info) = CGWindowListCopyWindowInfo(
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements,
        0,
    ) else {
        return Default::default();
    };
    // SAFETY: CFArray elements are CFType values; each element is downcast checked below.
    let windows = unsafe { CFRetained::cast_unchecked::<CFArray<CFType>>(info) };

    let mut ids = Vec::new();
    let mut sizes = HashMap::new();
    // SAFETY: CoreGraphics window key statics are immutable CFStrings.
    let bounds_key = unsafe { kCGWindowBounds };
    // SAFETY: CoreGraphics window key statics are immutable CFStrings.
    let layer_key = unsafe { kCGWindowLayer };
    // SAFETY: CoreGraphics window key statics are immutable CFStrings.
    let number_key = unsafe { kCGWindowNumber };
    // SAFETY: CoreGraphics window key statics are immutable CFStrings.
    let pid_key = unsafe { kCGWindowOwnerPID };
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
        ids.push((id as u32, pid as i32));
        if let Some(bounds) = dict
            .get(bounds_key)
            .and_then(|value| value.downcast::<CFDictionary>().ok())
        {
            let mut rect = CGRect::default();
            // SAFETY: bounds is a CFDictionary and rect is a valid out pointer.
            if unsafe { CGRectMakeWithDictionaryRepresentation(Some(&bounds), &mut rect) } {
                sizes.insert(id as u32, (rect.size.width, rect.size.height));
            }
        }
    }
    (ids, sizes)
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
