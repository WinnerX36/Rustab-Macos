use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua,
    NSBackingStoreType, NSColor, NSEvent, NSFont, NSImage, NSImageScaling, NSImageView,
    NSLineBreakMode, NSPanel, NSPopUpMenuWindowLevel, NSRunningApplication, NSScreen, NSTextField,
    NSView, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
    NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};

use crate::windows::Window;

const PANEL_PADDING: f64 = 28.0;
const PANEL_RADIUS: f64 = 36.0;
const GAP: f64 = 12.0;
const TILE_PADDING: f64 = 12.0;
const ICON: f64 = 28.0;
const TITLE_HEIGHT: f64 = 22.0;
const HEADER_GAP: f64 = 8.0;
const BADGE: f64 = 18.0;
const THUMB_HEIGHT: f64 = 178.0;
const MIN_THUMB_HEIGHT: f64 = 60.0;
const MIN_THUMB_WIDTH: f64 = 120.0;
const MAX_THUMB_WIDTH: f64 = 320.0;
const LARGE_ICON: f64 = 96.0;

/// Tile frame with a top-left origin inside the panel.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Frame {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

#[derive(Debug, PartialEq)]
struct Layout {
    size: (f64, f64),
    thumb_height: f64,
    /// Window index of the first visible tile.
    first: usize,
    tiles: Vec<Frame>,
}

fn aspect((w, h): (f64, f64)) -> f64 {
    if w > 0.0 && h > 0.0 && (w / h).is_finite() {
        w / h
    } else {
        1.6
    }
}

fn thumb_width(window: (f64, f64), height: f64) -> f64 {
    (height * aspect(window)).clamp(MIN_THUMB_WIDTH, MAX_THUMB_WIDTH)
}

/// Displayed image size: the window scaled to fit inside the thumbnail area.
fn fit(window: (f64, f64), area: (f64, f64)) -> (f64, f64) {
    let ratio = aspect(window);
    if ratio > area.0 / area.1 {
        (area.0, area.0 / ratio)
    } else {
        (area.1 * ratio, area.1)
    }
}

fn layout(sizes: &[(f64, f64)], max: (f64, f64), selected: Option<usize>) -> Layout {
    let inner_width = max.0 - 2.0 * PANEL_PADDING;
    let inner_height = max.1 - 2.0 * PANEL_PADDING;
    let mut thumb_height = THUMB_HEIGHT;
    loop {
        let tile_height = TILE_PADDING * 2.0 + ICON + HEADER_GAP + thumb_height;
        // Each row: (first window index, tile widths, total width).
        let mut rows: Vec<(usize, Vec<f64>, f64)> = Vec::new();
        for (index, &size) in sizes.iter().enumerate() {
            let thumb = thumb_width(size, thumb_height);
            let width = (thumb + 2.0 * TILE_PADDING).min(inner_width);
            match rows.last_mut() {
                Some((_, widths, total)) if *total + GAP + width <= inner_width => {
                    widths.push(width);
                    *total += GAP + width;
                }
                _ => rows.push((index, vec![width], width)),
            }
        }
        let fitting = (((inner_height + GAP) / (tile_height + GAP)) as usize).max(1);
        if rows.len() > fitting && thumb_height > MIN_THUMB_HEIGHT {
            thumb_height = (thumb_height - 10.0).max(MIN_THUMB_HEIGHT);
            continue;
        }

        // Fixed pages of rows, so the grid does not move on every Tab.
        let selected_row = rows
            .iter()
            .rposition(|row| row.0 <= selected.unwrap_or(0))
            .unwrap_or(0);
        let page = selected_row / fitting * fitting;
        let visible = &rows[page..rows.len().min(page + fitting)];
        let widest = visible.iter().map(|row| row.2).fold(0.0, f64::max);
        let count = visible.len() as f64;
        let size = (
            widest + 2.0 * PANEL_PADDING,
            count * tile_height + (count - 1.0).max(0.0) * GAP + 2.0 * PANEL_PADDING,
        );
        let mut tiles = Vec::new();
        for (row, (_, widths, total)) in visible.iter().enumerate() {
            let mut x = (size.0 - total) / 2.0;
            let y = PANEL_PADDING + row as f64 * (tile_height + GAP);
            for &w in widths {
                tiles.push(Frame {
                    x,
                    y,
                    w,
                    h: tile_height,
                });
                x += w + GAP;
            }
        }
        return Layout {
            size,
            thumb_height,
            first: visible.first().map_or(0, |row| row.0),
            tiles,
        };
    }
}

