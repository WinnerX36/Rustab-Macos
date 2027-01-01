use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::NonNull;
use std::thread;
use std::time::Duration;

use objc2_app_kit::{
    NSApplicationActivationOptions, NSApplicationActivationPolicy, NSRunningApplication,
    NSWorkspace, NSWorkspaceOpenConfiguration,
};
use objc2_application_services::{AXError, AXUIElement, AXValue, AXValueType};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFDictionary, CFNumber, CFRetained, CFString, CFType, CFURL, CGPoint,
    CGRect, CGSize,
};
use objc2_core_graphics::{
    CGImage, CGPreflightScreenCaptureAccess, CGRectMakeWithDictionaryRepresentation, CGWindowID,
    CGWindowListCopyWindowInfo, CGWindowListOption, kCGWindowBounds, kCGWindowLayer, kCGWindowName,
    kCGWindowNumber, kCGWindowOwnerPID,
};
use objc2_foundation::NSURL;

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
    // `CFArrayRef (int cid)`, as yabai (MIT) declares it; recalled, then confirmed by running it.
    fn SLSCopyManagedDisplaySpaces(cid: i32) -> *mut CFArray;
    // As yabai (MIT) declares it; confirmed by running it.
    fn SLSCopyWindowsWithOptionsAndTags(
        cid: i32,
        owner: u32,
        spaces: &CFArray,
        options: u32,
        set_tags: *mut u64,
        clear_tags: *mut u64,
    ) -> *mut CFArray;
    // Needs Screen Recording. Found by running it, like the option value below.
    fn SLSHWCaptureWindowList(
        cid: i32,
        ids: *const CGWindowID,
        count: i32,
        options: u32,
    ) -> *mut CFArray;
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
/// Space mask for every Space a window is on.
const ALL_SPACES: i32 = 7;
/// Leaves out closed windows an app keeps, and minimized and hidden ones.
const OPEN_WINDOWS: u32 = 2;
const FULL_SCREEN_SPACE: i64 = 4;
const USER_GENERATED: u32 = 0x200;
/// One pixel per point, and the whole window even when it is covered.
const CAPTURE_OPTIONS: u32 = 1 << 11 | 1 << 9;

/// The Space number shown on an entry.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum SpaceMark {
    /// The display has one Space, or the Space is unknown or was not asked for.
    #[default]
    None,
    /// Counted from 1 on its own display, in Mission Control order.
    Number(usize),
    /// On more than one Space of a display: shown on all of them.
    All,
}

/// `displays` holds each display's Space IDs in order; `ids` are the window's Spaces.
fn space_mark(ids: &[i64], displays: &[Vec<i64>]) -> SpaceMark {
    for spaces in displays {
        let mut found = spaces.iter().enumerate().filter(|(_, id)| ids.contains(id));
        if let Some((at, _)) = found.next() {
            return if spaces.len() < 2 {
                SpaceMark::None
            } else if found.next().is_some() {
                SpaceMark::All
            } else {
                SpaceMark::Number(at + 1)
            };
        }
    }
    SpaceMark::None
}

/// What is known about one list entry, as plain data.
#[derive(Clone, Default)]
pub struct Info {
    /// Zero for an app without a window.
    pub id: u32,
    pub pid: i32,
    /// May be empty.
    pub title: String,
    pub app_name: String,
    /// Empty unless asked for.
    pub bundle_id: String,
    pub minimized: bool,
    /// The app is hidden; false unless hidden apps were asked for.
    pub hidden: bool,
    pub other_space: bool,
    /// On no Space that is showing. The three below are only set when Spaces were asked for.
    pub away: bool,
    pub full_screen: bool,
    pub space_mark: SpaceMark,
    /// The app is hidden and the hidden icon is wanted. Apart from `hidden`, which changes
    /// what focusing does.
    pub hidden_mark: bool,
    /// Position in Mission Control order.
    pub space: usize,
    /// CoreGraphics coordinates (top-left origin).
    pub center: Option<(f64, f64)>,
    /// Not on the switcher's screen; set by the caller.
    pub other_screen: bool,
    /// Points; zero when unknown.
    pub size: (f64, f64),
    /// Position in the list as opened, which search keeps; set by the caller.
    pub place: usize,
}

