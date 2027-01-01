use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua,
    NSAppearanceNameDarkAqua, NSBackingStoreType, NSColor, NSEvent, NSFont, NSImage,
    NSImageScaling, NSImageView, NSLineBreakMode, NSPanel, NSPopUpMenuWindowLevel,
    NSRunningApplication, NSScreen, NSTextField, NSView, NSVisualEffectMaterial,
    NSVisualEffectState, NSVisualEffectView, NSWindowCollectionBehavior, NSWindowStyleMask,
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
const LIST_PADDING: f64 = 8.0;
const LIST_RADIUS: f64 = 16.0;
const ROW_HEIGHT: f64 = 42.0;
const ROW_PADDING: f64 = 10.0;
const ROW_ICON: f64 = 26.0;
const ROW_ICON_GAP: f64 = 10.0;
const ROW_FONT: f64 = 18.0;
const MIN_LIST_WIDTH: f64 = 320.0;
const MAX_LIST_WIDTH: f64 = 640.0;

/// The look of the switcher.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) enum Style {
    #[default]
    Thumbnails,
    Titles,
}

impl Style {
    /// Stored preference value and menu title.
    pub(crate) fn name(self) -> &'static str {
        match self {
            Style::Thumbnails => "Thumbnails",
            Style::Titles => "Titles",
        }
    }

    /// Unknown and missing values fall back to thumbnails.
    pub(crate) fn from_name(name: Option<&str>) -> Style {
        if name == Some(Style::Titles.name()) {
            Style::Titles
        } else {
            Style::default()
        }
    }
}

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