struct Item {
    title: String,
    minimized: bool,
    size: (f64, f64),
    icon: Option<Retained<NSImage>>,
    thumbnail: Option<Retained<NSImage>>,
}

struct Tile {
    view: Retained<NSView>,
    picture: Retained<NSImageView>,
}

struct Ui {
    panel: Retained<NSPanel>,
    effect: Retained<NSVisualEffectView>,
    items: Vec<Item>,
    tiles: Vec<Tile>,
    selected: Option<usize>,
    first: usize,
    thumb_height: f64,
    max: (f64, f64),
    screen: NSRect,
    /// Backing scale of that screen.
    scale: f64,
}

thread_local! {
    // The state is moved out while in use, so no borrow is held across AppKit calls.
    static UI: Cell<Option<Box<Ui>>> = const { Cell::new(None) };
}

fn with_ui(action: impl FnOnce(&mut Ui)) {
    if let Some(mut ui) = UI.take() {
        action(&mut ui);
        UI.set(Some(ui));
    }
}

/// Creates the hidden panel early, so the first open is fast.
pub(crate) fn warm_up() {
    let mtm = MainThreadMarker::new().expect("main thread");
    let ui = UI.take().unwrap_or_else(|| Box::new(create(mtm)));
    UI.set(Some(ui));
}

/// A thumbnail to capture: window index, window ID and pixel size.
pub(crate) type Request = (usize, u32, usize, usize);

/// Shows the panel with icons and returns the thumbnails it wants.
pub(crate) fn show(windows: &[Window], selected: Option<usize>) -> Vec<Request> {
    let mtm = MainThreadMarker::new().expect("main thread");
    let mut ui = UI.take().unwrap_or_else(|| Box::new(create(mtm)));
    let Some((screen, scale)) = screen(mtm) else {
        UI.set(Some(ui));
        return Vec::new();
    };
    ui.screen = screen;
    ui.max = (screen.size.width * 0.9, screen.size.height * 0.85);
    ui.selected = selected;
    ui.scale = scale;
    ui.items = windows
        .iter()
        .map(|window| Item {
            title: window.title.clone(),
            minimized: window.minimized,
            size: window.size,
            icon: NSRunningApplication::runningApplicationWithProcessIdentifier(window.pid)
                .and_then(|app| app.icon()),
            thumbnail: None,
        })
        .collect();
    rebuild(&mut ui, mtm);
    ui.panel.orderFrontRegardless();
    let requests = windows
        .iter()
        .enumerate()
        .filter(|(_, window)| !window.minimized)
        .map(|(index, window)| {
            let thumb = thumb_width(window.size, ui.thumb_height);
            let (w, h) = fit(window.size, (thumb, ui.thumb_height));
            let pixels = |points: f64| (points * scale).round().max(1.0) as usize;
            (index, window.id, pixels(w), pixels(h))
        })
        .collect();
    UI.set(Some(ui));
    requests
}

pub(crate) fn update(selected: Option<usize>) {
    with_ui(|ui| {
        let old = std::mem::replace(&mut ui.selected, selected);
        let sizes: Vec<_> = ui.items.iter().map(|item| item.size).collect();
        if layout(&sizes, ui.max, selected).first != ui.first {
            rebuild(ui, MainThreadMarker::new().expect("main thread"));
            return;
        }
        for (index, on) in [(old, false), (selected, true)] {
            if let Some(tile) = index
                .and_then(|index| index.checked_sub(ui.first))
                .and_then(|offset| ui.tiles.get(offset))
            {
                set_selected(&tile.view, on);
            }
        }
    });
}