/// The extra queries the current settings need.
#[derive(Clone, Copy, Default)]
pub struct Needs {
    pub hidden: bool,
    pub windowless: bool,
    pub bundle_ids: bool,
    pub spaces: bool,
    /// Positions of minimized windows; others come with the CG snapshot.
    pub positions: bool,
}

pub struct Window {
    pub info: Info,
    /// None for a window AX does not report (another Space) and for an app without a window.
    element: Option<CFRetained<AXUIElement>>,
    app: CFRetained<AXUIElement>,
}

impl std::ops::Deref for Window {
    type Target = Info;

    fn deref(&self) -> &Info {
        &self.info
    }
}

/// The listed windows, and whether AX reported no window of any kind.
struct SendWindows(Option<(Vec<Window>, bool)>);

// SAFETY: AX elements are retained CF objects, only used by one thread at a time and handed off to the main thread after the worker finishes.
unsafe impl Send for SendWindows {}

pub fn list(needs: Needs) -> Vec<Window> {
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
    // Apps that answered AX and have no window there.
    let mut empty = Vec::new();

    let mut entries = Vec::new();
    thread::scope(|scope| {
        let handles: Vec<_> = apps
            .into_iter()
            .map(|(pid, name)| {
                let positions = needs.positions;
                let query = move || SendWindows(query_app(pid, &name, positions));
                (pid, scope.spawn(query))
            })
            .collect();
        for (pid, handle) in handles {
            if let Ok(SendWindows(Some((windows, none)))) = handle.join() {
                if none {
                    empty.push(pid);
                }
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
    let open = open_windows(connection);
    // A closed window keeps its Space. Without an answer, or for a hidden app, it may be open.
    let maybe_open = |id, pid| open.as_ref().is_none_or(|ids| ids.contains(&id)) || is_hidden(pid);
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
            || known.is_none() && !maybe_open(candidate.id, app_pid)
        {
            continue;
        }
        sequence.push((candidate.id, app_pid));
        match known {
            Some(position) => entries[position].3.info.other_space = true,
            None => {
                // SAFETY: pid belongs to a running application.
                let app = unsafe { AXUIElement::new_application(app_pid) };
                let window = Window {
                    info: Info {
                        id: candidate.id,
                        pid: app_pid,
                        title: candidate.title.clone(),
                        app_name: app_name.clone(),
                        other_space: true,
                        ..Info::default()
                    },
                    element: None,
                    app,
                };
                entries.push((candidate.id, app_pid, false, window));
            }
        }
    }

    let hidden: HashSet<i32> = if needs.hidden {
        names
            .keys()
            .copied()
            .filter(|&pid| is_hidden(pid))
            .collect()
    } else {
        HashSet::new()
    };
    // Windows of hidden apps are off screen on a showing Space, so nothing above lists them.
    for entry in &entries {
        if !entry.2 && hidden.contains(&entry.1) && !showing.contains(&entry.0) {
            sequence.push((entry.0, entry.1));
        }
    }

    let frames: HashMap<u32, &CgWindow> = all.iter().map(|w| (w.id, w)).collect();
    let mut windows: Vec<Window> = order(&sequence, entries)
        .into_iter()
        .map(|(id, _, _, mut window)| {
            if !window.minimized
                && let Some(cg) = frames.get(&id)
            {
                window.info.size = cg.size;
                window.info.center = cg.center;
            }
            window
        })
        .collect();

    if needs.windowless {
        // Without Screen Recording every CG title is empty.
        let titled = CGPreflightScreenCaptureAccess();
        empty.retain(|&pid| {
            !has_window(pid, &all, &showing, titled, |id| {
                hidden_space(connection, id) && maybe_open(id, pid)
            })
        });
        for pid in empty {
            windows.push(Window {
                info: Info {
                    pid,
                    app_name: names.get(&pid).cloned().unwrap_or_default(),
                    ..Info::default()
                },
                element: None,
                // SAFETY: pid belongs to a running application.
                app: unsafe { AXUIElement::new_application(pid) },
            });
        }
    }

    let spaces = if needs.spaces {
        managed_spaces(connection)
    } else {
        Default::default()
    };
    for window in &mut windows {
        let info = &mut window.info;
        info.hidden = hidden.contains(&info.pid);
        if needs.bundle_ids {
            info.bundle_id = running(info.pid)
                .and_then(|app| app.bundleIdentifier())
                .map(|id| id.to_string())
                .unwrap_or_default();
        }
        if needs.spaces && info.id != 0 {
            let ids = spaces_of(connection, info.id);
            place_on_spaces(info, &ids, &spaces);
            info.away = info.other_space
                || ((info.minimized || info.hidden)
                    && !ids.is_empty()
                    && !ids.iter().any(|id| spaces.current.contains(id)));
        }
    }
    windows
}

fn place_on_spaces(info: &mut Info, ids: &[i64], spaces: &Managed) {
    let place = |id| spaces.all.iter().position(|&(other, _)| other == id);
    info.space = ids
        .iter()
        .filter_map(|&id| place(id))
        .min()
        .unwrap_or(usize::MAX);
    info.full_screen = !ids.is_empty()
        && ids
            .iter()
            .all(|&id| place(id).is_some_and(|at| spaces.all[at].1 == FULL_SCREEN_SPACE));
    info.space_mark = space_mark(ids, &spaces.displays);
}

/// Reads the Space data again after full screen: a Space that comes or goes renumbers the rest.
pub fn refresh_spaces<'a>(list: impl Iterator<Item = &'a mut Info>) {
    // SAFETY: returns this process's window server connection.
    let connection = unsafe { SLSMainConnectionID() };
    let spaces = managed_spaces(connection);
    for info in list.filter(|info| info.id != 0) {
        place_on_spaces(info, &spaces_of(connection, info.id), &spaces);
    }
}

fn running(pid: i32) -> Option<objc2::rc::Retained<NSRunningApplication>> {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
}

pub fn is_hidden(pid: i32) -> bool {
    running(pid).is_some_and(|app| app.isHidden())
}

fn spaces_of(connection: i32, id: u32) -> Vec<i64> {
    let ids = CFArray::from_retained_objects(&[CFNumber::new_i64(id.into())]);
    // SAFETY: connection is ours and ids is a CFArray of window numbers.
    let spaces = unsafe { SLSCopySpacesForWindows(connection, ALL_SPACES, ids.as_opaque()) };
    let Some(spaces) = NonNull::new(spaces) else {
        return Vec::new();
    };
    // SAFETY: Copy rule; a non-null result is a +1 retained array.
    let spaces = unsafe { CFRetained::from_raw(spaces) };
    // SAFETY: CFArray elements are CFType values; each element is downcast checked below.
    let spaces = unsafe { CFRetained::cast_unchecked::<CFArray<CFType>>(spaces) };
    spaces
        .iter()
        .filter_map(|value| value.downcast::<CFNumber>().ok()?.as_i64())
        .collect()
}

type Dict = CFDictionary<CFString, CFType>;

fn dictionary(value: CFRetained<CFType>) -> Option<CFRetained<Dict>> {
    let dict = value.downcast::<CFDictionary>().ok()?;
    // SAFETY: window server dictionaries have CFString keys and CFType values.
    Some(unsafe { CFRetained::cast_unchecked::<Dict>(dict) })
}

fn number(dict: &Dict, key: &'static str) -> Option<i64> {
    let value = dict.get(&CFString::from_static_str(key))?;
    value.downcast::<CFNumber>().ok()?.as_i64()
}

fn array(value: CFRetained<CFType>) -> Option<CFRetained<CFArray<CFType>>> {
    let array = value.downcast::<CFArray>().ok()?;
    // SAFETY: CFArray elements are CFType values; each element is downcast checked by the caller.
    Some(unsafe { CFRetained::cast_unchecked::<CFArray<CFType>>(array) })
}

#[derive(Default)]
struct Managed {
    /// Every Space as (ID, type) in Mission Control order.
    all: Vec<(i64, i64)>,
    /// The IDs showing now.
    current: Vec<i64>,
    /// Each display's Space IDs in order.
    displays: Vec<Vec<i64>>,
}

fn managed_spaces(connection: i32) -> Managed {
    let mut found = Managed::default();
    // SAFETY: connection is this process's window server connection.
    let Some(displays) = NonNull::new(unsafe { SLSCopyManagedDisplaySpaces(connection) }) else {
        return found;
    };
    // SAFETY: Copy rule; a non-null result is a +1 retained array.
    let displays = unsafe { CFRetained::from_raw(displays) };
    // SAFETY: CFArray elements are CFType values; each element is downcast checked below.
    let displays = unsafe { CFRetained::cast_unchecked::<CFArray<CFType>>(displays) };
    for display in displays.iter().filter_map(dictionary) {
        if let Some(id) = display
            .get(&CFString::from_static_str("Current Space"))
            .and_then(dictionary)
            .and_then(|space| number(&space, "id64"))
        {
            found.current.push(id);
        }
        let Some(spaces) = display
            .get(&CFString::from_static_str("Spaces"))
            .and_then(array)
        else {
            continue;
        };
        let mut on_display = Vec::new();
        for space in spaces.iter().filter_map(dictionary) {
            if let Some(id) = number(&space, "id64") {
                found.all.push((id, number(&space, "type").unwrap_or(0)));
                on_display.push(id);
            }
        }
        found.displays.push(on_display);
    }
    found
}

/// Whether CoreGraphics shows a window of `pid`: on screen, or on a Space that is not showing.
fn has_window(
    pid: i32,
    all: &[CgWindow],
    showing: &HashSet<u32>,
    titled: bool,
    elsewhere: impl Fn(u32) -> bool,
) -> bool {
    all.iter().any(|w| {
        w.pid == pid
            && (showing.contains(&w.id) || (!titled || !w.title.is_empty()) && elsewhere(w.id))
    })
}

/// The open windows on every Space, or None without an answer.
fn open_windows(connection: i32) -> Option<HashSet<u32>> {
    let spaces: Vec<_> = managed_spaces(connection)
        .all
        .iter()
        .map(|&(id, _)| CFNumber::new_i64(id))
        .collect();
    let spaces = CFArray::from_retained_objects(&spaces);
    let (mut set, mut clear) = (0, 0);
    // SAFETY: connection is ours, spaces is a CFArray of Space IDs and both tags are valid pointers.
    let ids = unsafe {
        SLSCopyWindowsWithOptionsAndTags(
            connection,
            0,
            spaces.as_opaque(),
            OPEN_WINDOWS,
            &mut set,
            &mut clear,
        )
    };
    // SAFETY: Copy rule; a non-null result is a +1 retained array.
    let ids = unsafe { CFRetained::from_raw(NonNull::new(ids)?) };
    // SAFETY: CFArray elements are CFType values; each element is downcast checked below.
    let ids = unsafe { CFRetained::cast_unchecked::<CFArray<CFType>>(ids) };
    let ids = ids.iter().filter_map(|value| {
        let id = value.downcast::<CFNumber>().ok()?.as_i64()?;
        u32::try_from(id).ok()
    });
    Some(ids.collect())
}

fn hidden_space(connection: i32, id: u32) -> bool {
    let ids = CFArray::from_retained_objects(&[CFNumber::new_i64(id.into())]);
    // SAFETY: connection is ours and ids is a CFArray of window numbers.
    let spaces =
        unsafe { SLSCopySpacesForWindows(connection, SPACES_NOT_SHOWING, ids.as_opaque()) };
    // SAFETY: Copy rule; a non-null result is a +1 retained array.
    NonNull::new(spaces).is_some_and(|spaces| !unsafe { CFRetained::from_raw(spaces) }.is_empty())
}

/// The Dock's badge text for each of `paths` (app bundles). Blocks on AX: not for the main
/// thread. The text is private: never log it.
pub fn dock_badges(dock: i32, paths: &[(i32, PathBuf)]) -> Vec<(i32, String)> {
    let children = |element: &AXUIElement| -> Vec<CFRetained<AXUIElement>> {
        copy_attribute(element, &CFString::from_static_str("AXChildren"))
            .and_then(array)
            .map(|children| {
                children
                    .iter()
                    .filter_map(|child| child.downcast::<AXUIElement>().ok())
                    .collect()
            })
            .unwrap_or_default()
    };
    // SAFETY: dock is the pid of the running Dock.
    let dock = unsafe { AXUIElement::new_application(dock) };
    let mut found = Vec::new();
    for list in children(&dock) {
        if attribute_string(&list, "AXRole").as_deref() != Some("AXList") {
            continue;
        }
        for item in children(&list) {
            if attribute_string(&item, "AXSubrole").as_deref() != Some("AXApplicationDockItem") {
                continue;
            }
            let path = copy_attribute(&item, &CFString::from_static_str("AXURL"))
                .and_then(|value| value.downcast::<CFURL>().ok())
                .and_then(|url| url.to_file_path());
            let Some(path) = path else {
                continue;
            };
            let mut same = paths.iter().filter(|(_, other)| *other == path).peekable();
            if same.peek().is_none() {
                continue;
            }
            if let Some(text) = attribute_string(&item, "AXStatusLabel") {
                found.extend(same.map(|&(pid, _)| (pid, text.clone())));
            }
        }
    }
    found
}

/// A picture of a window on any Space, for when ScreenCaptureKit cannot give one.
pub fn picture(id: u32) -> Option<CFRetained<CGImage>> {
    // SAFETY: the connection is ours and the pointer is valid for one window number.
    let images = unsafe { SLSHWCaptureWindowList(SLSMainConnectionID(), &id, 1, CAPTURE_OPTIONS) };
    // SAFETY: Copy rule; a non-null result is a +1 retained array of CGImage.
    let images: CFRetained<CFArray<CGImage>> =
        unsafe { CFRetained::cast_unchecked(CFRetained::from_raw(NonNull::new(images)?)) };
    images.get(0)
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

/// Opens the app as a click on its Dock icon does.
fn open_app(pid: i32) -> Result<(), (&'static str, i32)> {
    let url = running(pid).and_then(|app| app.bundleURL());
    let Some(url): Option<objc2::rc::Retained<NSURL>> = url else {
        return Err(("bundle URL", 0));
    };
    NSWorkspace::sharedWorkspace().openApplicationAtURL_configuration_completionHandler(
        &url,
        &NSWorkspaceOpenConfiguration::configuration(),
        None,
    );
    Ok(())
}

/// The window's center in CoreGraphics coordinates, read again where AX allows: a window that
/// was minimized or changed since the list was made has its frame now.
pub fn center(window: &Window) -> Option<(f64, f64)> {
    if window.id == 0 {
        return None;
    }
    let fresh = window.element.as_ref().and_then(|element| {
        let (x, y) = ax_position(element)?;
        let (width, height) = ax_size(element)?;
        Some((x + width / 2.0, y + height / 2.0))
    });
    fresh.or(window.info.center)
}

pub fn focus(window: &Window) -> Result<(), (&'static str, i32)> {
    if window.id == 0 {
        return open_app(window.pid);
    }
    if window.hidden
        && let Some(app) = running(window.pid)
    {
        // A false result is not final: the focus calls below may still bring the app up.
        app.unhide();
    }
    // A window listed from another Space has no element, even if its Space is showing by now.
    let Some(element) = window.element.as_ref().filter(|_| !window.other_space) else {
        return focus_other_space(window);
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

#[derive(Clone, Copy)]
pub enum Action {
    Close,
    Minimize,
    FullScreen,
}

#[derive(Clone, Copy)]
pub enum Done {
    Failed,
    Gone,
    Minimized(bool),
    /// Full screen changed, so any window may have changed Space.
    Spaces,
}

struct Element {
    window: CFRetained<AXUIElement>,
    app: CFRetained<AXUIElement>,
}

// SAFETY: retained CF objects; AX calls may be made from any thread.
unsafe impl Send for Element {}

/// Runs the action off the main thread and reports through `done`, which a window that never
/// closes (a save dialog, say) does not call. False without an element for exactly this window.
pub fn act(window: &Window, action: Action, done: impl FnOnce(Done) + Send + 'static) -> bool {
    let (Some(element), id) = (&window.element, window.id) else {
        return false;
    };
    let element = Element {
        window: element.clone(),
        app: window.app.clone(),
    };
    thread::spawn(move || {
        // The whole struct moves, not its non-Send fields.
        let element = element;
        if let Some(result) = perform(&element, id, action) {
            done(result);
        }
    });
    true
}

fn perform(element: &Element, id: u32, action: Action) -> Option<Done> {
    // A timeout leaves the outcome unknown, so it is not a failure.
    let sent = |error| error == AXError::Success || error == AXError::CannotComplete;
    let window = &element.window;
    // Never trust an element that now stands for something else.
    if window_id(window) != Some(id) {
        return Some(Done::Failed);
    }
    match action {
        Action::Close => {
            let button = copy_attribute(window, &CFString::from_static_str("AXCloseButton"))
                .and_then(|value| value.downcast::<AXUIElement>().ok());
            let Some(button) = button else {
                return Some(Done::Failed);
            };
            // SAFETY: AXPress is an action on a button element.
            let error = unsafe { button.perform_action(&CFString::from_static_str("AXPress")) };
            if !sent(error) {
                return Some(Done::Failed);
            }
            // Ten seconds leaves time to answer a dialog.
            for _ in 0..50 {
                thread::sleep(Duration::from_millis(200));
                if window_gone(&element.app, id) {
                    return Some(Done::Gone);
                }
            }
            None
        }
        Action::Minimize | Action::FullScreen => {
            let minimize = matches!(action, Action::Minimize);
            let name = if minimize {
                "AXMinimized"
            } else {
                "AXFullScreen"
            };
            let Some(on) = attribute_bool(window, name) else {
                return Some(Done::Failed);
            };
            let attribute = CFString::from_static_str(name);
            // SAFETY: both attributes take a CFBoolean on a window element.
            let error = unsafe { window.set_attribute_value(&attribute, CFBoolean::new(!on)) };
            if !sent(error) {
                Some(Done::Failed)
            } else if minimize {
                // The animation can outlast the messaging timeout.
                let confirmed = (0..10).any(|_| {
                    thread::sleep(Duration::from_millis(200));
                    attribute_bool(window, name) == Some(!on)
                });
                (confirmed || error == AXError::Success).then_some(Done::Minimized(!on))
            } else {
                // The Space transition is animated.
                thread::sleep(Duration::from_millis(1500));
                Some(Done::Spaces)
            }
        }
    }
}

/// Whether the window is on a Space that is not showing.
pub fn on_other_space(id: u32) -> bool {
    // SAFETY: returns this process's window server connection.
    hidden_space(unsafe { SLSMainConnectionID() }, id)
}

/// Only a full answer without the window counts. AXWindows omits windows on other Spaces.
fn window_gone(app: &AXUIElement, id: u32) -> bool {
    !on_other_space(id)
        && copy_attribute(app, &CFString::from_static_str("AXWindows"))
            .and_then(array)
            .is_some_and(|windows| {
                !windows.iter().any(|element| {
                    element.downcast::<AXUIElement>().is_ok_and(|element| {
                        // No answer could be this window; no ID (Finder's desktop) cannot.
                        match lookup_id(&element) {
                            Ok(found) => found == id,
                            Err(error) => error == AXError::CannotComplete,
                        }
                    })
                })
            })
}

/// Whether a window of `pid` on screen is on a full-screen Space. No AX, so it cannot stall.
pub fn is_full_screen(pid: i32) -> bool {
    // SAFETY: returns this process's window server connection.
    let connection = unsafe { SLSMainConnectionID() };
    let spaces = managed_spaces(connection);
    cg_windows(CGWindowListOption::OptionOnScreenOnly)
        .iter()
        .filter(|window| window.pid == pid)
        .any(|window| {
            spaces_of(connection, window.id).iter().any(|id| {
                spaces.current.contains(id) && spaces.all.contains(&(*id, FULL_SCREEN_SPACE))
            })
        })
}

/// None when the app did not answer.
fn query_app(pid: i32, app_name: &str, positions: bool) -> Option<(Vec<Window>, bool)> {
    // SAFETY: pid belongs to a running application.
    let app = unsafe { AXUIElement::new_application(pid) };
    let attribute = CFString::from_static_str("AXWindows");
    let value = copy_attribute(&app, &attribute)?;
    let Ok(array) = value.downcast::<CFArray>() else {
        return None;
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
        let center = (minimized && positions)
            .then(|| ax_position(&element))
            .flatten()
            .map(|(x, y)| (x + size.0 / 2.0, y + size.1 / 2.0));
        windows.push(Window {
            info: Info {
                id,
                pid,
                title,
                app_name: app_name.to_string(),
                minimized,
                size,
                center,
                ..Info::default()
            },
            element: Some(element.clone()),
            app: app.clone(),
        });
    }
    Some((windows, array.is_empty()))
}

fn ax_position(element: &AXUIElement) -> Option<(f64, f64)> {
    let attribute = CFString::from_static_str("AXPosition");
    let value = copy_attribute(element, &attribute)?
        .downcast::<AXValue>()
        .ok()?;
    let mut point = CGPoint::new(0.0, 0.0);
    let out = NonNull::from(&mut point).cast::<c_void>();
    // SAFETY: out points to a CGPoint, matching the requested AXValueType.
    let ok = unsafe { value.value(AXValueType::CGPoint, out) };
    ok.then_some((point.x, point.y))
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
    lookup_id(element).ok().filter(|&id| id != 0)
}

fn lookup_id(element: &AXUIElement) -> Result<u32, AXError> {
    let mut id: CGWindowID = 0;
    // SAFETY: element is a valid AX element and id is a valid out pointer.
    let error = unsafe { _AXUIElementGetWindow(element, &mut id) };
    if error == AXError::Success {
        Ok(id)
    } else {
        Err(error)
    }
}

struct CgWindow {
    id: u32,
    pid: i32,
    /// Empty without Screen Recording.
    title: String,
    size: (f64, f64),
    center: Option<(f64, f64)>,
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
        let mut center = None;
        if let Some(bounds) = dict
            .get(bounds_key)
            .and_then(|value| value.downcast::<CFDictionary>().ok())
        {
            let mut rect = CGRect::default();
            // SAFETY: bounds is a CFDictionary and rect is a valid out pointer.
            if unsafe { CGRectMakeWithDictionaryRepresentation(Some(&bounds), &mut rect) } {
                size = (rect.size.width, rect.size.height);
                center = Some((
                    rect.origin.x + rect.size.width / 2.0,
                    rect.origin.y + rect.size.height / 2.0,
                ));
            }
        }
        found.push(CgWindow {
            id: id as u32,
            pid: pid as i32,
            title,
            size,
            center,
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
    fn any_visible_or_elsewhere_window_is_a_window() {
        let cg = |id, title: &str| CgWindow {
            id,
            pid: 1,
            title: title.into(),
            size: (0.0, 0.0),
            center: None,
        };
        let check = |all: &[CgWindow], showing: &[u32], titled, elsewhere| {
            let showing = showing.iter().copied().collect();
            has_window(1, all, &showing, titled, |_| elsewhere)
        };
        assert!(!check(&[], &[], true, true));
        // On screen counts, with or without a title.
        assert!(check(&[cg(5, "")], &[5], true, false));
        // Ordered out on a showing Space does not.
        assert!(!check(&[cg(5, "t")], &[], true, false));
        assert!(check(&[cg(5, "t")], &[], true, true));
        assert!(!check(&[cg(5, "")], &[], true, true));
        assert!(check(&[cg(5, "")], &[], false, true));
    }

    #[test]
    fn space_numbers_count_per_display() {
        let displays = vec![vec![10, 11, 12], vec![20, 21], vec![30]];
        let mark = |ids: &[i64]| space_mark(ids, &displays);
        assert_eq!(mark(&[12]), SpaceMark::Number(3));
        assert_eq!(mark(&[20]), SpaceMark::Number(1));
        // The only Space of its display, and unknown Spaces.
        assert_eq!(mark(&[30]), SpaceMark::None);
        assert_eq!(mark(&[99]), SpaceMark::None);
        assert_eq!(mark(&[]), SpaceMark::None);
        assert_eq!(mark(&[10, 11, 12]), SpaceMark::All);
    }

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
    fn remember_moves_to_front() {
        let mut recent = Vec::new();
        for id in [1, 2, 1] {
            remember(&mut recent, id);
        }
        assert_eq!(recent, [1, 2]);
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
