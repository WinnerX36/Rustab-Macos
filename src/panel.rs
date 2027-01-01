use std::cell::Cell;

use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{AllocAnyThread, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSAccessibility, NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua,
    NSAppearanceNameDarkAqua, NSBackingStoreType, NSColor, NSEvent, NSFont, NSImage,
    NSImageScaling, NSImageView, NSLineBreakMode, NSPanel, NSPopUpMenuWindowLevel,
    NSRunningApplication, NSScreen, NSTextAlignment, NSTextField, NSTrackingArea,
    NSTrackingAreaOptions, NSView, NSVisualEffectMaterial, NSVisualEffectState, NSVisualEffectView,
    NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_core_graphics::CGImage;
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString};

use crate::settings::Options;
use crate::windows::Window;

const GAP: f64 = 12.0;
const HEADER_GAP: f64 = 8.0;

define_class!(
    // SAFETY: NSVisualEffectView may be subclassed and Effect has no Drop.
    #[unsafe(super(NSVisualEffectView))]
    #[thread_kind = MainThreadOnly]
    struct Effect;

    impl Effect {
        // Tiles and labels never take the mouse.
        #[unsafe(method(hitTest:))]
        fn hit_test(&self, _point: NSPoint) -> *const Effect {
            self
        }

        #[unsafe(method(acceptsFirstMouse:))]
        fn accepts_first_mouse(&self, _event: Option<&NSEvent>) -> bool {
            true
        }

        #[unsafe(method(mouseMoved:))]
        fn mouse_moved(&self, event: &NSEvent) {
            crate::mouse_moved(event.locationInWindow());
        }

        #[unsafe(method(mouseExited:))]
        fn mouse_exited(&self, _event: &NSEvent) {
            hover(None);
        }

        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, event: &NSEvent) {
            crate::mouse_down(event.locationInWindow(), event.clickCount());
        }

        #[unsafe(method(mouseUp:))]
        fn mouse_up(&self, event: &NSEvent) {
            crate::mouse_up(event.locationInWindow());
        }
    }
);

/// A setting with fixed choices: stored value and the text shown for it.
macro_rules! choice {
    ($name:ident, $default:ident, $($variant:ident = $key:literal, $label:literal;)+) => {
        #[derive(Clone, Copy, Debug, PartialEq)]
        pub(crate) enum $name {
            $($variant),+
        }

        impl $name {
            pub(crate) const ALL: &[$name] = &[$($name::$variant),+];

            /// Stored preference value.
            pub(crate) fn name(self) -> &'static str {
                match self {
                    $($name::$variant => $key),+
                }
            }

            pub(crate) fn label(self) -> &'static str {
                match self {
                    $($name::$variant => $label),+
                }
            }

            /// Unknown and missing values fall back to the default.
            pub(crate) fn from_name(name: Option<&str>) -> $name {
                $name::ALL
                    .iter()
                    .copied()
                    .find(|value| name == Some(value.name()))
                    .unwrap_or($name::$default)
            }
        }
    };
}

pub(crate) use choice;

choice!(Style, Thumbnails,
    Thumbnails = "Thumbnails", "Thumbnails";
    AppIcons = "App Icons", "App Icons";
    Titles = "Titles", "Titles";
);
choice!(Size, Medium,
    Small = "small", "เล็ก";
    Medium = "medium", "กลาง";
    Large = "large", "ใหญ่";
);
choice!(Theme, ByStyle,
    ByStyle = "style", "ตามแบบ";
    System = "system", "ตามระบบ";
    Light = "light", "สว่าง";
    Dark = "dark", "มืด";
);
choice!(TitleText, Window,
    Window = "window", "ชื่อหน้าต่าง";
    App = "app", "ชื่อแอป";
    Both = "both", "ชื่อแอป - ชื่อหน้าต่าง";
);
choice!(Truncation, End,
    End = "end", "ท้าย";
    Middle = "middle", "กลาง";
    Start = "start", "ต้น";
);

impl Theme {
    /// None follows the system.
    fn dark(self, style: Style) -> Option<bool> {
        match (self, style) {
            (Theme::Light, _) | (Theme::ByStyle, Style::Thumbnails) => Some(false),
            (Theme::Dark, _) | (Theme::ByStyle, Style::Titles) => Some(true),
            (Theme::System, _) | (Theme::ByStyle, Style::AppIcons) => None,
        }
    }
}

/// The text shown for a window; an empty title falls back to the app name.
fn title_text(app: &str, title: &str, mode: TitleText) -> String {
    match mode {
        TitleText::App => app.into(),
        _ if title.is_empty() => app.into(),
        TitleText::Window => title.into(),
        TitleText::Both => format!("{app} - {title}"),
    }
}

/// Every number that depends on style and size, in points.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Metrics {
    /// Panel edge to tiles, and panel corner radius.
    padding: f64,
    panel_radius: f64,
    /// Selection corner radius and border.
    radius: f64,
    border: f64,
    tile_padding: f64,
    /// Small app icon beside the title, and the space after it.
    icon: f64,
    icon_gap: f64,
    /// Tile height above the picture.
    header: f64,
    /// Thumbnail height or app icon side, and how far it may shrink.
    image: f64,
    min_image: f64,
    /// Picture width limits; for the title list, panel width limits.
    min_width: f64,
    max_width: f64,
    /// Title list row.
    row: f64,
    /// Strip under the grid for the selected name, and the narrowest panel that holds it.
    footer: f64,
    min_panel: f64,
    /// App icon on a tile without a thumbnail.
    fallback_icon: f64,
    font: f64,
    text_height: f64,
    badge: f64,
}