pub(crate) fn set_thumbnail(index: usize, image: &CGImage) {
    with_ui(|ui| {
        let Some(item) = ui.items.get_mut(index) else {
            return;
        };
        let size = NSSize::new(
            CGImage::width(Some(image)) as f64 / ui.scale,
            CGImage::height(Some(image)) as f64 / ui.scale,
        );
        let image = NSImage::initWithCGImage_size(NSImage::alloc(), image, size);
        item.thumbnail = Some(image.clone());
        if let Some(tile) = index
            .checked_sub(ui.first)
            .and_then(|offset| ui.tiles.get(offset))
        {
            let area = tile.view.frame().size;
            let area = (area.width - 2.0 * TILE_PADDING, ui.thumb_height);
            set_picture(&tile.picture, &image, fit(item.size, area), area, true);
        }
    });
}

/// Hides the panel and releases all tiles and images.
pub(crate) fn hide() {
    with_ui(|ui| {
        ui.panel.orderOut(None);
        for tile in ui.tiles.drain(..) {
            tile.view.removeFromSuperview();
        }
        ui.items.clear();
    });
}

fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
}

fn layer(view: &NSView) -> Option<Retained<AnyObject>> {
    view.setWantsLayer(true);
    // SAFETY: a layer-backed NSView responds to layer with a CALayer or nil.
    unsafe { msg_send![view, layer] }
}

fn style_layer(view: &NSView, radius: f64, border: f64, color: &NSColor, fill: &NSColor) {
    let Some(layer) = layer(view) else {
        return;
    };
    let (color, fill) = (color.CGColor(), fill.CGColor());
    // SAFETY: these are CALayer setters with matching argument types.
    unsafe {
        let _: () = msg_send![&*layer, setCornerRadius: radius];
        let _: () = msg_send![&*layer, setMasksToBounds: true];
        let _: () = msg_send![&*layer, setBorderWidth: border];
        let _: () = msg_send![&*layer, setBorderColor: &*color];
        let _: () = msg_send![&*layer, setBackgroundColor: &*fill];
    }
}

fn set_selected(view: &NSView, selected: bool) {
    let clear = NSColor::clearColor();
    if selected {
        let accent = NSColor::controlAccentColor();
        let fill = accent.colorWithAlphaComponent(0.25);
        style_layer(view, 16.0, 3.0, &accent, &fill);
    } else {
        style_layer(view, 16.0, 0.0, &clear, &clear);
    }
    view.setAccessibilitySelected(selected);
}

fn create(mtm: MainThreadMarker) -> Ui {
    let frame = rect(0.0, 0.0, 100.0, 100.0);
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        NSPanel::alloc(mtm),
        frame,
        NSWindowStyleMask::Borderless | NSWindowStyleMask::NonactivatingPanel,
        NSBackingStoreType::Buffered,
        false,
    );
    // SAFETY: the panel lifetime is managed by the retained reference.
    unsafe { panel.setReleasedWhenClosed(false) };
    panel.setLevel(NSPopUpMenuWindowLevel);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setOpaque(false);
    panel.setHasShadow(true);
    panel.setHidesOnDeactivate(false);
    // SAFETY: NSAppearanceNameAqua is an immutable AppKit constant.
    let aqua = NSAppearance::appearanceNamed(unsafe { NSAppearanceNameAqua });
    panel.setAppearance(aqua.as_deref());

    let effect = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), frame);
    effect.setMaterial(NSVisualEffectMaterial::Popover);
    effect.setState(NSVisualEffectState::Active);
    let border = NSColor::colorWithWhite_alpha(1.0, 0.6);
    style_layer(&effect, PANEL_RADIUS, 1.0, &border, &NSColor::clearColor());
    panel.setContentView(Some(&effect));

    Ui {
        panel,
        effect,
        items: Vec::new(),
        tiles: Vec::new(),
        selected: None,
        first: 0,
        thumb_height: THUMB_HEIGHT,
        max: (0.0, 0.0),
        screen: frame,
        scale: 1.0,
    }
}

/// Visible frame and backing scale of the screen under the pointer, else the main screen.
fn screen(mtm: MainThreadMarker) -> Option<(NSRect, f64)> {
    let point = NSEvent::mouseLocation();
    let screen = NSScreen::screens(mtm)
        .to_vec()
        .into_iter()
        .find(|screen| {
            let frame = screen.frame();
            point.x >= frame.origin.x
                && point.x < frame.origin.x + frame.size.width
                && point.y >= frame.origin.y
                && point.y < frame.origin.y + frame.size.height
        })
        .or_else(|| NSScreen::mainScreen(mtm))?;
    Some((screen.visibleFrame(), screen.backingScaleFactor()))
}