/// One page of equal rows; `widest` is the longest row content over all windows.
fn title_layout(count: usize, widest: f64, max: (f64, f64), selected: Option<usize>) -> Layout {
    let width = (widest + 2.0 * LIST_PADDING)
        .clamp(MIN_LIST_WIDTH, MAX_LIST_WIDTH)
        .min(max.0);
    let fitting = (((max.1 - 2.0 * LIST_PADDING) / ROW_HEIGHT) as usize).max(1);
    let first = selected.unwrap_or(0) / fitting * fitting;
    let visible = count.saturating_sub(first).min(fitting);
    let tiles = (0..visible)
        .map(|row| Frame {
            x: LIST_PADDING,
            y: LIST_PADDING + row as f64 * ROW_HEIGHT,
            w: width - 2.0 * LIST_PADDING,
            h: ROW_HEIGHT,
        })
        .collect();
    Layout {
        size: (width, visible as f64 * ROW_HEIGHT + 2.0 * LIST_PADDING),
        thumb_height: 0.0,
        first,
        tiles,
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
    style: Style,
    /// Width of the longest title row; only used by the title list.
    widest: f64,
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
pub(crate) fn show(windows: &[Window], selected: Option<usize>, style: Style) -> Vec<Request> {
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
    ui.style = style;
    ui.widest = match style {
        Style::Thumbnails => 0.0,
        Style::Titles => ui
            .items
            .iter()
            .map(|item| {
                let label = title_label(&item.title, style, mtm);
                let badge = if item.minimized { BADGE + 6.0 } else { 0.0 };
                2.0 * ROW_PADDING + ROW_ICON + ROW_ICON_GAP + label.frame().size.width + badge
            })
            .fold(0.0, f64::max)
            .ceil(),
    };
    apply_style(&ui.panel, &ui.effect, style);
    rebuild(&mut ui, mtm);
    ui.panel.orderFrontRegardless();
    let requests = windows
        .iter()
        .filter(|_| style == Style::Thumbnails)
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
        if current_layout(ui).first != ui.first {
            rebuild(ui, MainThreadMarker::new().expect("main thread"));
            return;
        }
        for (index, on) in [(old, false), (selected, true)] {
            if let Some(tile) = index
                .and_then(|index| index.checked_sub(ui.first))
                .and_then(|offset| ui.tiles.get(offset))
            {
                set_selected(&tile.view, on, ui.style);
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

fn set_selected(view: &NSView, selected: bool, style: Style) {
    let clear = NSColor::clearColor();
    let (radius, border) = match style {
        Style::Thumbnails => (16.0, 3.0),
        Style::Titles => (6.0, 2.0),
    };
    if selected {
        let accent = match style {
            Style::Thumbnails => NSColor::controlAccentColor(),
            Style::Titles => NSColor::colorWithSRGBRed_green_blue_alpha(0.45, 0.72, 1.0, 1.0),
        };
        let fill = accent.colorWithAlphaComponent(0.25);
        style_layer(view, radius, border, &accent, &fill);
    } else {
        style_layer(view, radius, 0.0, &clear, &clear);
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

    let effect = NSVisualEffectView::initWithFrame(NSVisualEffectView::alloc(mtm), frame);
    effect.setState(NSVisualEffectState::Active);
    panel.setContentView(Some(&effect));

    Ui {
        panel,
        effect,
        items: Vec::new(),
        tiles: Vec::new(),
        selected: None,
        first: 0,
        thumb_height: THUMB_HEIGHT,
        style: Style::default(),
        widest: 0.0,
        max: (0.0, 0.0),
        screen: frame,
        scale: 1.0,
    }
}

/// The panel is reused, so every open sets the whole look.
fn apply_style(panel: &NSPanel, effect: &NSVisualEffectView, style: Style) {
    // SAFETY: the appearance names are immutable AppKit constants.
    let (appearance, material, radius, border) = unsafe {
        match style {
            Style::Thumbnails => (
                NSAppearanceNameAqua,
                NSVisualEffectMaterial::Popover,
                PANEL_RADIUS,
                0.6,
            ),
            Style::Titles => (
                NSAppearanceNameDarkAqua,
                NSVisualEffectMaterial::Sidebar,
                LIST_RADIUS,
                0.2,
            ),
        }
    };
    panel.setAppearance(NSAppearance::appearanceNamed(appearance).as_deref());
    effect.setMaterial(material);
    let border = NSColor::colorWithWhite_alpha(1.0, border);
    style_layer(effect, radius, 1.0, &border, &NSColor::clearColor());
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

fn current_layout(ui: &Ui) -> Layout {
    match ui.style {
        Style::Thumbnails => {
            let sizes: Vec<_> = ui.items.iter().map(|item| item.size).collect();
            layout(&sizes, ui.max, ui.selected)
        }
        Style::Titles => title_layout(ui.items.len(), ui.widest, ui.max, ui.selected),
    }
}

fn rebuild(ui: &mut Ui, mtm: MainThreadMarker) {
    for tile in ui.tiles.drain(..) {
        tile.view.removeFromSuperview();
    }
    let layout = current_layout(ui);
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
            ui.style,
        );
        set_selected(&tile.view, ui.selected == Some(index), ui.style);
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

/// A single-line title label, sized to its text.
fn title_label(title: &str, style: Style, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let (size, color) = match style {
        Style::Thumbnails => (17.0, NSColor::labelColor()),
        Style::Titles => (ROW_FONT, NSColor::whiteColor()),
    };
    let label = NSTextField::labelWithString(&NSString::from_str(title), mtm);
    label.setFont(Some(&NSFont::systemFontOfSize(size)));
    label.setTextColor(Some(&color));
    label.setLineBreakMode(NSLineBreakMode::ByTruncatingTail);
    label.setMaximumNumberOfLines(1);
    label.sizeToFit();
    label
}

fn create_tile(
    mtm: MainThreadMarker,
    item: &Item,
    frame: NSRect,
    thumb_height: f64,
    style: Style,
) -> Tile {
    let view = NSView::initWithFrame(NSView::alloc(mtm), frame);
    let area = (frame.size.width - 2.0 * TILE_PADDING, thumb_height);
    let (padding, icon_side, icon_gap, header_y) = match style {
        Style::Thumbnails => (
            TILE_PADDING,
            ICON,
            6.0,
            TILE_PADDING + thumb_height + HEADER_GAP,
        ),
        Style::Titles => (
            ROW_PADDING,
            ROW_ICON,
            ROW_ICON_GAP,
            (frame.size.height - ROW_ICON) / 2.0,
        ),
    };

    let icon = image_view(
        mtm,
        rect(padding, header_y, icon_side, icon_side),
        item.icon.as_deref(),
    );
    view.addSubview(&icon);

    let badge = if item.minimized { BADGE + 6.0 } else { 0.0 };
    let label = title_label(&item.title, style, mtm);
    let title_height = match style {
        Style::Thumbnails => TITLE_HEIGHT,
        Style::Titles => label.frame().size.height,
    };
    label.setFrame(rect(
        padding + icon_side + icon_gap,
        header_y + (icon_side - title_height) / 2.0,
        (frame.size.width - 2.0 * padding - icon_side - icon_gap - badge).max(0.0),
        title_height,
    ));
    view.addSubview(&label);

    if item.minimized {
        let symbol = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str("minus.circle"),
            Some(&NSString::from_str("minimized")),
        );
        let badge = image_view(
            mtm,
            rect(
                frame.size.width - padding - BADGE,
                header_y + (icon_side - BADGE) / 2.0,
                BADGE,
                BADGE,
            ),
            symbol.as_deref(),
        );
        view.addSubview(&badge);
    }

    let picture = image_view(mtm, rect(0.0, 0.0, 0.0, 0.0), None);
    if style == Style::Titles {
        // No picture: the row is only icon and title.
    } else if let Some(image) = &item.thumbnail {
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
    fn title_rows() {
        let one = title_layout(1, 400.0, MAX, Some(0));
        check(&one, MAX);
        assert_eq!(one.tiles.len(), 1);
        assert_eq!(one.size, (416.0, ROW_HEIGHT + 2.0 * LIST_PADDING));

        assert_eq!(title_layout(3, 10.0, MAX, None).size.0, MIN_LIST_WIDTH);
        assert_eq!(title_layout(3, 5000.0, MAX, None).size.0, MAX_LIST_WIDTH);
        assert_eq!(title_layout(3, 5000.0, (200.0, 750.0), None).size.0, 200.0);

        // 17 rows fit in 750 points.
        let paged = title_layout(40, 400.0, MAX, Some(39));
        check(&paged, MAX);
        assert_eq!((paged.first, paged.tiles.len()), (34, 6));
        let first = title_layout(40, 400.0, MAX, Some(16));
        assert_eq!((first.first, first.tiles.len()), (0, 17));
        assert_eq!(title_layout(40, 400.0, MAX, Some(17)).first, 17);
    }

    #[test]
    fn unknown_style_is_thumbnails() {
        assert_eq!(Style::from_name(Some("Titles")), Style::Titles);
        assert_eq!(Style::from_name(Some("Thumbnails")), Style::Thumbnails);
        assert_eq!(Style::from_name(Some("grid")), Style::Thumbnails);
        assert_eq!(Style::from_name(None), Style::Thumbnails);
    }

    #[test]
    fn image_fits_inside_area() {
        assert_eq!(fit((200.0, 100.0), (100.0, 100.0)), (100.0, 50.0));
        assert_eq!(fit((100.0, 200.0), (100.0, 100.0)), (50.0, 100.0));
    }
}