impl Metrics {
    fn new(style: Style, size: Size) -> Metrics {
        let scale = match size {
            Size::Small => 0.8,
            Size::Medium => 1.0,
            Size::Large => 1.25,
        };
        let s = |points: f64| (points * scale).round();
        let base = Metrics {
            padding: 28.0,
            panel_radius: 36.0,
            radius: 16.0,
            border: 3.0,
            tile_padding: 12.0,
            icon: s(28.0),
            icon_gap: 6.0,
            header: s(28.0) + HEADER_GAP,
            image: s(178.0),
            min_image: 60.0,
            min_width: s(120.0),
            max_width: s(320.0),
            row: 0.0,
            footer: 0.0,
            min_panel: 0.0,
            fallback_icon: s(96.0),
            font: s(17.0),
            text_height: s(22.0),
            badge: s(18.0),
        };
        match style {
            Style::Thumbnails => base,
            Style::AppIcons => Metrics {
                padding: 20.0,
                panel_radius: 28.0,
                tile_padding: 10.0,
                header: 0.0,
                image: s(96.0),
                min_image: 48.0,
                min_width: 48.0,
                max_width: s(96.0),
                footer: s(22.0) + HEADER_GAP,
                min_panel: s(360.0),
                font: s(15.0),
                ..base
            },
            Style::Titles => Metrics {
                padding: 8.0,
                panel_radius: 16.0,
                radius: 6.0,
                border: 2.0,
                tile_padding: 10.0,
                icon: s(26.0),
                icon_gap: 10.0,
                min_width: s(320.0),
                max_width: s(640.0),
                row: s(42.0),
                font: s(18.0),
                ..base
            },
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
    /// Every row, on this page or not, as tile centers from the middle of the panel.
    rows: Vec<Vec<f64>>,
}

/// The entry one row down or up, wrapping, whose center is nearest.
fn vertical_target(rows: &[Vec<f64>], selected: usize, down: bool) -> usize {
    let mut first = 0;
    let found = rows.iter().enumerate().find_map(|(row, centers)| {
        let column = selected.checked_sub(first)?;
        first += centers.len();
        centers.get(column).map(|&x| (row, x))
    });
    let Some((row, x)) = found else {
        return selected;
    };
    let target = (row + if down { 1 } else { rows.len() - 1 }) % rows.len();
    let before: usize = rows[..target].iter().map(Vec::len).sum();
    let nearest = rows[target]
        .iter()
        .enumerate()
        .min_by(|a, b| (a.1 - x).abs().total_cmp(&(b.1 - x).abs()));
    before + nearest.map_or(0, |(column, _)| column)
}

fn aspect((w, h): (f64, f64)) -> f64 {
    if w > 0.0 && h > 0.0 && (w / h).is_finite() {
        w / h
    } else {
        1.6
    }
}

fn thumb_width(window: (f64, f64), height: f64, m: &Metrics) -> f64 {
    (height * aspect(window)).clamp(m.min_width, m.max_width)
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

/// Grid of tiles, for Thumbnails and App Icons.
fn layout(sizes: &[(f64, f64)], max: (f64, f64), selected: Option<usize>, m: &Metrics) -> Layout {
    let inner_width = max.0 - 2.0 * m.padding;
    let inner_height = max.1 - 2.0 * m.padding - m.footer;
    let mut thumb_height = m.image;
    loop {
        let tile_height = m.tile_padding * 2.0 + m.header + thumb_height;
        // Each row: (first window index, tile widths, total width).
        let mut rows: Vec<(usize, Vec<f64>, f64)> = Vec::new();
        for (index, &size) in sizes.iter().enumerate() {
            let thumb = thumb_width(size, thumb_height, m);
            let width = (thumb + 2.0 * m.tile_padding).min(inner_width);
            match rows.last_mut() {
                Some((_, widths, total)) if *total + GAP + width <= inner_width => {
                    widths.push(width);
                    *total += GAP + width;
                }
                _ => rows.push((index, vec![width], width)),
            }
        }
        let fitting = (((inner_height + GAP) / (tile_height + GAP)) as usize).max(1);
        if rows.len() > fitting && thumb_height > m.min_image {
            thumb_height = (thumb_height - 10.0).max(m.min_image);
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
            (widest + 2.0 * m.padding).max(m.min_panel.min(max.0)),
            count * tile_height + (count - 1.0).max(0.0) * GAP + 2.0 * m.padding + m.footer,
        );
        let mut tiles = Vec::new();
        for (row, (_, widths, total)) in visible.iter().enumerate() {
            let mut x = (size.0 - total) / 2.0;
            let y = m.padding + row as f64 * (tile_height + GAP);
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
        let centers = |(_, widths, total): &(usize, Vec<f64>, f64)| {
            let mut x = -total / 2.0;
            let center = |&w: &f64| {
                x += w + GAP;
                x - GAP - w / 2.0
            };
            widths.iter().map(center).collect()
        };
        return Layout {
            rows: rows.iter().map(centers).collect(),
            size,
            thumb_height,
            first: visible.first().map_or(0, |row| row.0),
            tiles,
        };
    }
}

/// One page of equal rows; `widest` is the longest row content over all windows.
fn title_layout(
    count: usize,
    widest: f64,
    max: (f64, f64),
    selected: Option<usize>,
    m: &Metrics,
) -> Layout {
    let width = (widest + 2.0 * m.padding)
        .clamp(m.min_width, m.max_width)
        .min(max.0);
    let fitting = (((max.1 - 2.0 * m.padding) / m.row) as usize).max(1);
    let first = selected.unwrap_or(0) / fitting * fitting;
    let visible = count.saturating_sub(first).min(fitting);
    let tiles = (0..visible)
        .map(|row| Frame {
            x: m.padding,
            y: m.padding + row as f64 * m.row,
            w: width - 2.0 * m.padding,
            h: m.row,
        })
        .collect();
    Layout {
        size: (width, visible as f64 * m.row + 2.0 * m.padding),
        thumb_height: 0.0,
        first,
        tiles,
        rows: vec![vec![0.0]; count],
    }
}

/// The buttons on a hovered tile, in the order drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Button {
    Quit,
    Close,
    Minimize,
    FullScreen,
}

impl Button {
    const ALL: [Button; 4] = [
        Button::Quit,
        Button::Close,
        Button::Minimize,
        Button::FullScreen,
    ];

    /// SF Symbol and accessibility description.
    fn symbol(self) -> (&'static str, &'static str) {
        match self {
            Button::Quit => ("power", "quit app"),
            Button::Close => ("xmark", "close window"),
            Button::Minimize => ("minus", "minimize"),
            Button::FullScreen => ("arrow.up.left.and.arrow.down.right", "full screen"),
        }
    }
}

/// Button frames inside a tile of `size`, with a bottom-left origin; they shrink in a narrow tile.
fn button_frames(style: Style, m: &Metrics, (w, h): (f64, f64)) -> [NSRect; 4] {
    const INSET: f64 = 4.0;
    const GAP: f64 = 3.0;
    let side = (m.badge + 4.0)
        .min((w - 2.0 * INSET - 3.0 * GAP) / 4.0)
        .min(h - 2.0 * INSET)
        .max(0.0);
    let (x, y) = if style == Style::Titles {
        let row = 4.0 * side + 3.0 * GAP;
        ((w - m.tile_padding - row).max(INSET), (h - side) / 2.0)
    } else if style == Style::Thumbnails {
        // On the title line, so the icon and letters are covered whole, not sliced.
        let y = h - m.tile_padding - (m.icon + side) / 2.0;
        (INSET, y.clamp(0.0, (h - side).max(0.0)))
    } else {
        (INSET, h - INSET - side)
    };
    std::array::from_fn(|at| rect(x + at as f64 * (side + GAP), y, side, side))
}

fn contains(frame: NSRect, point: NSPoint) -> bool {
    point.x >= frame.origin.x
        && point.x < frame.origin.x + frame.size.width
        && point.y >= frame.origin.y
        && point.y < frame.origin.y + frame.size.height
}

struct Item {
    id: u32,
    title: String,
    /// Spoken after the title.
    state: &'static str,
    /// Draw the minimized badge.
    badge: bool,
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
    effect: Retained<Effect>,
    items: Vec<Item>,
    tiles: Vec<Tile>,
    /// The hovered tile (offset in `tiles`) and the view holding its buttons.
    buttons: Option<(usize, Retained<NSView>)>,
    selected: Option<usize>,
    first: usize,
    thumb_height: f64,
    style: Style,
    metrics: Metrics,
    truncation: Truncation,
    dark: bool,
    /// Selected window's name under the App Icons grid.
    name: Option<Retained<NSTextField>>,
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

/// A thumbnail to capture: window ID and pixel size.
pub(crate) type Request = (u32, usize, usize);

fn item(window: &Window, options: Options) -> Item {
    Item {
        id: window.id,
        title: title_text(&window.app_name, &window.title, options.title_text),
        state: if window.id == 0 {
            ", no window"
        } else if window.minimized {
            ", minimized"
        } else if window.hidden {
            ", hidden"
        } else {
            ""
        },
        badge: window.minimized && options.status_icons,
        size: window.size,
        icon: NSRunningApplication::runningApplicationWithProcessIdentifier(window.pid)
            .and_then(|app| app.icon()),
        thumbnail: None,
    }
}

/// Redraws the open panel after its entries changed, keeping the thumbnails and the screen.
pub(crate) fn update_list(windows: &[Window], selected: Option<usize>, options: Options) {
    let mtm = MainThreadMarker::new().expect("main thread");
    with_ui(|ui| {
        let mut old = std::mem::take(&mut ui.items);
        ui.items = windows
            .iter()
            .map(|window| {
                let mut item = item(window, options);
                item.thumbnail = old
                    .iter_mut()
                    .find(|old| old.id == item.id)
                    .and_then(|old| old.thumbnail.take());
                item
            })
            .collect();
        ui.selected = selected;
        if ui.style == Style::Titles {
            ui.widest = title_widest(ui, mtm);
        }
        rebuild(ui, mtm);
    });
}

/// The entry drawn at a point in panel coordinates.
pub(crate) fn tile_at(point: NSPoint) -> Option<usize> {
    let mut found = None;
    with_ui(|ui| found = offset_at(ui, point).map(|at| ui.first + at));
    found
}

fn offset_at(ui: &Ui, point: NSPoint) -> Option<usize> {
    ui.tiles
        .iter()
        .position(|tile| contains(tile.view.frame(), point))
}

/// The visible button at a point in panel coordinates.
pub(crate) fn button_at(point: NSPoint) -> Option<Button> {
    let mut found = None;
    with_ui(|ui| {
        let Some((offset, _)) = ui.buttons else {
            return;
        };
        let tile = ui.tiles[offset].view.frame();
        let local = NSPoint::new(point.x - tile.origin.x, point.y - tile.origin.y);
        let frames = button_frames(ui.style, &ui.metrics, (tile.size.width, tile.size.height));
        found = (Button::ALL.into_iter().zip(frames))
            .find(|&(_, frame)| contains(frame, local))
            .map(|(button, _)| button);
    });
    found
}

/// Puts the buttons on the tile under the pointer and takes them off any other.
pub(crate) fn hover(point: Option<NSPoint>) {
    with_ui(|ui| show_buttons(ui, point));
}

fn show_buttons(ui: &mut Ui, point: Option<NSPoint>) {
    let offset = point.and_then(|point| offset_at(ui, point));
    if offset == ui.buttons.as_ref().map(|buttons| buttons.0) {
        return;
    }
    if let Some((_, view)) = ui.buttons.take() {
        view.removeFromSuperview();
    }
    let Some(offset) = offset else {
        return;
    };
    let mtm = MainThreadMarker::new().expect("main thread");
    let tile = &ui.tiles[offset].view;
    let size = tile.frame().size;
    let holder = NSView::initWithFrame(NSView::alloc(mtm), rect(0.0, 0.0, size.width, size.height));
    let frames = button_frames(ui.style, &ui.metrics, (size.width, size.height));
    for (button, frame) in Button::ALL.into_iter().zip(frames) {
        let side = frame.size.width;
        let circle = NSView::initWithFrame(NSView::alloc(mtm), frame);
        // Solid, so it reads on any thumbnail; red sets quit apart from close.
        let fill = if button == Button::Quit {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.8, 0.12, 0.1, 1.0)
        } else {
            NSColor::colorWithWhite_alpha(0.2, 1.0)
        };
        style_layer(&circle, side / 2.0, 1.0, &NSColor::whiteColor(), &fill);
        let (name, description) = button.symbol();
        let symbol = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(name),
            Some(&NSString::from_str(description)),
        );
        let inset = side * 0.25;
        let glyph = rect(inset, inset, side - 2.0 * inset, side - 2.0 * inset);
        let glyph = image_view(mtm, glyph, symbol.as_deref());
        glyph.setContentTintColor(Some(&NSColor::whiteColor()));
        circle.addSubview(&glyph);
        holder.addSubview(&circle);
    }
    tile.addSubview(&holder);
    ui.buttons = Some((offset, holder));
}

pub(crate) fn vertical(selected: usize, down: bool) -> usize {
    let mut target = selected;
    with_ui(|ui| target = vertical_target(&current_layout(ui).rows, selected, down));
    target
}

pub(crate) fn is_panel(window: &NSWindow) -> bool {
    let mut own = false;
    with_ui(|ui| own = std::ptr::addr_eq(&*ui.panel, window));
    own
}

/// Shows the panel with icons and returns the thumbnails it wants; None without a screen.
pub(crate) fn show(
    windows: &[Window],
    selected: Option<usize>,
    options: Options,
) -> Option<Vec<Request>> {
    let mtm = MainThreadMarker::new().expect("main thread");
    let mut ui = UI.take().unwrap_or_else(|| Box::new(create(mtm)));
    let Some((screen, scale)) = screen(mtm) else {
        UI.set(Some(ui));
        return None;
    };
    ui.screen = screen;
    ui.max = (screen.size.width * 0.9, screen.size.height * 0.85);
    ui.selected = selected;
    ui.scale = scale;
    ui.items = windows.iter().map(|window| item(window, options)).collect();
    let style = options.style;
    ui.style = style;
    ui.metrics = Metrics::new(style, options.size);
    ui.truncation = options.truncation;
    ui.dark = apply_theme(
        &ui.panel,
        &ui.effect,
        &ui.metrics,
        options.theme.dark(style),
    );
    ui.widest = if style == Style::Titles {
        title_widest(&ui, mtm)
    } else {
        0.0
    };
    rebuild(&mut ui, mtm);
    ui.panel.orderFrontRegardless();
    let requests = windows
        .iter()
        .filter(|_| style == Style::Thumbnails)
        .filter(|window| !window.minimized && window.id != 0)
        .map(|window| {
            let thumb = thumb_width(window.size, ui.thumb_height, &ui.metrics);
            let (w, h) = fit(window.size, (thumb, ui.thumb_height));
            let pixels = |points: f64| (points * scale).round().max(1.0) as usize;
            (window.id, pixels(w), pixels(h))
        })
        .collect();
    UI.set(Some(ui));
    Some(requests)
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
                set_selected(&tile.view, on, &ui.metrics, ui.dark);
            }
        }
        show_name(ui);
    });
}