fn rebuild(ui: &mut Ui, mtm: MainThreadMarker) {
    for tile in ui.tiles.drain(..) {
        tile.view.removeFromSuperview();
    }
    let sizes: Vec<_> = ui.items.iter().map(|item| item.size).collect();
    let layout = layout(&sizes, ui.max, ui.selected);
    ui.first = layout.first;
    ui.thumb_height = layout.thumb_height;

    let (width, height) = layout.size;
    let x = ui.screen.origin.x + (ui.screen.size.width - width) / 2.0;
    let y = ui.screen.origin.y + (ui.screen.size.height - height) / 2.0;
    ui.panel.setFrame_display(rect(x, y, width, height), false);

    for (offset, frame) in layout.tiles.iter().enumerate() {
        let index = layout.first + offset;
        // AppKit has a bottom-left origin.
        let tile = create_tile(
            mtm,
            &ui.items[index],
            rect(frame.x, height - frame.y - frame.h, frame.w, frame.h),
            layout.thumb_height,
        );
        set_selected(&tile.view, ui.selected == Some(index));
        ui.effect.addSubview(&tile.view);
        ui.tiles.push(tile);
    }
    ui.panel.invalidateShadow();
}

fn image_view(
    mtm: MainThreadMarker,
    frame: NSRect,
    image: Option<&NSImage>,
) -> Retained<NSImageView> {
    let view = NSImageView::initWithFrame(NSImageView::alloc(mtm), frame);
    view.setImageScaling(NSImageScaling::ScaleProportionallyUpOrDown);
    view.setImage(image);
    view
}

/// Centers an image of `size` in the thumbnail area at the bottom of a tile.
fn set_picture(
    view: &NSImageView,
    image: &NSImage,
    size: (f64, f64),
    area: (f64, f64),
    thumbnail: bool,
) {
    view.setFrame(rect(
        TILE_PADDING + (area.0 - size.0) / 2.0,
        TILE_PADDING + (area.1 - size.1) / 2.0,
        size.0,
        size.1,
    ));
    view.setImage(Some(image));
    if thumbnail {
        let clear = NSColor::clearColor();
        style_layer(view, 6.0, 0.0, &clear, &clear);
    }
}