pub(crate) fn set_thumbnail(id: u32, image: &CGImage) {
    with_ui(|ui| {
        let found = ui.items.iter().position(|item| item.id == id);
        let Some((index, item)) = found.map(|index| (index, &mut ui.items[index])) else {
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
            let padding = ui.metrics.tile_padding;
            let area = (area.width - 2.0 * padding, ui.thumb_height);
            let size = fit(item.size, area);
            set_picture(&tile.picture, &image, size, area, padding, true);
        }
    });
}

/// Hides the panel and releases all tiles and images.
pub(crate) fn hide() {
    with_ui(|ui| {
        ui.panel.orderOut(None);
        ui.buttons = None;
        for tile in ui.tiles.drain(..) {
            tile.view.removeFromSuperview();
        }
        if let Some(name) = ui.name.take() {
            name.removeFromSuperview();
        }
        ui.items.clear();
    });
}

pub(crate) fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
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

fn set_selected(view: &NSView, selected: bool, m: &Metrics, dark: bool) {
    let clear = NSColor::clearColor();
    if selected {
        let accent = if dark {
            NSColor::colorWithSRGBRed_green_blue_alpha(0.45, 0.72, 1.0, 1.0)
        } else {
            NSColor::controlAccentColor()
        };
        let fill = accent.colorWithAlphaComponent(0.25);
        style_layer(view, m.radius, m.border, &accent, &fill);
    } else {
        style_layer(view, m.radius, 0.0, &clear, &clear);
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

    let effect = Effect::alloc(mtm).set_ivars(());
    // SAFETY: NSVisualEffectView's designated initializer.
    let effect: Retained<Effect> = unsafe { msg_send![super(effect), initWithFrame: frame] };
    let options = NSTrackingAreaOptions::MouseMoved
        | NSTrackingAreaOptions::MouseEnteredAndExited
        | NSTrackingAreaOptions::ActiveAlways
        | NSTrackingAreaOptions::InVisibleRect;
    // SAFETY: the owner handles mouseMoved: and mouseExited: and owns the area.
    let area = unsafe {
        NSTrackingArea::initWithRect_options_owner_userInfo(
            NSTrackingArea::alloc(),
            frame,
            options,
            Some(&effect),
            None,
        )
    };
    effect.addTrackingArea(&area);
    effect.setState(NSVisualEffectState::Active);
    panel.setContentView(Some(&effect));

    Ui {
        panel,
        effect,
        items: Vec::new(),
        tiles: Vec::new(),
        buttons: None,
        selected: None,
        first: 0,
        thumb_height: 0.0,
        style: Style::Thumbnails,
        metrics: Metrics::new(Style::Thumbnails, Size::Medium),
        truncation: Truncation::End,
        dark: false,
        name: None,
        widest: 0.0,
        max: (0.0, 0.0),
        screen: frame,
        scale: 1.0,
    }
}

/// The panel is reused, so every open sets the whole look. Returns whether it came out dark.
fn apply_theme(
    panel: &NSPanel,
    effect: &NSVisualEffectView,
    m: &Metrics,
    dark: Option<bool>,
) -> bool {
    // SAFETY: the appearance names are immutable AppKit constants.
    let (aqua, dark_aqua) = unsafe { (NSAppearanceNameAqua, NSAppearanceNameDarkAqua) };
    let appearance =
        dark.and_then(|dark| NSAppearance::appearanceNamed(if dark { dark_aqua } else { aqua }));
    panel.setAppearance(appearance.as_deref());
    let dark = dark.unwrap_or_else(|| {
        panel
            .effectiveAppearance()
            .bestMatchFromAppearancesWithNames(&NSArray::from_slice(&[aqua, dark_aqua]))
            .is_some_and(|name| &*name == dark_aqua)
    });
    let (material, border) = if dark {
        (NSVisualEffectMaterial::Sidebar, 0.2)
    } else {
        (NSVisualEffectMaterial::Popover, 0.6)
    };
    effect.setMaterial(material);
    let border = NSColor::colorWithWhite_alpha(1.0, border);
    style_layer(effect, m.panel_radius, 1.0, &border, &NSColor::clearColor());
    dark
}

/// The screen the switcher opens on: the one under the pointer, else the main screen.
pub(crate) fn target_screen(mtm: MainThreadMarker) -> Option<Retained<NSScreen>> {
    let point = NSEvent::mouseLocation();
    NSScreen::screens(mtm)
        .to_vec()
        .into_iter()
        .find(|screen| {
            let frame = screen.frame();
            point.x >= frame.origin.x
                && point.x < frame.origin.x + frame.size.width
                && point.y >= frame.origin.y
                && point.y < frame.origin.y + frame.size.height
        })
        .or_else(|| NSScreen::mainScreen(mtm))
}

/// Visible frame and backing scale of that screen.
fn screen(mtm: MainThreadMarker) -> Option<(NSRect, f64)> {
    target_screen(mtm).map(|screen| (screen.visibleFrame(), screen.backingScaleFactor()))
}

fn current_layout(ui: &Ui) -> Layout {
    let m = &ui.metrics;
    let sizes: Vec<_> = match ui.style {
        Style::Thumbnails => ui.items.iter().map(|item| item.size).collect(),
        // Square icons.
        Style::AppIcons => vec![(1.0, 1.0); ui.items.len()],
        Style::Titles => {
            return title_layout(ui.items.len(), ui.widest, ui.max, ui.selected, m);
        }
    };
    layout(&sizes, ui.max, ui.selected, m)
}

fn rebuild(ui: &mut Ui, mtm: MainThreadMarker) {
    // The old buttons leave with their tile.
    let hovering = ui.buttons.take().is_some();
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
        let frame = rect(frame.x, height - frame.y - frame.h, frame.w, frame.h);
        let tile = create_tile(mtm, ui, &ui.items[index], frame);
        let selected = ui.selected == Some(index);
        set_selected(&tile.view, selected, &ui.metrics, ui.dark);
        ui.effect.addSubview(&tile.view);
        ui.tiles.push(tile);
    }
    if let Some(name) = ui.name.take() {
        name.removeFromSuperview();
    }
    if ui.style == Style::AppIcons {
        let m = ui.metrics;
        let name = title_label("", ui, mtm);
        name.setAlignment(NSTextAlignment::Center);
        name.setFrame(rect(
            m.padding,
            (m.padding + m.footer - m.text_height) / 2.0,
            width - 2.0 * m.padding,
            m.text_height,
        ));
        ui.effect.addSubview(&name);
        ui.name = Some(name);
        show_name(ui);
    }
    ui.panel.invalidateShadow();
    if hovering {
        let point = ui.panel.convertPointFromScreen(NSEvent::mouseLocation());
        show_buttons(ui, Some(point));
    }
}

fn show_name(ui: &Ui) {
    if let Some(name) = &ui.name {
        let title = ui
            .selected
            .and_then(|selected| ui.items.get(selected))
            .map_or("", |item| &item.title);
        name.setStringValue(&NSString::from_str(title));
    }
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
    padding: f64,
    thumbnail: bool,
) {
    view.setFrame(rect(
        padding + (area.0 - size.0) / 2.0,
        padding + (area.1 - size.1) / 2.0,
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
fn title_label(title: &str, ui: &Ui, mtm: MainThreadMarker) -> Retained<NSTextField> {
    let color = if ui.dark {
        NSColor::whiteColor()
    } else {
        NSColor::labelColor()
    };
    let label = NSTextField::labelWithString(&NSString::from_str(title), mtm);
    label.setFont(Some(&NSFont::systemFontOfSize(ui.metrics.font)));
    label.setTextColor(Some(&color));
    label.setLineBreakMode(match ui.truncation {
        Truncation::End => NSLineBreakMode::ByTruncatingTail,
        Truncation::Middle => NSLineBreakMode::ByTruncatingMiddle,
        Truncation::Start => NSLineBreakMode::ByTruncatingHead,
    });
    label.setMaximumNumberOfLines(1);
    label.sizeToFit();
    label
}

/// Room the minimized badge takes at the end of a header or row.
fn badge_width(item: &Item, m: &Metrics) -> f64 {
    if item.badge { m.badge + 6.0 } else { 0.0 }
}

/// Width of the longest title row, measured with one label.
fn title_widest(ui: &Ui, mtm: MainThreadMarker) -> f64 {
    let m = &ui.metrics;
    let label = title_label("", ui, mtm);
    ui.items
        .iter()
        .map(|item| {
            label.setStringValue(&NSString::from_str(&item.title));
            label.sizeToFit();
            let text = label.frame().size.width;
            2.0 * m.tile_padding + m.icon + m.icon_gap + text + badge_width(item, m)
        })
        .fold(0.0, f64::max)
        .ceil()
}

fn create_tile(mtm: MainThreadMarker, ui: &Ui, item: &Item, frame: NSRect) -> Tile {
    let (m, style, thumb_height) = (&ui.metrics, ui.style, ui.thumb_height);
    let view = NSView::initWithFrame(NSView::alloc(mtm), frame);
    let area = (frame.size.width - 2.0 * m.tile_padding, thumb_height);
    let padding = m.tile_padding;
    // Bottom of the small icon's line.
    let header_y = if style == Style::Titles {
        (frame.size.height - m.icon) / 2.0
    } else {
        padding + thumb_height + HEADER_GAP
    };

    // App Icons tiles are only the large picture.
    if style != Style::AppIcons {
        let icon = image_view(
            mtm,
            rect(padding, header_y, m.icon, m.icon),
            item.icon.as_deref(),
        );
        view.addSubview(&icon);

        let label = title_label(&item.title, ui, mtm);
        let title_height = if style == Style::Titles {
            label.frame().size.height
        } else {
            m.text_height
        };
        let used = 2.0 * padding + m.icon + m.icon_gap + badge_width(item, m);
        label.setFrame(rect(
            padding + m.icon + m.icon_gap,
            header_y + (m.icon - title_height) / 2.0,
            (frame.size.width - used).max(0.0),
            title_height,
        ));
        view.addSubview(&label);
    }

    let picture = image_view(mtm, rect(0.0, 0.0, 0.0, 0.0), None);
    if style == Style::Titles {
        // No picture: the row is only icon and title.
    } else if let Some(image) = &item.thumbnail {
        set_picture(&picture, image, fit(item.size, area), area, padding, true);
    } else if let Some(image) = &item.icon {
        let side = if style == Style::AppIcons {
            thumb_height
        } else {
            m.fallback_icon
        };
        let side = side.min(area.0).min(area.1);
        set_picture(&picture, image, (side, side), area, padding, false);
    }
    view.addSubview(&picture);

    // Added last, so it stays above an App Icons picture.
    if item.badge {
        let (name, x, y) = if style == Style::AppIcons {
            ("minus.circle.fill", frame.size.width - m.badge - 4.0, 4.0)
        } else {
            let y = header_y + (m.icon - m.badge) / 2.0;
            ("minus.circle", frame.size.width - padding - m.badge, y)
        };
        let symbol = NSImage::imageWithSystemSymbolName_accessibilityDescription(
            &NSString::from_str(name),
            Some(&NSString::from_str("minimized")),
        );
        let badge = image_view(mtm, rect(x, y, m.badge, m.badge), symbol.as_deref());
        view.addSubview(&badge);
    }

    view.setAccessibilityElement(true);
    view.setAccessibilityLabel(Some(&NSString::from_str(&format!(
        "{}{}",
        item.title, item.state
    ))));

    Tile { view, picture }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX: (f64, f64) = (1300.0, 750.0);
    const WIDE: (f64, f64) = (1600.0, 1000.0);

    fn thumbs() -> Metrics {
        Metrics::new(Style::Thumbnails, Size::Medium)
    }

    fn titles() -> Metrics {
        Metrics::new(Style::Titles, Size::Medium)
    }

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
        let result = layout(&[WIDE], MAX, Some(0), &thumbs());
        check(&result, MAX);
        assert_eq!(result.thumb_height, 178.0);
        assert_eq!(result.tiles.len(), 1);
        assert_eq!(result.tiles[0].x, 28.0);
        assert_eq!(result.size.0, result.tiles[0].w + 2.0 * 28.0);
    }

    #[test]
    fn wraps_into_two_centered_rows() {
        let result = layout(&[WIDE; 5], MAX, Some(0), &thumbs());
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
        let shrunk = layout(&[WIDE; 14], MAX, Some(0), &thumbs());
        check(&shrunk, MAX);
        assert!(shrunk.thumb_height < 178.0);
        assert_eq!(shrunk.tiles.len(), 14);

        let paged = layout(&[WIDE; 100], MAX, Some(99), &thumbs());
        check(&paged, MAX);
        assert_eq!(paged.thumb_height, 60.0);
        assert!(paged.first > 0 && paged.first + paged.tiles.len() == 100);
        assert_eq!(layout(&[WIDE; 100], MAX, Some(0), &thumbs()).first, 0);
    }

    #[test]
    fn extreme_and_zero_sizes() {
        let sizes = [(10_000.0, 10.0), (10.0, 10_000.0), (0.0, 0.0)];
        let result = layout(&sizes, MAX, None, &thumbs());
        check(&result, MAX);
        let widths: Vec<_> = result.tiles.iter().map(|tile| tile.w).collect();
        assert_eq!(widths[0], 320.0 + 2.0 * 12.0);
        assert_eq!(widths[1], 120.0 + 2.0 * 12.0);
        assert!((widths[2] - (178.0 * 1.6 + 2.0 * 12.0)).abs() < 0.001);
        check(
            &layout(&sizes, (200.0, 750.0), None, &thumbs()),
            (200.0, 750.0),
        );
    }

    #[test]
    fn title_rows() {
        let one = title_layout(1, 400.0, MAX, Some(0), &titles());
        check(&one, MAX);
        assert_eq!(one.tiles.len(), 1);
        assert_eq!(one.size, (416.0, 42.0 + 2.0 * 8.0));

        assert_eq!(title_layout(3, 10.0, MAX, None, &titles()).size.0, 320.0);
        assert_eq!(title_layout(3, 5000.0, MAX, None, &titles()).size.0, 640.0);
        assert_eq!(
            title_layout(3, 5000.0, (200.0, 750.0), None, &titles())
                .size
                .0,
            200.0
        );

        // 17 rows fit in 750 points.
        let paged = title_layout(40, 400.0, MAX, Some(39), &titles());
        check(&paged, MAX);
        assert_eq!((paged.first, paged.tiles.len()), (34, 6));
        let first = title_layout(40, 400.0, MAX, Some(16), &titles());
        assert_eq!((first.first, first.tiles.len()), (0, 17));
        assert_eq!(title_layout(40, 400.0, MAX, Some(17), &titles()).first, 17);
    }

    #[test]
    fn defaults_and_unknown_values() {
        for stored in [None, Some("grid"), Some("")] {
            assert_eq!(Style::from_name(stored), Style::Thumbnails);
            assert_eq!(Size::from_name(stored), Size::Medium);
            assert_eq!(Theme::from_name(stored), Theme::ByStyle);
            assert_eq!(TitleText::from_name(stored), TitleText::Window);
            assert_eq!(Truncation::from_name(stored), Truncation::End);
        }
        assert_eq!(Style::from_name(Some("Titles")), Style::Titles);
        assert_eq!(Style::from_name(Some("App Icons")), Style::AppIcons);
        assert_eq!(Theme::ByStyle.dark(Style::Thumbnails), Some(false));
        assert_eq!(Theme::ByStyle.dark(Style::Titles), Some(true));
        assert_eq!(Theme::ByStyle.dark(Style::AppIcons), None);
    }

    #[test]
    fn medium_metrics_are_the_original_numbers() {
        let m = thumbs();
        assert_eq!(
            [
                m.padding,
                m.panel_radius,
                m.radius,
                m.border,
                m.tile_padding
            ],
            [28.0, 36.0, 16.0, 3.0, 12.0]
        );
        assert_eq!(
            [m.icon, m.icon_gap, m.header, m.image, m.min_image],
            [28.0, 6.0, 36.0, 178.0, 60.0]
        );
        assert_eq!(
            [m.min_width, m.max_width, m.fallback_icon, m.font],
            [120.0, 320.0, 96.0, 17.0]
        );
        assert_eq!(
            [m.text_height, m.badge, m.footer, m.min_panel],
            [22.0, 18.0, 0.0, 0.0]
        );
        let m = titles();
        assert_eq!(
            [
                m.padding,
                m.panel_radius,
                m.radius,
                m.border,
                m.tile_padding
            ],
            [8.0, 16.0, 6.0, 2.0, 10.0]
        );
        assert_eq!([m.row, m.icon, m.icon_gap], [42.0, 26.0, 10.0]);
        assert_eq!(
            [m.min_width, m.max_width, m.font, m.badge],
            [320.0, 640.0, 18.0, 18.0]
        );
    }

    #[test]
    fn every_style_and_size_fits() {
        for &style in Style::ALL {
            for &size in Size::ALL {
                let m = Metrics::new(style, size);
                for count in [1, 6, 40] {
                    for selected in [0, count - 1] {
                        let chosen = Some(selected);
                        let result = match style {
                            Style::Titles => title_layout(count, 500.0, MAX, chosen, &m),
                            Style::Thumbnails => layout(&vec![WIDE; count], MAX, chosen, &m),
                            Style::AppIcons => layout(&vec![(1.0, 1.0); count], MAX, chosen, &m),
                        };
                        check(&result, MAX);
                        let shown = result.first..result.first + result.tiles.len();
                        assert!(shown.contains(&selected));
                        // Nothing covers the name strip.
                        for tile in &result.tiles {
                            assert!(tile.y + tile.h <= result.size.1 - m.footer);
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn buttons_stay_inside_their_tile() {
        for &style in Style::ALL {
            for &size in Size::ALL {
                let m = Metrics::new(style, size);
                let tile = match style {
                    Style::Titles => (m.min_width - 2.0 * m.padding, m.row),
                    _ => (
                        m.min_width + 2.0 * m.tile_padding,
                        2.0 * m.tile_padding + m.header + m.min_image,
                    ),
                };
                // The usual smallest tile, and one squeezed by a tiny screen.
                for tile in [tile, (40.0, tile.1)] {
                    let frames = button_frames(style, &m, tile);
                    for frame in frames {
                        let (x, y) = (frame.origin.x, frame.origin.y);
                        assert!(frame.size.width > 0.0 && x >= 0.0 && y >= 0.0);
                        assert!(x + frame.size.width <= tile.0, "{style:?} {size:?}");
                        assert!(y + frame.size.height <= tile.1, "{style:?} {size:?}");
                    }
                    for pair in frames.windows(2) {
                        assert!(pair[0].origin.x + pair[0].size.width <= pair[1].origin.x);
                    }
                }
            }
        }
    }

    #[test]
    fn title_modes() {
        assert_eq!(title_text("App", "Doc", TitleText::Window), "Doc");
        assert_eq!(title_text("App", "Doc", TitleText::App), "App");
        assert_eq!(title_text("App", "Doc", TitleText::Both), "App - Doc");
        for &mode in TitleText::ALL {
            assert_eq!(title_text("App", "", mode), "App");
        }
    }

    #[test]
    fn up_and_down_follow_the_rows() {
        // Four, four and one tile.
        let rows = layout(&[WIDE; 9], MAX, Some(0), &thumbs()).rows;
        assert_eq!(rows.iter().map(Vec::len).collect::<Vec<_>>(), [4, 4, 1]);
        for (from, down, to) in [
            (0, true, 4),
            (7, true, 8),
            (8, true, 1),
            (0, false, 8),
            (4, false, 0),
            (9, true, 9),
        ] {
            assert_eq!(vertical_target(&rows, from, down), to, "{from} {down}");
        }
        // Rows on another page are reachable.
        let paged = layout(&[WIDE; 100], MAX, Some(0), &thumbs());
        assert!(vertical_target(&paged.rows, 0, false) >= paged.tiles.len());
        let titles = title_layout(40, 400.0, MAX, Some(0), &titles()).rows;
        assert_eq!(vertical_target(&titles, 39, true), 0);
        assert_eq!(vertical_target(&titles, 16, true), 17);
    }

    #[test]
    fn image_fits_inside_area() {
        assert_eq!(fit((200.0, 100.0), (100.0, 100.0)), (100.0, 50.0));
        assert_eq!(fit((100.0, 200.0), (100.0, 100.0)), (50.0, 100.0));
    }
}