fn create_tile(mtm: MainThreadMarker, item: &Item, frame: NSRect, thumb_height: f64) -> Tile {
    let view = NSView::initWithFrame(NSView::alloc(mtm), frame);
    let area = (frame.size.width - 2.0 * TILE_PADDING, thumb_height);
    let header_y = TILE_PADDING + thumb_height + HEADER_GAP;

    let icon = image_view(
        mtm,
        rect(TILE_PADDING, header_y, ICON, ICON),
        item.icon.as_deref(),
    );
    view.addSubview(&icon);

    let badge = if item.minimized { BADGE + 6.0 } else { 0.0 };
    let title = NSString::from_str(&item.title);
    let label = NSTextField::labelWithString(&title, mtm);
    label.setFrame(rect(
        TILE_PADDING + ICON + 6.0,
        header_y + (ICON - TITLE_HEIGHT) / 2.0,
        (area.0 - ICON - 6.0 - badge).max(0.0),
        TITLE_HEIGHT,
    ));
    label.setFont(Some(&NSFont::systemFontOfSize(17.0)));
    label.setTextColor(Some(&NSColor::labelColor()));
    label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    label.setMaximumNumberOfLines(1);
    view.addSubview(&label);

    if item.minimized {
        let symbol = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str("minus.circle"),
            Some(&NSString::from_str("minimized")),
        );
        let badge = image_view(
            mtm,
            rect(
                frame.size.width - TILE_PADDING - BADGE,
                header_y + (ICON - BADGE) / 2.0,
                BADGE,
                BADGE,
            ),
            symbol.as_deref(),
        );
        view.addSubview(&badge);
    }

    let picture = image_view(mtm, rect(0.0, 0.0, 0.0, 0.0), None);
    if let Some(image) = &item.thumbnail {
        set_picture(&picture, image, fit(item.size, area), area, true);
    } else if let Some(image) = &item.icon {
        let side = LARGE_ICON.min(area.0).min(area.1);
        set_picture(&picture, image, (side, side), area, false);
    }
    view.addSubview(&picture);

    let state = if item.minimized { ", minimized" } else { "" };
    view.setAccessibilityElement(true);
    view.setAccessibilityLabel(Some(&NSString::from_str(&format!("{}{state}", item.title))));

    Tile { view, picture }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX: (f64, f64) = (1300.0, 750.0);
    const WIDE: (f64, f64) = (1600.0, 1000.0);

    /// No overlap, everything inside the panel, panel inside the maximum.
    fn check(layout: &Layout, max: (f64, f64)) {
        assert!(
            layout.size.0 <= max.0 && layout.size.1 <= max.1,
            "{layout:?}"
        );
        for (i, a) in layout.tiles.iter().enumerate() {
            assert!(a.x >= 0.0 && a.y >= 0.0 && a.w > 0.0 && a.h > 0.0);
            assert!(a.x + a.w <= layout.size.0 && a.y + a.h <= layout.size.1);
            for b in &layout.tiles[i + 1..] {
                let apart =
                    a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
                assert!(apart, "{a:?} overlaps {b:?}");
            }
        }
    }

    #[test]
    fn one_window() {
        let result = layout(&[WIDE], MAX, Some(0));
        check(&result, MAX);
        assert_eq!(result.thumb_height, THUMB_HEIGHT);
        assert_eq!(result.tiles.len(), 1);
        assert_eq!(result.tiles[0].x, PANEL_PADDING);
        assert_eq!(result.size.0, result.tiles[0].w + 2.0 * PANEL_PADDING);
    }

    #[test]
    fn wraps_into_two_centered_rows() {
        let result = layout(&[WIDE; 5], MAX, Some(0));
        check(&result, MAX);
        assert_eq!(result.tiles.len(), 5);
        let second: Vec<_> = result
            .tiles
            .iter()
            .filter(|tile| tile.y > result.tiles[0].y)
            .collect();
        assert_eq!(second.len(), 2);
        let last = second[second.len() - 1];
        assert!((second[0].x - (result.size.0 - last.x - last.w)).abs() < 0.001);
    }

    #[test]
    fn many_windows_shrink_then_page() {
        let shrunk = layout(&[WIDE; 14], MAX, Some(0));
        check(&shrunk, MAX);
        assert!(shrunk.thumb_height < THUMB_HEIGHT);
        assert_eq!(shrunk.tiles.len(), 14);

        let paged = layout(&[WIDE; 100], MAX, Some(99));
        check(&paged, MAX);
        assert_eq!(paged.thumb_height, MIN_THUMB_HEIGHT);
        assert!(paged.first > 0 && paged.first + paged.tiles.len() == 100);
        assert_eq!(layout(&[WIDE; 100], MAX, Some(0)).first, 0);
    }

    #[test]
    fn extreme_and_zero_sizes() {
        let sizes = [(10_000.0, 10.0), (10.0, 10_000.0), (0.0, 0.0)];
        let result = layout(&sizes, MAX, None);
        check(&result, MAX);
        let widths: Vec<_> = result.tiles.iter().map(|tile| tile.w).collect();
        assert_eq!(widths[0], MAX_THUMB_WIDTH + 2.0 * TILE_PADDING);
        assert_eq!(widths[1], MIN_THUMB_WIDTH + 2.0 * TILE_PADDING);
        assert!((widths[2] - (THUMB_HEIGHT * 1.6 + 2.0 * TILE_PADDING)).abs() < 0.001);
        check(&layout(&sizes, (200.0, 750.0), None), (200.0, 750.0));
    }

    #[test]
    fn image_fits_inside_area() {
        assert_eq!(fit((200.0, 100.0), (100.0, 100.0)), (100.0, 50.0));
        assert_eq!(fit((100.0, 200.0), (100.0, 100.0)), (50.0, 100.0));
    }
}
